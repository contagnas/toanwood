import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { test, type TestContext } from "node:test";
import { setTimeout as delay } from "node:timers/promises";
import { z } from "zod/mini";
import { createBrowserEngine } from "./browser.ts";
import { createNativeEngine, nativeStateSchema } from "./local-server.ts";
import { createInputMeters } from "./inputs.ts";
import { canConnect, directGraph, edgeId, INPUT, makeEffect, moveEffect, OUTPUT, ports, removeEffects, signalPath, splitCable, wire } from "./effect-graph.ts";
import { BLOCK } from "./worklet-types.ts";
import { defaultConfig, type BrowserWorkspace, type Model, type Tone } from "./types.ts";

await test("removing consecutive effects reconnects surviving ports and leaves unrelated cables alone", () => {
  const graph = directGraph();
  graph.nodes.push(...["a", "b", "c", "mix", "unused"].map(id => ({ id, type: "gain", label: id, enabled: true, params: {} })));
  const incoming = { ...wire(INPUT, "a"), gain: 0.5 };
  const between = wire("a", "b");
  const outgoing = { ...wire("b", "mix", 2), gain: 0.25 };
  const parallel = wire("c", "mix", 3);
  const output = wire("mix", OUTPUT);
  graph.edges = [incoming, between, outgoing, parallel, output, wire(INPUT, "c"), wire(INPUT, "unused")];
  const next = removeEffects(graph, new Set(["a", "b"]), new Set([edgeId(incoming), edgeId(between), edgeId(outgoing)]));
  assert.deepEqual(next.edges.toSorted((a, b) => edgeId(a).localeCompare(edgeId(b))),
    [{ ...wire(INPUT, "mix", 2), gain: 0.125 }, parallel, output, wire(INPUT, "c"), wire(INPUT, "unused")]
      .toSorted((a, b) => edgeId(a).localeCompare(edgeId(b))));
  assert.deepEqual(signalPath(next), new Set([INPUT, "mix", "c", OUTPUT]));
  const disconnected = removeEffects(next, new Set(), new Set([edgeId(output)]));
  assert.equal(signalPath(disconnected).size, 0);
});

await test("moving an effect onto another cable rejoins its previous route", () => {
  const before = { ...wire(INPUT, "amp"), gain: 0.5 };
  const after = { ...wire("amp", "delay"), gain: 0.25 };
  const insertion = { ...wire("delay", "mix", 2), gain: 0.8 };
  const output = wire("mix", OUTPUT);
  const edges = [before, after, insertion, output];
  assert.equal(moveEffect(edges, after, "amp"), edges);
  assert.deepEqual(moveEffect(edges, insertion, "amp"), [
    wire("delay", "amp"), { ...wire("amp", "mix", 2), gain: 0.8 },
    output, { ...wire(INPUT, "delay"), gain: 0.125 },
  ]);
});

await test("both A/B outputs can connect to the same input and keep their ports when split", () => {
  const graph = directGraph();
  graph.nodes.push({ id: "switch", type: "ab_switch", label: "A/B Output Switch", enabled: true, params: {} });
  const outputA = wire("switch", OUTPUT);
  const outputB = wire("switch", OUTPUT, 0, 1);
  graph.edges = [wire(INPUT, "switch"), outputA];
  assert.equal(canConnect(graph, "switch", OUTPUT, 0, 0), false);
  assert.equal(canConnect(graph, "switch", OUTPUT, 0, 1), true);
  assert.equal(canConnect(graph, "switch", OUTPUT, 0, 2), false);
  graph.edges.push(outputB);
  assert.deepEqual(splitCable(graph.edges, outputB, "delay"), [
    wire(INPUT, "switch"), outputA, wire("switch", "delay", 0, 1), wire("delay", OUTPUT),
  ]);
});

