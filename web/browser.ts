import { z } from "zod/mini";
import { openInput, releaseInput, createInputMeters, type OpenInput } from "./inputs.ts";
import { loadRig, saveRig } from "./storage.ts";
import { createStore } from "./store.ts";
import { browserCatalog } from "./tone3000.ts";
import { audioGraphKey, definition, directGraph, INPUT, OUTPUT, wire } from "./effect-graph.ts";

import {
  configSchema, defaultConfig, errorMessage, workletStatusSchema,
  type AudioConfig, type BrowserCapture, type BrowserDiagnostics, type BrowserEngine, type BrowserEngineState, type BrowserRig, type BrowserTelemetry, type BrowserWorkspace, type CaptureDestination, type Slot, type Target,
} from "./types.ts";
import { BLOCK, type WorkletOptions } from "./worklet-types.ts";

interface Voice {
  node: AudioWorkletNode;
  gain: GainNode;
  warmup: number;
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

function waitForGraph(node: AudioWorkletNode, signal?: AbortSignal) {
  signal?.throwIfAborted();
  return new Promise<number>((resolve, reject) => {
    const timer = setTimeout(() => finish(new Error("The browser audio engine timed out while loading the rig.")), 15000);
    const cancel = () => finish(new Error("The rig change was canceled."));
    function finish(result: number | Error) {
      clearTimeout(timer);
      signal?.removeEventListener("abort", cancel);
      node.onprocessorerror = null;
      node.port.onmessage = null;
      if (typeof result === "number") resolve(result);
      else reject(result);
    }
    signal?.addEventListener("abort", cancel, { once: true });
    node.onprocessorerror = () => finish(new Error("The browser audio engine stopped while loading the rig."));
    node.port.onmessage = ({ data }: MessageEvent<unknown>) => {
      const status = workletStatusSchema.safeParse(data);
      if (!status.success) finish(new Error("The browser sent an invalid audio graph status."));
      else if ("error" in status.data) finish(new Error(status.data.error));
      else finish(status.data.latencyFrames);
    };
  });
}

function fade(audio: RoutedAudio, voice: Voice, from: number, to: number, delay = 0) {
  const gain = voice.gain.gain;
  const now = audio.context.currentTime;
  gain.cancelScheduledValues(now);
  gain.setValueAtTime(from, now + delay);
  gain.linearRampToValueAtTime(to, now + delay + CROSSFADE_SECONDS);
}

function afterFade(delay = 0) {
  return new Promise<void>(resolve => setTimeout(resolve, (delay + CROSSFADE_SECONDS) * 1000 + 20));
}

function disconnectVoice(audio: AudioResources & { bus?: GainNode | undefined }, voice: Voice) {
  if (!audio.voices.delete(voice)) return;
  voice.node.onprocessorerror = null;
  voice.node.port.onmessage = null;
  voice.node.port.postMessage("dispose");
  voice.node.port.close();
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

function diagnostics({ context, input, config }: Playback): BrowserDiagnostics {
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
  };
}

const settingsSchema = z.extend(z.partial(configSchema), {
  trim: z.optional(z.number()), level: z.optional(z.number()), muted: z.optional(z.boolean()),
  buffer: z.optional(z.enum(["128", "256", "default"])),
});
const buffers = { "128": 128, "256": 256, default: 0 };

const slimmableCapture = z.object({
  architecture: z.literal("SlimmableContainer"),
  config: z.object({ submodels: z.array(z.unknown()).check(z.minLength(2)) }),
});

async function detectNamSize(capture: BrowserCapture): Promise<BrowserCapture> {
  if (capture.size !== undefined) return capture;
  try {
    const data: unknown = JSON.parse(await capture.file.text());
    if (slimmableCapture.safeParse(data).success) return { ...capture, size: "full" };
  } catch {
    // The DSP worker reports malformed capture files when it loads them.
  }
  return { ...capture, size: null };
}

async function starterWorkspace(): Promise<BrowserWorkspace> {
  const filename = "starter-overdrive.nam";
  const response = await fetch(`./${filename}`);
  if (!response.ok) throw new Error("The starter NAM could not load.");
  const file = new File([await response.blob()], filename);
  const name = "Starter Overdrive";
  const amp = "starter-amp";
  const graph = directGraph();
  graph.nodes.push({ id: amp, type: "nam", label: name, enabled: true, params: {} });
  graph.edges = [wire(INPUT, amp), wire(amp, OUTPUT)];
  return { preset: 0, rigs: [newBrowserRig(name, graph, { [amp]: { name, file, size: null } })] };
}

function newBrowserRig(name: string, graph: BrowserRig["graph"], captures: BrowserRig["captures"] = {}): BrowserRig {
  const id = crypto.randomUUID();
  return { name, graph, captures, history: { current: id, revisions: [
    { id, parent: null, label: "Initial rig", created_at: Date.now(), graph, captures },
  ] } };
}

function differentCaptures(previous: BrowserRig["captures"], next: BrowserRig["captures"]) {
  return Object.keys(previous).length !== Object.keys(next).length
    || Object.entries(next).some(([node, capture]) => previous[node]?.file !== capture.file);
}

export function createBrowserEngine(
  storage: { load: () => Promise<BrowserWorkspace | undefined>; save: typeof saveRig } = { load: loadRig, save: saveRig },
): BrowserEngine {
  let settings: z.infer<typeof settingsSchema> = {};
  let settingsError: string | null = null;
  let rigError: string | null = null;
  try {
    const raw = localStorage.getItem(storageKey);
    if (raw !== null) settings = settingsSchema.parse(JSON.parse(raw));
  } catch (error) {
    settingsError = `Could not read audio settings. ${errorMessage(error)}`;
  }
  const config: AudioConfig = {
    ...defaultConfig,
    input: settings.input || "", output: settings.output || "",
    channel: settings.channel !== undefined && Number.isInteger(settings.channel) ? Math.min(31, Math.max(0, settings.channel)) : 0,
    buffer_frames: buffers[settings.buffer ?? "128"],
  };
  const initial = newBrowserRig("Rig 1", directGraph());
  let workspace: BrowserWorkspace = { preset: 0, rigs: [initial] };
  function activeRig(state = workspace) {
    const active = state.rigs[state.preset];
    if (!active) throw new Error("The selected rig does not exist.");
    return active;
  }
  const store = createStore<BrowserEngineState>({
    kind: "browser", config, levels: { input_db: settings.trim ?? 0, output_db: settings.level ?? -12, muted: settings.muted ?? false },
    rigs: [{ name: initial.name, scenes: [] }], preset: 0, scene: 0, graph: initial.graph, graph_captures: {},
    busy: true, playing: false, status: "Opening audio…", outputs: [],
    storage_error: settingsError,
    outputSupported: typeof globalThis.AudioContext?.prototype.setSinkId === "function",
  });
  const telemetry = createStore<BrowserTelemetry>({ kind: "browser", inputs: [], diagnostics: null });
  const media = navigator.mediaDevices;
  let session: Playback | undefined;
  let opening: Promise<void> | undefined;
  let openingContext: AudioContext | undefined;
  let permission: PermissionStatus | undefined;
  let closed = false;
  let rigGeneration = 0;
  const meters = createInputMeters({
    refreshDevices,
    selected: () => store.get().config,
    publish: inputs => telemetry.set({ inputs }),
  });

  function publishRig() {
    const rig = activeRig();
    const captures = Object.fromEntries(rig.graph.nodes.flatMap(node => {
      const capture = rig.captures[node.id];
      if (!capture) return [];
      const size = capture.size ? node.params.namSize === 0 ? "lite" as const : "full" as const : null;
      return [[node.id, { name: capture.name, source: capture.source, size }]];
    }));
    store.set({
      preset: workspace.preset, graph: rig.graph, graph_captures: captures,
      rigs: workspace.rigs.map(({ name }) => ({ name, scenes: [] })),
      history: rig.history,
    });
  }

  function saveSettings() {
    const { config: route, levels: { input_db: trim, output_db: level, muted } } = store.get();
    try {
      localStorage.setItem(storageKey, JSON.stringify({
        ...route, trim, level, muted, buffer: route.buffer_frames ? String(route.buffer_frames) : "default",
      }));
      settingsError = null;
    } catch (error) {
      settingsError = `Could not save audio settings. ${errorMessage(error)}`;
    }
    store.set({ storage_error: rigError ?? settingsError });
  }

  async function persistRig() {
    try {
      await storage.save(workspace);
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
    const { input_db, output_db, muted } = store.get().levels;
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
      getModule(), Promise.all(nextRig.graph.nodes.map(node => nextRig.captures[node.id]?.file.arrayBuffer() ?? null)),
    ]);
    const parameterData = parameterValues();
    const processorOptions: WorkletOptions = {
      module, captures, graph: new TextEncoder().encode(JSON.stringify(nextRig.graph)).buffer, ...parameterData,
    };
    signal?.throwIfAborted();
    const node = new AudioWorkletNode(audio.context, "toanwood", {
      numberOfInputs: 1, numberOfOutputs: 1, outputChannelCount: [2],
      channelCount: 1, channelCountMode: "explicit", channelInterpretation: "discrete",
      processorOptions, parameterData,
    });
    try {
      const frames = await waitForGraph(node, signal);
      setLevels(node);
      const warmup = frames ? (frames + BLOCK) / SAMPLE_RATE : 0;
      return { node, gain: audio.context.createGain(), warmup };
    } catch (error) {
      node.port.postMessage("dispose");
      node.port.close();
      throw error;
    }
  }

