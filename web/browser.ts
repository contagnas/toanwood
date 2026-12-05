import { z } from "zod/mini";
import { openInput, releaseInput, createInputMeters, type OpenInput } from "./inputs.ts";
import { loadRig, saveRig } from "./storage.ts";
import { createStore } from "./store.ts";
import { browserCatalog } from "./tone3000.ts";

import {
  configSchema, defaultConfig, errorMessage, workletStatusSchema,
  type AudioConfig, type BrowserCapture, type BrowserDiagnostics, type BrowserRig, type Engine, type EngineState, type Slot,
} from "./types.ts";
import { BLOCK, BUFFERED_BLOCKS, type WorkletOptions } from "./worklet-types.ts";

interface Voice {
  node: AudioWorkletNode;
  gain: GainNode;
  worker: Worker;
  underruns: number;
}

interface AudioResources {
  context: AudioContext;
  voices: Set<Voice>;
  input?: OpenInput | undefined;
  latencyTimer?: ReturnType<typeof setInterval>;
}

interface RoutedAudio extends AudioResources {
  config: AudioConfig;
  bus: GainNode;
  input: OpenInput;
}

interface Playback extends RoutedAudio {
  voice: Voice;
}

const SAMPLE_RATE = 48000;
const CROSSFADE_SECONDS = 0.015;
const storageKey = "toanwood.audio";
const names = ["Dry", "Clean", "Crunch", "Room"];
const ampModes = { unknown: 0, head: 1, amp_and_cab: 2 } as const;
let compiledModule: Promise<WebAssembly.Module> | undefined;

function getModule() {
  compiledModule ??= fetch("./browser_dsp.wasm")
    .then(response => {
      if (!response.ok) throw new Error("The browser DSP could not load. Build the WASM target and reload.");
      return response.arrayBuffer();
    })
    .then(bytes => WebAssembly.compile(bytes))
    .catch(error => { compiledModule = undefined; throw error; });
  return compiledModule;
}

function waitForGraph(node: AudioWorkletNode) {
  return new Promise<void>((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error("The browser audio engine timed out while loading the rig.")), 15000);
    node.onprocessorerror = () => {
      clearTimeout(timer);
      reject(new Error("The browser audio engine stopped while loading the rig."));
    };
    node.port.onmessage = ({ data }: MessageEvent<unknown>) => {
      clearTimeout(timer);
      const status = workletStatusSchema.safeParse(data);
      if (!status.success) reject(new Error("The browser sent an invalid audio graph status."));
      else if ("error" in status.data) reject(new Error(status.data.error));
      else if ("ready" in status.data) resolve();
    };
  });
}

function prepareWorker(worker: Worker, options: WorkletOptions, port: MessagePort, signal?: AbortSignal) {
  signal?.throwIfAborted();
  return new Promise<void>((resolve, reject) => {
    const timer = setTimeout(() => finish(new Error("The browser timed out while preparing this rig.")), 15000);
    const cancel = () => finish(new Error("The rig change was canceled."));
    function finish(error?: Error) {
      clearTimeout(timer);
      signal?.removeEventListener("abort", cancel);
      if (error) reject(error);
      else resolve();
    }
    signal?.addEventListener("abort", cancel, { once: true });
    worker.onerror = event => finish(new Error(event.message));
    worker.onmessage = ({ data }: MessageEvent<unknown>) => {
      const status = workletStatusSchema.safeParse(data);
      if (status.success && "ready" in status.data) finish();
      else finish(new Error(status.success && "error" in status.data ? status.data.error : "Invalid audio worker status."));
    };
    worker.postMessage({ options, port }, [port]);
  });
}

function fade(audio: RoutedAudio, voice: Voice, from: number, to: number) {
  const gain = voice.gain.gain;
  const now = audio.context.currentTime;
  gain.cancelScheduledValues(now);
  gain.setValueAtTime(from, now);
  gain.linearRampToValueAtTime(to, now + CROSSFADE_SECONDS);
}

function afterFade() {
  return new Promise<void>(resolve => setTimeout(resolve, CROSSFADE_SECONDS * 1000 + 20));
}

function disconnectVoice(audio: AudioResources & { bus?: GainNode | undefined }, voice: Voice) {
  if (!audio.voices.delete(voice)) return;
  voice.node.onprocessorerror = null;
  voice.node.port.onmessage = null;
  voice.node.port.postMessage("dispose");
  voice.worker.terminate();
  audio.bus?.disconnect(voice.node);
  voice.node.disconnect();
  voice.gain.disconnect();
}