await test("the A/B pedal has separate destinations for A and B cables", () => {
  const graph = directGraph();
  const pedal = makeEffect("ab_select", "switch", 0, 0);
  assert.ok(pedal);
  assert.equal(pedal?.label, "A/B Pedal");
  graph.nodes.push(pedal);
  assert.deepEqual(ports(pedal, "input"), ["A", "B"]);
  assert.deepEqual(ports(pedal, "output"), ["Output"]);
  const inputA = wire(INPUT, "switch");
  const inputB = wire(INPUT, "switch", 1);
  graph.edges = [inputA, wire("switch", OUTPUT)];
  assert.equal(canConnect(graph, INPUT, "switch", 0), false);
  assert.equal(canConnect(graph, INPUT, "switch", 1), true);
  assert.equal(canConnect(graph, INPUT, "switch", 2), false);
  graph.edges.push(inputB);
  assert.deepEqual(splitCable(graph.edges, inputB, "gain"), [
    inputA, wire("switch", OUTPUT), wire(INPUT, "gain"), wire("gain", "switch", 1),
  ]);
});

await test("instrument input and audio output only expose ports in their signal direction", () => {
  const graph = directGraph();
  graph.edges = [];
  assert.equal(canConnect(graph, INPUT, OUTPUT, 0), true);
  assert.equal(canConnect(graph, OUTPUT, INPUT, 0), false);
  assert.equal(canConnect(graph, INPUT, "missing", 0), false);
});

await test("the native contract preserves distinct requested and active rigs", async () => {
  const fixture: unknown = JSON.parse(await readFile(new URL("./native-state.json", import.meta.url), "utf8"));
  const state = nativeStateSchema.parse(fixture);
  assert.equal(state.preset, 1);
  assert.deepEqual(state.active_rig, { preset: 0, scene: 0, revision: 12 });
  assert.equal(state.active_config?.buffer_frames, 128);
  assert.equal(state.input_db, 3);
  assert.equal(state.output_db, -10);
  assert.equal(state.muted, true);
});

await test("the worklet produces complete audio within each render call", async t => {
  let port: MessagePort;
  Object.defineProperties(globalThis, {
    AudioWorkletProcessor: { configurable: true, value: class { readonly port = port; } },
    registerProcessor: { configurable: true, value: () => {} },
  });
  const { ToanWoodProcessor } = await import("./worklet.ts");
  const wasm = await readFile(new URL("../browser_dsp.wasm", import.meta.url));
  const module = new WebAssembly.Module(Uint8Array.from(wasm));
  const { port1, port2 } = new MessageChannel();
  t.after(() => { port1.close(); port2.close(); });
  port = port1;
  const status: unknown[] = [];
  port2.onmessage = (message: MessageEvent<unknown>) => status.push(message.data);
  const graph = directGraph();
  graph.nodes.push({ id: "boost", type: "gain", enabled: true, label: "Gain", params: { gainDb: 6.0206 } });
  graph.edges = [
    { ...wire(INPUT, OUTPUT), gain: .25 },
    wire(INPUT, "boost"),
    { ...wire("boost", OUTPUT), gain: .5 },
  ];
  const processor = new ToanWoodProcessor({ processorOptions: {
    module, graph: new TextEncoder().encode(JSON.stringify(graph)).buffer, captures: [], trim: 0, level: -12, mute: 0,
  } });
  await until(() => status.length > 0);
  assert.deepEqual(status[0], { ready: true, latencyFrames: 0 });
  for (const quantum of [BLOCK, 2 * BLOCK, 4 * BLOCK, 8 * BLOCK]) {
    const source = Float32Array.from({ length: quantum }, (_, i) => (i + 1) / 4096);
    const left = new Float32Array(quantum);
    const right = new Float32Array(quantum);
    assert.equal(processor.process([[source]], [[left, right]], {}), true);
    for (const [i, sample] of source.entries()) {
      assert(Math.abs((left[i] ?? 0) - sample * 1.25 * 10 ** (-12 / 20)) < 1e-6);
    }
    assert.deepEqual(left, right);
  }
  assert.equal(processor.process([], [[new Float32Array(192), new Float32Array(192)]], {}), false);
  await until(() => status.some(item => z.object({ error: z.string() }).safeParse(item).success));
});

