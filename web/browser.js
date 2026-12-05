import { openInput, releaseInput, createInputMeters } from "./inputs.js";
import { loadRig, saveRig } from "./storage.js";
import { createStore } from "./store.js";
import { browserCatalog } from "./tone3000.js";

const SAMPLE_RATE = 48000;
const BLOCK = 128;
const CROSSFADE_SECONDS = 0.015;
const storageKey = "toanwood.audio";
const names = ["Dry", "Clean", "Crunch", "Room"];
const ampModes = { head: 1, amp_and_cab: 2 };
let compiledModule;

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

function waitForGraph(node) {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error("The browser audio engine timed out while loading the rig.")), 15000);
    node.onprocessorerror = () => {
      clearTimeout(timer);
      reject(new Error("The browser audio engine stopped while loading the rig."));
    };
    node.port.onmessage = ({ data }) => {
      clearTimeout(timer);
      if (data.error) reject(new Error(data.error));
      else resolve();
    };
  });
}

function fade(audio, voice, from, to) {
  const gain = voice.gain.gain;
  const now = audio.context.currentTime;
  gain.cancelScheduledValues(now);
  gain.setValueAtTime(from, now);
  gain.linearRampToValueAtTime(to, now + CROSSFADE_SECONDS);
}

function afterFade() {
  return new Promise(resolve => setTimeout(resolve, CROSSFADE_SECONDS * 1000 + 20));
}

function disconnectVoice(audio, voice) {
  if (!audio.voices.delete(voice)) return;
  voice.node.onprocessorerror = null;
  voice.node.port.onmessage = null;
  voice.node.port.postMessage("dispose");
  audio.bus.disconnect(voice.node);
  voice.node.disconnect();
  voice.gain.disconnect();
}

async function release(audio) {
  if (!audio) return;
  clearInterval(audio.latencyTimer);
  for (const voice of audio.voices) disconnectVoice(audio, voice);
  releaseInput(audio.input);
  if (audio.context.state !== "closed") await audio.context.close();
}

function requestedLatency(config) {
  return config.buffer_frames ? config.buffer_frames / SAMPLE_RATE : undefined;
}

function diagnostics({ context, input, config }) {
  const capture = input.track.getSettings().latency;
  const playback = context.baseLatency;
  const larger = [["capture", capture], ["Web Audio playback", playback]]
    .filter(([, value]) => config.buffer_frames && Number.isFinite(value) && Math.round(value * SAMPLE_RATE) > config.buffer_frames)
    .map(([path, value]) => `${Math.round(value * SAMPLE_RATE).toLocaleString()} frames for ${path}`);
  return {
    capture, playback, device: context.outputLatency, quantum: context.renderQuantumSize ?? BLOCK,
    warning: larger.length ? `Requested ${config.buffer_frames} frames. The browser reports about ${larger.join(" and ")} at 48 kHz.` : "",
  };
}