  function attachVoice(audio: RoutedAudio, voice: Voice, startingGain: number) {
    const { node, gain } = voice;
    const fail = (error: string) => { if (session === audio && session.voice === voice) void stop(error); };
    node.onprocessorerror = () => fail("The browser audio processor stopped.");
    node.port.onmessage = ({ data }: MessageEvent<unknown>) => {
      const status = workletStatusSchema.safeParse(data);
      if (status.success && "error" in status.data) fail(status.data.error);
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
      const ready = Object.assign(audio, { voice: await prepareVoice(audio, activeRig()) });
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
    fade(audio, audio.voice, 0, 1, audio.voice.warmup);
    store.set({ config: audio.config, playing: true, status: "" });
    telemetry.set({ diagnostics: diagnostics(audio) });
    meters.setPlayback(audio.config.input, audio.input);
    if (!settingsError) saveSettings();
    audio.latencyTimer = setInterval(() => telemetry.set({ diagnostics: diagnostics(audio) }), 1000);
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
    store.set({ playing: false, error });
    telemetry.set({ diagnostics: null });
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
    store.set({ config: route });
    telemetry.set({ diagnostics: diagnostics(audio) });
    saveSettings();
    meters.draw();
  }

  async function changeWorkspace(next: BrowserWorkspace, graphChanged: boolean, signal?: AbortSignal) {
    signal?.throwIfAborted();
    const audio = session;
    if (audio && graphChanged) {
      const voice = await prepareVoice(audio, activeRig(next), signal);
      if (closed || session !== audio || signal?.aborted) {
        voice.node.port.postMessage("dispose");
        voice.node.port.close();
        return;
      }
      const previous = audio.voice;
      attachVoice(audio, voice, 0);
      audio.voice = voice;
      fade(audio, previous, 1, 0, voice.warmup);
      fade(audio, voice, 0, 1, voice.warmup);
      await afterFade(voice.warmup);
      disconnectVoice(audio, previous);
    }
    workspace = next;
    await persistRig();
    if (!closed) publishRig();
  }

  function changeRig(next: BrowserRig, graphChanged: boolean, signal?: AbortSignal, label = "Graph edited") {
    const previous = activeRig();
    const history = previous.history;
    if (graphChanged || differentCaptures(previous.captures, next.captures)) {
      const id = crypto.randomUUID();
      next = { ...next, history: { current: id, revisions: [...history.revisions, {
        id, parent: history.current, label, created_at: Date.now(), graph: next.graph, captures: next.captures,
      }] } };
    }
    const rigs = workspace.rigs.with(workspace.preset, next);
    return changeWorkspace({ ...workspace, rigs }, graphChanged, signal);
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

  function checkTarget(target: Target) {
    if (target.preset !== workspace.preset || target.scene !== 0) throw new Error("The selected rig changed.");
  }

  function capture(slot: Slot, target: CaptureDestination, included: BrowserCapture, signal?: AbortSignal, keepSettings = false) {
    if (included.file.size === 0 || included.file.size > 32 * 1024 * 1024) {
      throw new Error("Choose a capture between 1 byte and 32 MiB.");
    }
    return edit(async () => {
      checkTarget(target);
      const rig = activeRig();
      const destination = target.graph ?? rig.graph;
      const node = destination.nodes.find(node => node.id === target.node);
      if (!node || definition(node)?.slot !== slot) throw new Error("The capture effect no longer exists.");
      rigGeneration++;
      const kept = new Set(destination.nodes.map(node => node.id));
      const captures = Object.fromEntries(Object.entries(rig.captures).filter(([id]) => kept.has(id)));
      const model = slot < 2 ? await detectNamSize(included) : included;
      captures[node.id] = model;
      const params = { ...node.params };
      if (!keepSettings || !model.size) delete params.namSize;
      const graph = { ...destination, nodes: destination.nodes.map(n => n.id === node.id ? { ...n, params } : n) };
      await changeRig({ ...rig, captures, graph }, true, signal, "Capture changed");
    });
  }

  return {
    kind: "browser",
    store,
    telemetry,
    catalog: browserCatalog,
    async start() {
      try {
        const saved = await storage.load();
        if (saved) {
          activeRig(saved);
          workspace = saved;
        } else if (!closed) {
          workspace = await starterWorkspace().catch(() => {
            rigError = "The starter NAM could not load.";
            store.set({ storage_error: rigError });
            return workspace;
          });
        }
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
        case "levels": {
          const { action: _, ...levels } = action;
          store.set({ levels: { ...store.get().levels, ...levels } });
          if (session) for (const voice of session.voices) setLevels(voice.node);
          saveSettings();
          break;
        }
        case "route":
          await edit(() => changeRoute(action.config));
          if (!session) void startAudio();
          break;
        case "rig": await edit(() => {
          if (action.scene !== 0 || !workspace.rigs[action.preset]) throw new Error("The selected rig does not exist.");
          rigGeneration++;
          return changeWorkspace({ ...workspace, preset: action.preset }, action.preset !== workspace.preset);
        }); break;
        case "copy": await edit(() => {
          const source = workspace.rigs[action.preset];
          if (!source) throw new Error("The selected rig does not exist.");
          rigGeneration++;
          const base = `${source.name} copy`;
          let name = base, number = 2;
          while (workspace.rigs.some(rig => rig.name.toLowerCase() === name.toLowerCase())) name = `${base} ${number++}`;
          const rigs = [...workspace.rigs, newBrowserRig(name, source.graph, source.captures)];
          return changeWorkspace({ rigs, preset: rigs.length - 1 }, action.preset !== workspace.preset);
        }); break;
        case "rename": await edit(() => {
          const rig = workspace.rigs[action.preset];
          const name = action.name.trim();
          if (!rig || !name || name.length > 80) throw new Error("Enter a rig name between 1 and 80 characters.");
          if (workspace.rigs.some((rig, index) => index !== action.preset && rig.name.toLowerCase() === name.toLowerCase())) throw new Error("That rig name is already in use.");
          return changeWorkspace({ ...workspace, rigs: workspace.rigs.with(action.preset, { ...rig, name }) }, false);
        }); break;
        case "graph": await edit(() => {
          checkTarget(action);
          const rig = activeRig();
          const changed = audioGraphKey(rig.graph) !== audioGraphKey(action.graph);
          const captures = Object.fromEntries(Object.entries(rig.captures).filter(([id]) =>
            action.graph.nodes.some(node => node.id === id && rig.graph.nodes.some(old => old.id === id && old.type === node.type))));
          if (changed) rigGeneration++;
          return changeRig({ ...rig, graph: action.graph, captures }, changed);
        }); break;
        case "checkout": await edit(async () => {
          checkTarget(action);
          const rig = activeRig();
          const history = rig.history;
          const revision = history.revisions.find(entry => entry.id === action.revision);
          if (!revision) throw new Error("That rig revision is unavailable.");
          if (history.current === revision.id) return;
          const current = new Map(rig.graph.nodes.map(node => [node.id, node]));
          const graph = { ...revision.graph, nodes: revision.graph.nodes.map(node => {
            const live = current.get(node.id);
            return live?.type === node.type ? { ...node, position: live.position } : node;
          }) };
          const changed = audioGraphKey(rig.graph) !== audioGraphKey(graph)
            || differentCaptures(rig.captures, revision.captures);
          if (changed) rigGeneration++;
          const next = { ...rig, graph, captures: revision.captures,
            history: { ...history, current: revision.id } };
          return changeWorkspace({ ...workspace, rigs: workspace.rigs.with(workspace.preset, next) }, changed);
        }); break;
      }
    },
    retryStorage() {
      return edit(async () => {
        if (settingsError) saveSettings();
        if (rigError) await persistRig();
      });
    },
    importFile(slot, file, target, signal) {
      signal?.throwIfAborted();
      return capture(slot, target, { file, name: file.name }, signal, target.keep_size);
    },
    async applyTone(slot, tone, model, target, signal, expectedModel) {
      checkTarget(target);
      const source = target.node ? activeRig().captures[target.node]?.source : null;
      if (expectedModel !== undefined && (source?.toneId !== tone.id || source.modelId !== expectedModel)) {
        throw new Error("The capture changed before its variant could be downloaded.");
      }
      const generation = ++rigGeneration;
      const included = await browserCatalog.download(tone, model, signal);
      if (closed || signal.aborted || rigGeneration !== generation) return;
      await capture(slot, target, included, signal, expectedModel !== undefined);
    },
  };
}