await test("reconnecting the same input retries its meter probe", async t => {
  class Track extends EventTarget {
    readyState = "live";
    getSettings() { return { channelCount: 1 }; }
    stop() { this.readyState = "ended"; }
  }
  const tracks = new Map<string, Track>();
  const node = { connect() {}, disconnect() {}, getFloatTimeDomainData(samples: Float32Array) { samples.fill(0.1); } };
  const previousNavigator = Object.getOwnPropertyDescriptor(globalThis, "navigator");
  const previousContext = Object.getOwnPropertyDescriptor(globalThis, "AudioContext");
  t.after(() => {
    if (previousNavigator) Object.defineProperty(globalThis, "navigator", previousNavigator);
    if (previousContext) Object.defineProperty(globalThis, "AudioContext", previousContext);
    else Reflect.deleteProperty(globalThis, "AudioContext");
  });
  Object.defineProperties(globalThis, {
    navigator: { configurable: true, value: { mediaDevices: {
      getUserMedia({ audio }: { audio: { deviceId?: { exact: string } } }) {
        const track = new Track();
        tracks.set(audio.deviceId?.exact ?? "", track);
        return Promise.resolve({ getAudioTracks: () => [track], getTracks: () => [track] });
      },
    } } },
    AudioContext: { configurable: true, value: class {
      readonly state = "running";
      createMediaStreamSource() { return node; }
      createChannelSplitter() { return node; }
      createAnalyser() { return { ...node, fftSize: 0 }; }
      close() { return Promise.resolve(); }
    } },
  });
  const usb: MediaDeviceInfo = { kind: "audioinput", deviceId: "usb", groupId: "", label: "USB", toJSON: () => ({}) };
  let level = 0;
  let unavailable = false;
  const meters = createInputMeters({
    refreshDevices: () => Promise.resolve(), selected: () => ({ input: "usb", channel: 0 }),
    publish(inputs) {
      const selected = inputs.find(input => input.id === "usb");
      level = selected?.levels[0] ?? 0;
      unavailable = selected?.unavailable ?? false;
    },
  });
  t.after(() => meters.stopScan());
  meters.setDevices([usb]);
  await meters.startScan();
  await until(() => level > 0);
  const original = tracks.get("usb");
  assert(original);
  original.stop();
  original.dispatchEvent(new Event("ended"));
  assert.equal(unavailable, true);
  meters.setDevices([]);
  meters.setDevices([usb]);
  await until(() => level > 0);
  assert.notEqual(tracks.get("usb"), original);
  assert.equal(unavailable, false);
});

const origin = "http://127.0.0.1:44100";
const token = "a".repeat(64);
const config = { ...defaultConfig };

function browserRig(name: string, graph = directGraph()) {
  return { name, graph, captures: {}, history: { current: "initial", revisions: [
    { id: "initial", parent: null, label: "Initial rig", created_at: 1, graph, captures: {} },
  ] } };
}

function state(channel = 0, muted = false, scanStatus: string | null = null) {
  return {
    workspace_sync: false, workspace_revision: 1, history: null,
    config: { ...config, channel }, backend: "default", requested: true, busy: false, playing: true,
    error: null, storage_error: null, input_db: 0, output_db: -12, muted, preset: 0, scene: 0,
    rigs: [{ name: "Rig 1", scenes: [] }],
    graph: directGraph(), graph_captures: {},
    meters: null, active_config: null,
    active_rig: { preset: 0, scene: 0, revision: 1 }, rig_revision: 1,
    analysis: { enabled: false, reference: 440, chord: null, pitch: null },
    scan: { running: false, reports: [], status: scanStatus },
  };
}

function defer<T>() {
  let resolve = (_value: T): void => { throw new Error("Deferred response is uninitialized."); };
  const promise = new Promise<T>(commit => { resolve = commit; });
  return { resolve, promise };
}

async function until(predicate: () => boolean) {
  for (let i = 0; i < 100; i++) {
    if (predicate()) return;
    await delay(10);
  }
  assert.fail("Condition did not become true.");
}

function setupBrowser(values = new Map<string, string>()) {
  const window = new EventTarget();
  Object.defineProperties(globalThis, {
    window: { value: window, configurable: true },
    localStorage: { value: {
      getItem: (key: string) => values.get(key) ?? null,
      setItem: (key: string, value: string) => values.set(key, value),
      removeItem: (key: string) => values.delete(key),
    }, configurable: true },
  });
}

