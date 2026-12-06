import type { AudioConfig, InputDevice } from "./types.ts";

const SAMPLE_RATE = 48000;
const captureSettings = {
  channelCount: { ideal: 2 }, sampleRate: { ideal: SAMPLE_RATE },
  echoCancellation: false, noiseSuppression: false, autoGainControl: false,
};

export async function openInput(context: AudioContext, deviceId: string, latency?: number) {
  const constraints: MediaTrackConstraints = { ...captureSettings };
  if (deviceId) constraints.deviceId = { exact: deviceId };
  if (latency !== undefined) constraints.latency = { ideal: latency };
  const stream = await navigator.mediaDevices.getUserMedia({ audio: constraints, video: false });
  try {
    const track = stream.getAudioTracks()[0];
    if (track?.readyState !== "live") throw new Error("The selected device supplied no active audio track.");
    const count = Math.min(32, Math.max(1, track.getSettings().channelCount ?? 1));
    const source = context.createMediaStreamSource(stream);
    const splitter = context.createChannelSplitter(count);
    source.connect(splitter);
    const analysers = Array.from({ length: count }, (_, channel) => {
      const analyser = context.createAnalyser();
      analyser.fftSize = 4096;
      splitter.connect(analyser, channel);
      return analyser;
    });
    return { stream, track, count, source, splitter, analysers };
  } catch (error) {
    stream.getTracks().forEach(track => track.stop());
    throw error;
  }
}

export type OpenInput = Awaited<ReturnType<typeof openInput>>;

export function releaseInput(input?: OpenInput) {
  if (!input) return;
  input.source.disconnect();
  input.splitter.disconnect();
  input.stream.getTracks().forEach(track => track.stop());
}

interface MeterScan {
  context: AudioContext;
  probes: Map<string, OpenInput>;
  failed: Set<string>;
  pending: Map<string, symbol>;
  ready: boolean;
}

interface MeterOptions {
  refreshDevices(): Promise<void>;
  publish(inputs: InputDevice[]): void;
  selected(): Pick<AudioConfig, "input" | "channel">;
}

export function createInputMeters({ refreshDevices, publish, selected }: MeterOptions) {
  let devices: { id: string; label: string }[] = [];
  let defaultAlias: string | undefined;
  let active: { id: string; input: OpenInput } | undefined;
  let scan: MeterScan | undefined;
  let timer: ReturnType<typeof setInterval> | undefined;
  const channelCounts = new Map<string, number>();
  const samples = new Float32Array(4096);

  function key(id: string) {
    return id || defaultAlias || "";
  }

  function inputFor(id: string) {
    const deviceId = key(id);
    const input = active && deviceId === key(active.id) ? active.input : scan?.probes.get(deviceId);
    return input?.track.readyState === "live" ? input : undefined;
  }

  function meterLevel(analyser?: AnalyserNode) {
    if (!analyser) return 0;
    analyser.getFloatTimeDomainData(samples);
    let peak = 0;
    for (const value of samples) peak = Math.max(peak, Math.abs(value));
    return peak > 0 ? Math.max(0, Math.min(1, 1 + 20 * Math.log10(peak) / 60)) : 0;
  }

  function draw() {
    const selection = selected();
    const items = [{ id: "", label: "System default" }, ...devices];
    if (selection.input && !items.some(device => device.id === selection.input)) {
      items.push({ id: selection.input, label: "Saved input" });
    }
    const levels = new Map<OpenInput, number[]>();
    publish(items.map(({ id, label }) => {
      const input = inputFor(id);
      if (input && !levels.has(input)) levels.set(input, input.analysers.map(meterLevel));
      const count = input?.count ?? channelCounts.get(key(id))
        ?? (id === selection.input ? selection.channel + 1 : 1);
      return {
        id, label, count, levels: input ? levels.get(input) ?? [] : [],
        unavailable: !input && Boolean(scan?.failed.has(key(id))),
      };
    }));
  }

  function updateMetering() {
    if ((active || scan) && timer === undefined) timer = setInterval(draw, 55);
    if (!active && !scan && timer !== undefined) {
      clearInterval(timer);
      timer = undefined;
    }
    draw();
  }

  async function probe(current: MeterScan, id: string, failedIsFatal = false) {
    if (scan !== current || current.pending.has(id) || inputFor(id)) return;
    const request = Symbol();
    current.pending.set(id, request);
    const isCurrent = () => scan === current && current.pending.get(id) === request;
    try {
      const input = await openInput(current.context, id);
      if (!isCurrent() || active && key(active.id) === id) {
        releaseInput(input);
        return;
      }
      current.probes.set(id, input);
      channelCounts.set(id, input.count);
      input.track.addEventListener("ended", () => {
        if (scan !== current || current.probes.get(id) !== input) return;
        current.probes.delete(id);
        current.failed.add(id);
        releaseInput(input);
        draw();
      });
    } catch (error) {
      if (isCurrent()) {
        if (failedIsFatal) throw error;
        current.failed.add(id);
      }
    } finally {
      if (isCurrent()) {
        current.pending.delete(id);
        draw();
      }
    }
  }

  function updateProbes() {
    if (!scan?.ready) return;
    const current = scan;
    const wanted = new Set([key(""), ...devices.map(device => device.id)]);
    for (const id of current.failed) {
      if (!wanted.has(id)) current.failed.delete(id);
    }
    for (const id of current.pending.keys()) {
      if (!wanted.has(id)) current.pending.delete(id);
    }
    for (const [id, input] of current.probes) {
      if (!wanted.has(id) || active && key(active.id) === id) {
        current.probes.delete(id);
        releaseInput(input);
      }
    }
    for (const id of wanted) {
      if (!current.failed.has(id)) void probe(current, id);
    }
  }

  function setDevices(all: MediaDeviceInfo[]) {
    const inputs = all.filter(device => device.kind === "audioinput" && device.deviceId);
    const fallback = inputs.find(device => device.deviceId === "default");
    defaultAlias = fallback?.groupId
      ? inputs.find(device => device.deviceId !== "default" && device.groupId === fallback.groupId
          && fallback.label.endsWith(device.label))?.deviceId
      : undefined;
    devices = inputs.filter(device => device.deviceId !== "default")
      .map((device, index) => ({ id: device.deviceId, label: device.label || `Input ${index + 1}` }));
    updateProbes();
    draw();
  }

  function setPlayback(id = "", input?: OpenInput) {
    active = input ? { id, input } : undefined;
    if (input) channelCounts.set(key(id), input.count);
    updateProbes();
    draw();
    updateMetering();
  }

  function stopScan() {
    const current = scan;
    if (!current) return;
    scan = undefined;
    for (const input of current.probes.values()) releaseInput(input);
    current.context.close().catch(() => {});
    draw();
    updateMetering();
  }

  async function startScan() {
    if (scan || !navigator.mediaDevices?.getUserMedia || typeof AudioContext === "undefined") return;
    let current: MeterScan | undefined;
    try {
      const context = new AudioContext({ sinkId: { type: "none" } });
      current = { context, probes: new Map(), failed: new Set(), pending: new Map(), ready: false };
      scan = current;
      resume();
      if (!active && !devices.length) await probe(current, "", true);
      if (scan !== current) return;
      await refreshDevices();
      if (scan !== current) return;
      current.ready = true;
      updateProbes();
      updateMetering();
    } catch {
      if (scan === current) stopScan();
    }
  }

  function resume() {
    if (scan?.context.state === "suspended") scan.context.resume().catch(() => {});
  }

  draw();
  return { setDevices, setPlayback, startScan, stopScan, resume, draw };
}