async function release(audio?: AudioResources & { bus?: GainNode | undefined }) {
  if (!audio) return;
  clearInterval(audio.latencyTimer);
  for (const voice of audio.voices) disconnectVoice(audio, voice);
  releaseInput(audio.input);
  if (audio.context.state !== "closed") await audio.context.close();
}

function requestedLatency(config: AudioConfig) {
  return config.buffer_frames ? config.buffer_frames / SAMPLE_RATE : undefined;
}

function diagnostics({ context, input, config, voice }: Playback): BrowserDiagnostics {
  const capture = input.track.getSettings().latency;
  const playback = context.baseLatency;
  const paths: [string, number | undefined][] = [["capture", capture], ["Web Audio playback", playback]];
  const larger = paths.flatMap(([path, value]) => {
    if (!config.buffer_frames || value === undefined || !Number.isFinite(value)) return [];
    const frames = Math.round(value * SAMPLE_RATE);
    return frames > config.buffer_frames ? [`${frames.toLocaleString()} frames for ${path}`] : [];
  });
  return {
    capture, playback, device: context.outputLatency, quantum: context.renderQuantumSize ?? BLOCK,
    warning: larger.length ? `Requested ${config.buffer_frames} frames. The browser reports about ${larger.join(" and ")} at 48 kHz.` : "",
    dspFrames: BUFFERED_BLOCKS * BLOCK, underruns: voice.underruns,
  };
}

const settingsSchema = z.extend(z.partial(configSchema), {
  trim: z.optional(z.number()), level: z.optional(z.number()),
  buffer: z.optional(z.enum(["128", "256", "default"])),
});
const buffers = { "128": 128, "256": 256, default: 0 };