function nativeSockets(t: TestContext, initial = state()) {
  Object.defineProperty(globalThis, "location", { value: new URL(origin), configurable: true });
  let sequence = 0;
  function snapshot(current: ReturnType<typeof state>) {
    return { ...current, sequence: ++sequence };
  }
  type Snapshot = ReturnType<typeof snapshot>;
  const sockets = new Set<Socket>();
  class Socket {
    static OPEN = 1;
    readyState = 1;
    onopen?: () => void;
    onmessage?: (event: MessageEvent<string>) => void;
    onclose?: () => void;
    constructor(url: URL) {
      assert.equal(url.href, "ws://127.0.0.1:44100/api/v1/events");
      sockets.add(this);
      queueMicrotask(() => this.onopen?.());
    }
    send(secret: string) {
      assert.equal(secret, token);
      this.deliver(snapshot(initial));
    }
    deliver(data: Snapshot) {
      this.onmessage?.(new MessageEvent("message", { data: JSON.stringify(data) }));
    }
    close() {
      this.readyState = 3;
      sockets.delete(this);
      this.onclose?.();
    }
  }
  const original = globalThis.WebSocket;
  Object.defineProperty(globalThis, "WebSocket", { value: Socket, configurable: true });
  t.after(() => Object.defineProperty(globalThis, "WebSocket", { value: original, configurable: true }));
  return {
    snapshot,
    broadcast(data: Snapshot) { for (const socket of sockets) socket.deliver(data); },
  };
}

await test("native tabs share streamed snapshots while device enumeration is pending", async t => {
  const stream = nativeSockets(t);
  const probe = defer<Response>();
  let probes = 0;
  t.mock.method(globalThis, "fetch", (input: string) => {
    assert.equal(new URL(input).pathname, "/api/v1/devices");
    probes++;
    return probe.promise.then(response => response.clone());
  });
  const first = createNativeEngine({ origin, token }, error => assert.fail(String(error)));
  const next = createNativeEngine({ origin, token }, error => assert.fail(String(error)));
  t.after(async () => { await Promise.all([first.close(), next.close()]); });
  await Promise.all([first.start(), next.start()]);
  assert.equal(probes, 2);
  stream.broadcast(stream.snapshot(state(1, true)));
  for (const engine of [first, next]) {
    assert.equal(engine.store.get().config.channel, 1);
    assert.equal(engine.store.get().levels?.muted, true);
  }
  probe.resolve(Response.json({ backends: ["default"], devices: [] }));
  await until(() => next.store.get().backends.includes("default"));
});

await test("connecting merges browser rigs into an existing server and mirrors subsequent edits", async t => {
  const stream = nativeSockets(t, { ...state(), workspace_sync: true });
  let uploads = 0;
  let downloads = 0;
  let revision = 2;
  const saves: string[][] = [];
  t.mock.method(globalThis, "fetch", async (input: string, options?: RequestInit) => {
    const endpoint = new URL(input);
    if (endpoint.pathname === "/api/v1/devices") return Response.json({ backends: [], devices: [] });
    assert.equal(endpoint.pathname, "/api/v1/workspace");
    assert.equal(endpoint.search, "");
    if (options?.method === "POST") {
      assert(options.body instanceof Blob);
      const prefix = new DataView(await options.body.slice(0, 4).arrayBuffer());
      assert.deepEqual(JSON.parse(await options.body.slice(4, 4 + prefix.getUint32(0, true)).text()), {
        rigs: [browserRig("Browser rig")], files: [],
      });
      uploads++;
    } else {
      assert.equal(options?.method, "GET");
      downloads++;
    }
    const manifest = new TextEncoder().encode(JSON.stringify({
      revision, preset: 0, scene: 0, files: [],
      rigs: ["Local rig", "Browser rig", ...(revision > 2 ? ["New native rig"] : [])].map(name => ({
        name, graph: directGraph(), captures: {},
        baseline: { server: "server", id: name, name, scene: 0, digest: "hash", revision: name },
        history: { current: name, revisions: [{ id: name, parent: null, label: "Initial rig",
          created_at: 0, graph: directGraph(), captures: {} }] },
      })),
    }));
    const header = new ArrayBuffer(4);
    new DataView(header).setUint32(0, manifest.byteLength, true);
    return new Response(new Blob([header, manifest]));
  });
  const engine = createNativeEngine({ origin, token }, error => assert.fail(String(error)), {
    read: () => Promise.resolve({ preset: 0, rigs: [browserRig("Browser rig")], storageVersion: "browser-version" }),
    save: (workspace, expected) => {
      assert.equal(expected, saves.length ? "2" : "browser-version");
      saves.push(workspace.rigs.map(rig => rig.name));
      return Promise.resolve(String(revision));
    },
  });
  t.after(() => engine.close());
  await engine.start();
  await until(() => saves.length === 1);
  assert.equal(uploads, 1);
  assert.equal(downloads, 0);
  assert.deepEqual(saves[0], ["Local rig", "Browser rig"]);
  stream.broadcast(stream.snapshot({ ...state(), workspace_sync: true, workspace_revision: revision }));
  assert.equal(downloads, 0);
  revision++;
  stream.broadcast(stream.snapshot({ ...state(), workspace_sync: true, workspace_revision: revision }));
  await until(() => saves.length === 2);
  assert.equal(uploads, 1);
  assert.equal(downloads, 1);
  assert.deepEqual(saves[1], ["Local rig", "Browser rig", "New native rig"]);
});