export function createBrowserEngine() {
  let settings = {};
  try { settings = JSON.parse(localStorage.getItem(storageKey)) ?? {}; } catch {}
  const config = {
    input: settings.input || "", output: settings.output || "",
    channel: Number.isInteger(settings.channel) ? Math.min(31, Math.max(0, settings.channel)) : 0,
    buffer_frames: ({ "128": 128, "256": 256, default: 0 })[settings.buffer] ?? 128,
  };
  const store = createStore({
    kind: "browser", config, input_db: settings.trim ?? 0, output_db: settings.level ?? -12, muted: false,
    rigs: names.map(name => ({ name, scenes: [] })), preset: 1, scene: 0, captures: [null, null, null, null],
    standard_chain: true, busy: true, status: "Opening audio…", inputs: [], outputs: [],
    outputSupported: typeof globalThis.AudioContext?.prototype.setSinkId === "function",
  });
  const media = navigator.mediaDevices;
  let rig = { preset: 1, captures: [null, null, null, null], ampMode: 0, mix: 22 };
  let session;
  let opening;
  let openingContext;
  let permission;
  let closed = false;
  const meters = createInputMeters({
    refreshDevices,
    selected: () => store.get().config,
    publish: inputs => store.set({ inputs }),
  });

  function publishRig() {
    store.set({
      preset: rig.preset, captures: rig.captures,
      amp_kind: Object.keys(ampModes).find(key => ampModes[key] === rig.ampMode),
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
    } catch {}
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

  function setLevels(node) {
    for (const [name, value] of Object.entries(parameterValues())) node.parameters.get(name).value = value;
  }

  async function prepareVoice(audio, nextRig) {
    const [module, captures] = await Promise.all([
      getModule(), Promise.all(nextRig.captures.map(capture => capture?.file.arrayBuffer() ?? null)),
    ]);
    const parameterData = parameterValues();
    const node = new AudioWorkletNode(audio.context, "toanwood", {
      numberOfInputs: 1, numberOfOutputs: 1, outputChannelCount: [2],
      channelCount: 1, channelCountMode: "explicit", channelInterpretation: "discrete",
      processorOptions: { module, captures, preset: nextRig.preset, ampMode: nextRig.ampMode, mix: nextRig.mix / 100, ...parameterData },
      parameterData,
    });
    try {
      await waitForGraph(node);
      setLevels(node);
      return { node, gain: audio.context.createGain() };
    } catch (error) {
      node.port.postMessage("dispose");
      node.port.close();
      throw error;
    }
  }

  function attachVoice(audio, voice, startingGain) {
    const { node, gain } = voice;
    const fail = error => { if (session === audio && audio.voice === voice) stop(error); };
    node.onprocessorerror = () => fail("The browser audio processor stopped.");
    node.port.onmessage = ({ data }) => { if (data.error) fail(data.error); };
    gain.gain.value = startingGain;
    audio.bus.connect(node);
    node.connect(gain).connect(audio.context.destination);
    audio.voices.add(voice);
  }

  function attachInput(audio, input) {
    audio.input = input;
    input.splitter.connect(audio.bus, audio.config.channel);
    input.track.addEventListener("ended", () => {
      if (session === audio && audio.input === input) stop("The guitar input disconnected.");
    });
  }

  async function createAudio(route, initial) {
    const options = { sampleRate: SAMPLE_RATE, latencyHint: requestedLatency(route) ?? "interactive", renderSizeHint: BLOCK };
    if (route.output && store.get().outputSupported) options.sinkId = route.output;
    const context = new AudioContext(options);
    const audio = { context, config: { ...route }, voices: new Set() };
    if (initial) openingContext = context;
    try {
      if (context.sampleRate !== SAMPLE_RATE) throw new Error("ToanWood requires 48 kHz.");
      audio.bus = context.createGain();
      audio.bus.channelCount = 1;
      audio.bus.channelCountMode = "explicit";
      const input = await openInput(context, route.input, requestedLatency(route));
      audio.config.channel = Math.min(route.channel, input.count - 1);
      attachInput(audio, input);
      if (closed) throw new Error("Browser audio canceled.");
      if (initial) {
        meters.setPlayback(route.input, input);
        meters.startScan();
        if (context.state === "suspended") store.set({ status: "Click the page or press a key to enable audio." });
      }
      await context.resume();
      if (options.sinkId && context.sinkId !== options.sinkId) await context.setSinkId(options.sinkId);
      await context.audioWorklet.addModule("./worklet.js");
      audio.voice = await prepareVoice(audio, rig);
      attachVoice(audio, audio.voice, 0);
      if (input.track.readyState !== "live") throw new Error("The guitar input disconnected.");
      return audio;
    } catch (error) {
      await release(audio).catch(() => {});
      throw error;
    }
  }

  function activate(audio) {
    session = audio;
    setLevels(audio.voice.node);
    fade(audio, audio.voice, 0, 1);
    store.set({ config: audio.config, playing: true, status: "", diagnostics: diagnostics(audio) });
    meters.setPlayback(audio.config.input, audio.input);
    saveSettings();
    audio.latencyTimer = setInterval(() => store.set({ diagnostics: diagnostics(audio) }), 1000);
  }

  function unlock() {
    if (openingContext?.state === "suspended") openingContext.resume().catch(() => {});
    meters.resume();
  }

  async function stop(error) {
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
          if (closed || !route.input || !["NotFoundError", "OverconstrainedError", "NotReadableError"].includes(error.name)) throw error;
          audio = await createAudio({ ...route, input: "", channel: 0 }, true);
        }
        if (closed) return release(audio);
        activate(audio);
        refreshDevices().catch(() => {});
      } catch (error) {
        if (!closed) store.set({ error: error.name === "NotAllowedError" ? "Allow microphone access to play and meter inputs." : error.message, status: "" });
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
    if (!store.get().busy && permission?.state === "granted") startAudio();
  }

  async function changeRoute(route) {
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

  async function changeRig(next) {
    const audio = session;
    if (audio) {
      const voice = await prepareVoice(audio, next);
      if (closed || session !== audio) {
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
    await saveRig(rig).catch(() => {});
  }

  async function edit(task) {
    if (store.get().busy || closed) throw new Error("Wait for the current change to finish.");
    store.set({ busy: true, error: "" });
    try {
      await task();
    } finally {
      if (!closed) store.set({ busy: false });
    }
  }

  function capture(slot, included) {
    if (included && (included.file.size === 0 || included.file.size > 32 * 1024 * 1024)) {
      throw new Error("Choose a capture between 1 byte and 32 MiB.");
    }
    const captures = [...rig.captures];
    captures[slot] = included;
    const gear = included?.source?.gear;
    const ampMode = slot === 1 ? gear === "amp" ? 1 : ["amp-cab", "full-rig"].includes(gear) ? 2 : 0 : rig.ampMode;
    return edit(() => changeRig({ ...rig, captures, ampMode }));
  }

  return {
    store,
    catalog: browserCatalog,
    async start() {
      rig = await loadRig().catch(() => null) ?? rig;
      if (closed) return;
      publishRig();
      window.addEventListener("pointerdown", unlock, true);
      window.addEventListener("keydown", unlock, true);
      media?.addEventListener("devicechange", devicesChanged);
      await refreshDevices().catch(() => {});
      if (closed) return;
      startAudio();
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
          if (!session) startAudio();
          break;
        case "rig": await edit(() => changeRig({ ...rig, preset: action.preset })); break;
        case "amp_kind": await edit(() => changeRig({ ...rig, ampMode: ampModes[action.kind] ?? 0 })); break;
        case "reverb_mix": await edit(() => changeRig({ ...rig, mix: action.mix * 100 })); break;
        case "clear": await capture(action.slot, null); break;
        default: throw new Error("This control requires the local audio server.");
      }
    },
    importFile(slot, file) { return capture(slot, { file, name: file.name }); },
    async applyTone(slot, tone, model) { await capture(slot, await browserCatalog.download(tone, model)); },
  };
}