export function createBrowserEngine(
  storage: { load: typeof loadRig; save: typeof saveRig } = { load: loadRig, save: saveRig },
): Engine {
  let settings: z.infer<typeof settingsSchema> = {};
  let settingsError: string | null = null;
  let rigError: string | null = null;
  try {
    const saved = localStorage.getItem(storageKey);
    if (saved !== null) {
      const value: unknown = JSON.parse(saved);
      settings = settingsSchema.parse(value);
    }
  } catch (error) {
    settingsError = `Could not read audio settings. ${errorMessage(error)}`;
  }
  const config: AudioConfig = {
    ...defaultConfig,
    input: settings.input || "", output: settings.output || "",
    channel: settings.channel !== undefined && Number.isInteger(settings.channel) ? Math.min(31, Math.max(0, settings.channel)) : 0,
    buffer_frames: buffers[settings.buffer ?? "128"],
  };
  const store = createStore<EngineState>({
    kind: "browser", config, input_db: settings.trim ?? 0, output_db: settings.level ?? -12, muted: false,
    rigs: names.map(name => ({ name, scenes: [] })), preset: 1, scene: 0, captures: [null, null, null, null],
    standard_chain: true, busy: true, playing: false, status: "Opening audio…", inputs: [], outputs: [],
    storage_error: settingsError,
    outputSupported: typeof globalThis.AudioContext?.prototype.setSinkId === "function",
  });
  const media = navigator.mediaDevices;
  let rig: BrowserRig = { preset: 1, captures: [null, null, null, null], ampMode: 0, mix: 22 };
  let session: Playback | undefined;
  let opening: Promise<void> | undefined;
  let openingContext: AudioContext | undefined;
  let permission: PermissionStatus | undefined;
  let closed = false;
  let rigGeneration = 0;
  const meters = createInputMeters({
    refreshDevices,
    selected: () => store.get().config,
    publish: inputs => store.set({ inputs }),
  });

  function publishRig() {
    store.set({
      preset: rig.preset, captures: rig.captures,
      amp_kind: rig.ampMode === 1 ? "head" : rig.ampMode === 2 ? "amp_and_cab" : undefined,
      stock_amp: [null, "Clean shaping", "Crunch shaping", "Clean shaping"][rig.preset],
      stock_room: rig.preset === 3, reverb_mix: rig.mix / 100,
    });
  }

  function saveSettings() {
    const { config: route, input_db: trim, output_db: level } = store.get();
    try {
      localStorage.setItem(storageKey, JSON.stringify({
        ...route, trim, level, buffer: route.buffer_frames ? String(route.buffer_frames) : "default",
      }));
      settingsError = null;
    } catch (error) {
      settingsError = `Could not save audio settings. ${errorMessage(error)}`;
    }
    store.set({ storage_error: rigError ?? settingsError });
  }

  async function persistRig() {
    try {
      await storage.save(rig);
      rigError = null;
    } catch (error) {
      rigError = `Could not save this rig. ${errorMessage(error)}`;
    }
    store.set({ storage_error: rigError ?? settingsError });
  }

  async function refreshDevices() {
    if (!media?.enumerateDevices || closed) return;
    const devices = await media.enumerateDevices();
    if (closed) return;
    meters.setDevices(devices);
    store.set({ outputs: devices.filter(d => d.kind === "audiooutput" && d.deviceId && d.deviceId !== "default")
      .map(d => ({ id: d.deviceId, name: d.label || "Audio output" })) });
  }

  function parameterValues() {
    const { input_db, output_db, muted } = store.get();
    return { trim: input_db, level: output_db, mute: Number(muted) };
  }

  function setLevels(node: AudioWorkletNode) {
    for (const [name, value] of Object.entries(parameterValues())) {
      const parameter = node.parameters.get(name);
      if (parameter) parameter.value = value;
    }
  }

  async function prepareVoice(audio: RoutedAudio, nextRig: BrowserRig, signal?: AbortSignal): Promise<Voice> {
    const [module, captures] = await Promise.all([
      getModule(), Promise.all(nextRig.captures.map(capture => capture?.file.arrayBuffer() ?? null)),
    ]);
    const parameterData = parameterValues();
    const processorOptions: WorkletOptions = { module, captures, preset: nextRig.preset, ampMode: nextRig.ampMode, mix: nextRig.mix / 100, ...parameterData };
    const worker = new Worker(new URL("./dsp-worker.js", import.meta.url), { type: "module" });
    const { port1, port2 } = new MessageChannel();
    let node: AudioWorkletNode | undefined;
    try {
      await prepareWorker(worker, processorOptions, port1, signal);
      node = new AudioWorkletNode(audio.context, "toanwood", {
        numberOfInputs: 1, numberOfOutputs: 1, outputChannelCount: [2],
        channelCount: 1, channelCountMode: "explicit", channelInterpretation: "discrete",
        parameterData: { ...parameterData, reverbMix: nextRig.mix / 100 },
      });
      const ready = waitForGraph(node);
      node.port.postMessage(port2, [port2]);
      await ready;
      setLevels(node);
      return { node, gain: audio.context.createGain(), worker, underruns: 0 };
    } catch (error) {
      worker.terminate();
      port2.close();
      node?.port.postMessage("dispose");
      node?.port.close();
      throw error;
    }
  }

  function attachVoice(audio: RoutedAudio, voice: Voice, startingGain: number) {
    const { node, gain } = voice;
    const fail = (error: string) => { if (session === audio && session.voice === voice) void stop(error); };
    node.onprocessorerror = () => fail("The browser audio processor stopped.");
    voice.worker.onerror = event => fail(event.message || "The browser DSP worker stopped.");
    node.port.onmessage = ({ data }: MessageEvent<unknown>) => {
      const status = workletStatusSchema.safeParse(data);
      if (status.success && "error" in status.data) fail(status.data.error);
      if (status.success && "underruns" in status.data) voice.underruns = status.data.underruns;
    };
    gain.gain.value = startingGain;
    audio.bus.connect(node);
    node.connect(gain).connect(audio.context.destination);
    audio.voices.add(voice);
  }

  function attachInput(audio: RoutedAudio, input: OpenInput) {
    audio.input = input;
    input.splitter.connect(audio.bus, audio.config.channel);
    input.track.addEventListener("ended", () => {
      if (session === audio && audio.input === input) void stop("The guitar input disconnected.");
    });
  }

  async function createAudio(route: AudioConfig, initial: boolean): Promise<Playback> {
    const options: AudioContextOptions = { sampleRate: SAMPLE_RATE, latencyHint: requestedLatency(route) ?? "interactive", renderSizeHint: BLOCK };
    if (route.output && store.get().outputSupported) options.sinkId = route.output;
    const context = new AudioContext(options);
    const voices = new Set<Voice>();
    let input: OpenInput | undefined;
    let bus: GainNode | undefined;
    if (initial) openingContext = context;
    try {
      if (context.sampleRate !== SAMPLE_RATE) throw new Error("ToanWood requires 48 kHz.");
      bus = context.createGain();
      bus.channelCount = 1;
      bus.channelCountMode = "explicit";
      input = await openInput(context, route.input, requestedLatency(route));
      const config = { ...route, channel: Math.min(route.channel, input.count - 1) };
      const audio: RoutedAudio = { context, config, voices, bus, input };
      attachInput(audio, input);
      if (closed) throw new Error("Browser audio canceled.");
      if (initial) {
        meters.setPlayback(route.input, input);
        void meters.startScan();
        if (context.state === "suspended") store.set({ status: "Click the page or press a key to enable audio." });
      }
      await context.resume();
      if (typeof options.sinkId === "string" && context.sinkId !== options.sinkId) await context.setSinkId(options.sinkId);
      await context.audioWorklet.addModule("./worklet.js");
      const ready = Object.assign(audio, { voice: await prepareVoice(audio, rig) });
      attachVoice(ready, ready.voice, 0);
      if (input.track.readyState !== "live") throw new Error("The guitar input disconnected.");
      return ready;
    } catch (error) {
      await release({ context, voices, input, bus }).catch(() => {});
      throw error;
    }
  }

  function activate(audio: Playback) {
    session = audio;
    setLevels(audio.voice.node);
    fade(audio, audio.voice, 0, 1);
    store.set({ config: audio.config, playing: true, status: "", diagnostics: diagnostics(audio) });
    meters.setPlayback(audio.config.input, audio.input);
    if (!settingsError) saveSettings();
    audio.latencyTimer = setInterval(() => store.set({ diagnostics: diagnostics(audio) }), 1000);
  }

  function unlock() {
    if (openingContext?.state === "suspended") openingContext.resume().catch(() => {});
    meters.resume();
  }

  async function stop(error?: string) {
    const audio = session;
    session = undefined;
    meters.setPlayback();
    await release(audio).catch(() => {});
    store.set({ playing: false, diagnostics: null, error });
  }

  function startAudio() {
    if (closed || opening || session) return opening;
    if (!media?.getUserMedia || typeof AudioWorkletNode === "undefined") {
      store.set({ busy: false, error: "Live audio requires AudioWorklet and HTTPS or localhost." });
      return;
    }
    opening = (async () => {
      store.set({ busy: true, error: "", status: "Opening audio inputs…" });
      try {
        let audio;
        const route = store.get().config;
        try {
          audio = await createAudio(route, true);
        } catch (error) {
          if (closed || !route.input || !["NotFoundError", "OverconstrainedError", "NotReadableError"].includes(error instanceof Error ? error.name : "")) throw error;
          audio = await createAudio({ ...route, input: "", channel: 0 }, true);
        }
        if (closed) return release(audio);
        activate(audio);
        refreshDevices().catch(() => {});
      } catch (error) {
        if (!closed) store.set({ error: error instanceof Error && error.name === "NotAllowedError" ? "Allow microphone access to play and meter inputs." : errorMessage(error), status: "" });
      } finally {
        openingContext = undefined;
        opening = undefined;
        if (!closed) store.set({ busy: false });
      }
    })();
    return opening;
  }

  function devicesChanged() {
    refreshDevices().catch(() => {});
    if (!store.get().busy && permission?.state === "granted") void startAudio();
  }

  async function changeRoute(route: AudioConfig) {
    const audio = session;
    if (!audio) {
      store.set({ config: route });
      saveSettings();
      meters.draw();
      return;
    }
    const previous = audio.config;
    if (route.buffer_frames !== previous.buffer_frames) {
      const replacement = await createAudio(route, false);
      if (closed || session !== audio) return release(replacement);
      clearInterval(audio.latencyTimer);
      fade(audio, audio.voice, 1, 0);
      activate(replacement);
      await afterFade();
      await release(audio);
      return;
    }
    if (route.output !== previous.output) await audio.context.setSinkId(route.output);
    if (route.input !== previous.input) {
      const input = await openInput(audio.context, route.input, requestedLatency(route));
      if (closed || session !== audio) {
        releaseInput(input);
        return;
      }
      releaseInput(audio.input);
      route = { ...route, channel: Math.min(route.channel, input.count - 1) };
      audio.config = route;
      attachInput(audio, input);
      meters.setPlayback(route.input, input);
    } else if (route.channel !== previous.channel) {
      audio.input.splitter.disconnect(audio.bus);
      audio.input.splitter.connect(audio.bus, route.channel);
    }
    audio.config = route;
    store.set({ config: route, diagnostics: diagnostics(audio) });
    saveSettings();
    meters.draw();
  }

  async function changeRig(next: BrowserRig, signal?: AbortSignal) {
    signal?.throwIfAborted();
    const audio = session;
    if (audio) {
      const voice = await prepareVoice(audio, next, signal);
      if (closed || session !== audio || signal?.aborted) {
        voice.worker.terminate();
        voice.node.port.postMessage("dispose");
        return;
      }
      const previous = audio.voice;
      attachVoice(audio, voice, 0);
      audio.voice = voice;
      fade(audio, previous, 1, 0);
      fade(audio, voice, 0, 1);
      await afterFade();
      disconnectVoice(audio, previous);
    }
    rig = next;
    publishRig();
    await persistRig();
  }

  async function edit(task: () => Promise<void>) {
    if (store.get().busy || closed) throw new Error("Wait for the current change to finish.");
    store.set({ busy: true, error: "" });
    try {
      await task();
    } finally {
      if (!closed) store.set({ busy: false });
    }
  }

  function capture(slot: Slot, included: BrowserCapture | null, signal?: AbortSignal) {
    if (included && (included.file.size === 0 || included.file.size > 32 * 1024 * 1024)) {
      throw new Error("Choose a capture between 1 byte and 32 MiB.");
    }
    const captures: BrowserRig["captures"] = [...rig.captures];
    captures[slot] = included;
    const gear = included?.source?.gear;
    const ampMode = slot === 1 ? gear === "amp" ? 1 : gear === "amp-cab" || gear === "full-rig" ? 2 : 0 : rig.ampMode;
    return edit(() => {
      rigGeneration++;
      return changeRig({ ...rig, captures, ampMode }, signal);
    });
  }

  return {
    store,
    catalog: browserCatalog,
    async start() {
      try {
        rig = await storage.load() ?? rig;
      } catch (error) {
        rigError = `Could not restore the saved rig. ${errorMessage(error)}`;
        store.set({ storage_error: rigError });
      }
      if (closed) return;
      publishRig();
      window.addEventListener("pointerdown", unlock, true);
      window.addEventListener("keydown", unlock, true);
      media?.addEventListener("devicechange", devicesChanged);
      await refreshDevices().catch(() => {});
      if (closed) return;
      void startAudio();
      permission = await navigator.permissions?.query({ name: "microphone" }).catch(() => undefined);
      if (!closed) permission?.addEventListener("change", devicesChanged);
    },
    async close() {
      closed = true;
      window.removeEventListener("pointerdown", unlock, true);
      window.removeEventListener("keydown", unlock, true);
      media?.removeEventListener("devicechange", devicesChanged);
      permission?.removeEventListener("change", devicesChanged);
      meters.stopScan();
      await openingContext?.close().catch(() => {});
      await stop();
    },
    async control(action) {
      switch (action.action) {
        case "levels":
          store.set({ input_db: action.input_db, output_db: action.output_db, muted: action.muted });
          if (session) for (const voice of session.voices) setLevels(voice.node);
          saveSettings();
          break;
        case "route":
          await edit(() => changeRoute(action.config));
          if (!session) void startAudio();
          break;
        case "rig": await edit(() => {
          rigGeneration++;
          return changeRig({ ...rig, preset: action.preset });
        }); break;
        case "amp_kind": await edit(() => changeRig({ ...rig, ampMode: ampModes[action.kind] })); break;
        case "reverb_mix": await edit(async () => {
          rig = { ...rig, mix: action.mix * 100 };
          if (session) {
            const mix = session.voice.node.parameters.get("reverbMix");
            if (mix) mix.value = action.mix;
          }
          publishRig();
          await persistRig();
        }); break;
        case "clear": await capture(action.slot, null); break;
        case "retry_storage":
          await edit(async () => {
            if (settingsError) saveSettings();
            if (rigError) await persistRig();
          });
          break;
        case "copy": case "rename": case "analysis": case "scan": case "cancel_scan": case "play":
          throw new Error("This control requires the local audio server.");
      }
    },
    importFile(slot, file) { return capture(slot, { file, name: file.name }); },
    async applyTone(slot, tone, model, target, signal) {
      if (target.preset !== rig.preset) return;
      const generation = ++rigGeneration;
      const included = await browserCatalog.download(tone, model, signal);
      if (closed || signal.aborted || rigGeneration !== generation) return;
      await capture(slot, included, signal);
    },
  };
}