await test("stale snapshots are ignored and mute bypasses a capture download", async t => {
  const stream = nativeSockets(t);
  const old = stream.snapshot(state());
  const download = defer<Response>();
  let catalogRequested = false;
  const muting: boolean[] = [];
  let heldLevels: ReturnType<typeof defer<Response>> | undefined;
  let devices = ["input"];
  let current = state();
  t.mock.method(globalThis, "fetch", (input: string, options?: RequestInit) => {
    const path = new URL(input).pathname;
    if (path === "/api/v1/devices") return Promise.resolve(Response.json({
      backends: [], devices: devices.map(id => ({ id, name: id, input_channels: [2] })),
    }));
    if (path === "/api/v1/catalog/apply") {
      catalogRequested = true;
      return download.promise;
    }
    assert.equal(path, "/api/v1/control");
    assert.equal(typeof options?.body, "string");
    const value: unknown = JSON.parse(typeof options?.body === "string" ? options.body : "");
    const action = z.object({ action: z.string(), muted: z.optional(z.boolean()) }).parse(value);
    if (action.action === "route") {
      current = state(1);
    } else {
      const muted = action.muted ?? false;
      muting.push(muted);
      current = state(1, muted);
      if (heldLevels) {
        const pending = heldLevels;
        heldLevels = undefined;
        return pending.promise;
      }
    }
    return Promise.resolve(Response.json(stream.snapshot(current)));
  });
  const engine = createNativeEngine({ origin, token }, error => assert.fail(String(error)));
  t.after(() => engine.close());
  await engine.start();
  await engine.control({ action: "route", config: { ...config, channel: 1 } });
  stream.broadcast(old);
  assert.equal(engine.store.get().config.channel, 1);

  const tone: Tone = { id: 1, title: "Tone", user: { username: "test" }, format: "nam", gear: "amp" };
  const model: Model = { id: 1, name: "Delayed", model_url: "https://www.tone3000.com/file" };
  const result = engine.applyTone(1, tone, model, { preset: 0, scene: 0, node: "test-capture" }, new AbortController().signal);
  await until(() => catalogRequested);
  const stale = stream.snapshot(state(1));
  await engine.control({ action: "levels", input_db: 0, output_db: -12, muted: true });
  assert.deepEqual(muting, [true]);
  download.resolve(Response.json(stale));
  await result;
  assert.equal(engine.store.get().levels?.muted, true);

  const levelsResponse = defer<Response>();
  heldLevels = levelsResponse;
  const first = engine.control({ action: "levels", input_db: 0, output_db: -18, muted: false });
  await until(() => muting.length === 2);
  const superseded = engine.control({ action: "levels", input_db: 0, output_db: -22, muted: true });
  const latest = engine.control({ action: "levels", input_db: 0, output_db: -26, muted: false });
  assert.deepEqual(muting, [true, false]);
  levelsResponse.resolve(Response.json(stream.snapshot(state(1, false))));
  await Promise.all([first, superseded, latest]);
  assert.deepEqual(muting, [true, false, false]);
  assert.equal(engine.store.get().levels?.muted, false);

  devices = ["usb"];
  stream.broadcast(stream.snapshot(state(1, true, "Input scan complete.")));
  await until(() => engine.telemetry.get().inputs.some(input => input.id === "usb"));
  assert.equal(engine.telemetry.get().inputs.some(input => input.id === "input"), false);
  assert.equal(engine.store.get().outputs.some(output => output.id === "usb"), true);
});

const ampTarget = { preset: 0, scene: 0, node: "test-amp" };
function addTestAmp() {
  const graph = directGraph();
  graph.nodes.push({ id: ampTarget.node, type: "nam", label: "NAM capture", enabled: true, params: {} });
  graph.edges = [wire(INPUT, ampTarget.node), wire(ampTarget.node, OUTPUT)];
  return graph;
}

await test("undo retains an alternate capture branch after a subsequent edit and reload", async t => {
  setupBrowser();
  let saved: BrowserWorkspace | undefined;
  const storage = {
    load: () => Promise.resolve(saved ?? { preset: 0, rigs: [browserRig("Rig 1", addTestAmp())] }),
    save: (rig: BrowserWorkspace) => { saved = rig; return Promise.resolve(); },
  };
  const engine = createBrowserEngine(storage);
  t.after(() => engine.close());
  await engine.start();
  const current = () => {
    const history = engine.store.get().history;
    assert(history);
    return history.current;
  };
  const initial = current();
  const withAmpPosition = (x: number) => {
    const graph = engine.store.get().graph;
    return { ...graph, nodes: graph.nodes.map(node => node.id === ampTarget.node ? { ...node, position: { x, y: 80 } } : node) };
  };
  await engine.control({ ...ampTarget, action: "graph", graph: withAmpPosition(40) });
  assert.equal(current(), initial);
  assert.equal(engine.store.get().history?.revisions.length, 1);
  await engine.importFile(1, new File(["first"], "First.nam"), ampTarget);
  const first = current();
  await engine.importFile(1, new File(["second"], "Second.nam"), ampTarget);
  const second = current();
  await engine.control({ ...ampTarget, action: "graph", graph: withAmpPosition(100) });
  assert.equal(current(), second);
  await engine.control({ ...ampTarget, action: "checkout", revision: first });
  assert.equal(engine.store.get().graph_captures[ampTarget.node]?.name, "First.nam");
  assert.equal(engine.store.get().graph.nodes.find(node => node.id === ampTarget.node)?.position?.x, 100);
  await engine.importFile(1, new File(["other"], "Other.nam"), ampTarget);
  const other = current();
  await engine.close();

  const reloaded = createBrowserEngine(storage);
  t.after(() => reloaded.close());
  await reloaded.start();
  const history = reloaded.store.get().history;
  assert.equal(history?.current, other);
  assert(history?.revisions.every(entry => entry.created_at > 0));
  assert.deepEqual(history?.revisions.filter(entry => entry.parent === first).map(entry => entry.id), [second, other]);
  await reloaded.control({ ...ampTarget, action: "checkout", revision: second });
  assert.equal(reloaded.store.get().graph_captures[ampTarget.node]?.name, "Second.nam");
});

await test("a delayed browser audition cannot replace a manual import and save failure is visible", async t => {
  setupBrowser(new Map([["toanwood.tone3000", JSON.stringify({
    access_token: "access", refresh_token: "refresh", expires_in: 120, expiresAt: Date.now() + 120000,
  })]]));
  const download = defer<Response>();
  let requested = false;
  t.mock.method(globalThis, "fetch", () => {
    requested = true;
    return download.promise;
  });
  let saved: BrowserWorkspace | undefined;
  let allowSave = false;
  const storage = {
    load: () => Promise.resolve(saved ?? { preset: 0, rigs: [browserRig("Rig 1")] }),
    save: (rig: BrowserWorkspace) => {
      if (!allowSave) return Promise.reject(new Error("Storage quota reached."));
      saved = rig;
      return Promise.resolve();
    },
  };
  const engine = createBrowserEngine(storage);
  t.after(async () => { await engine.close(); });
  await engine.start();
  await engine.control({ ...ampTarget, action: "graph", graph: addTestAmp() });
  const tone: Tone = { id: 1, title: "Tone", user: { username: "test" }, format: "nam", gear: "amp" };
  const model: Model = { id: 1, name: "Delayed", model_url: "https://www.tone3000.com/file" };
  const result = engine.applyTone(1, tone, model, ampTarget, new AbortController().signal);
  await until(() => requested);
  await engine.importFile(1, new File(["manual"], "manual.nam"), ampTarget);
  download.resolve(new Response("old"));
  await result;
  assert.equal(engine.store.get().graph_captures[ampTarget.node]?.name, "manual.nam");
  assert.match(engine.store.get().storage_error ?? "", /Could not save this rig/);
  allowSave = true;
  await engine.retryStorage();
  assert.equal(engine.store.get().storage_error, null);
  await engine.close();
  const reloaded = createBrowserEngine(storage);
  t.after(() => reloaded.close());
  await reloaded.start();
  assert.equal(reloaded.store.get().graph_captures[ampTarget.node]?.name, "manual.nam");
});

await test("switching a browser variant preserves the selected effect and NAM size", async t => {
  setupBrowser(new Map([["toanwood.tone3000", JSON.stringify({
    access_token: "access", refresh_token: "refresh", expires_in: 120, expiresAt: Date.now() + 120000,
  })]]));
  const modelBytes = JSON.stringify({ architecture: "SlimmableContainer", config: { submodels: [{}, {}] } });
  const tone: Tone = { id: 1, title: "Tone", user: { username: "test" }, format: "nam", gear: "amp" };
  const first: Model = { id: 11, name: "Clean", model_url: "https://www.tone3000.com/clean" };
  const next: Model = { id: 12, name: "Crunch", model_url: "https://www.tone3000.com/crunch" };
  const target = ampTarget;
  const signal = new AbortController().signal;
  let saved: BrowserWorkspace | undefined;
  t.mock.method(globalThis, "fetch", () => Promise.resolve(new Response(modelBytes)));
  const storage = {
    load: () => Promise.resolve(saved ?? { preset: 0, rigs: [browserRig("Rig 1")] }),
    save: (rig: BrowserWorkspace) => { saved = rig; return Promise.resolve(); },
  };
  const engine = createBrowserEngine(storage);
  t.after(() => engine.close());
  await engine.start();
  const graph = addTestAmp();
  await engine.control({ ...target, action: "graph", graph });
  await engine.applyTone(1, tone, first, target, signal);
  assert.equal(engine.store.get().graph_captures[target.node]?.size, "full");
  await engine.control({ ...target, action: "graph", graph: {
    ...graph, nodes: graph.nodes.map(node => node.id === target.node ? { ...node, params: { namSize: 0 } } : node),
  } });
  await engine.applyTone(1, tone, next, target, signal, first.id);
  assert.equal(engine.store.get().graph_captures[target.node]?.source?.modelId, next.id);
  assert.equal(engine.store.get().graph_captures[target.node]?.size, "lite");
  await assert.rejects(engine.applyTone(1, tone, next, target, signal, first.id), /capture changed/);
  assert.equal(saved?.rigs[0]?.graph.nodes.find(node => node.id === target.node)?.params.namSize, 0);
});

await test("a starter variant import saves its identity and keeps the NAM size", async t => {
  setupBrowser(new Map());
  const modelBytes = JSON.stringify({ architecture: "SlimmableContainer", config: { submodels: [{}, {}] } });
  const target = ampTarget;
  let saved: BrowserWorkspace | undefined;
  const storage = {
    load: () => Promise.resolve(saved ?? { preset: 0, rigs: [browserRig("Rig 1")] }),
    save: (rig: BrowserWorkspace) => { saved = rig; return Promise.resolve(); },
  };
  const engine = createBrowserEngine(storage);
  t.after(() => engine.close());
  const withVariant = (starterVariant: string) => {
    const graph = engine.store.get().graph;
    return { ...graph, nodes: graph.nodes.map(node => node.id === target.node ? { ...node, starterVariant, params: { namSize: 0 } } : node) };
  };
  await engine.start();
  await engine.control({ ...target, action: "graph", graph: addTestAmp() });
  await engine.importFile(1, new File([modelBytes], "Clean.nam"), { ...target, graph: withVariant("clean") });
  assert.equal(engine.store.get().graph_captures[target.node]?.size, "full");
  await engine.importFile(1, new File([modelBytes], "Crunch.nam"), { ...target, graph: withVariant("crunch"), keep_size: true });
  assert.equal(engine.store.get().graph_captures[target.node]?.size, "lite");
  assert.equal(saved?.rigs[0]?.graph.nodes.find(node => node.id === target.node)?.starterVariant, "crunch");
});
