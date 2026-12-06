import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { test } from "node:test";
import { setTimeout as delay } from "node:timers/promises";
import { z } from "zod/mini";
import { createBrowserEngine } from "./browser.ts";
import { createNativeEngine, nativeStateSchema } from "./local-server.ts";
import { createInputMeters } from "./inputs.ts";
import { BLOCK } from "./worklet-types.ts";
import { defaultConfig, type BrowserRig, type Model, type Tone } from "./types.ts";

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
  const processor = new ToanWoodProcessor({ processorOptions: {
    module, captures: [], lite: [], preset: 0, ampMode: 0, mix: 0.22, trim: 0, level: -12, mute: 0,
  } });
  await until(() => status.length > 0);
  assert.deepEqual(status[0], { ready: true });
  for (const quantum of [BLOCK, 2 * BLOCK, 4 * BLOCK, 8 * BLOCK]) {
    const source = Float32Array.from({ length: quantum }, (_, i) => (i + 1) / 4096);
    const left = new Float32Array(quantum);
    const right = new Float32Array(quantum);
    assert.equal(processor.process([[source]], [[left, right]], {}), true);
    for (const [i, sample] of source.entries()) {
      assert(Math.abs((left[i] ?? 0) - sample * 10 ** (-12 / 20)) < 1e-6);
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

function state(channel = 0, muted = false, scanStatus: string | null = null) {
  return {
    config: { ...config, channel }, backend: "default", requested: true, busy: false, playing: true,
    error: null, storage_error: null, input_db: 0, output_db: -12, muted, preset: 0, scene: 0,
    rigs: [{ name: "Dry", scenes: ["Dry"] }], captures: [null, null, null, null], standard_chain: true,
    amp_kind: null, stock_amp: null, stock_room: false, reverb_mix: null, meters: null, active_config: null,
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

await test("native snapshots cannot regress a committed route, and mute bypasses a download", async t => {
  Object.defineProperty(globalThis, "location", { value: new URL(origin), configurable: true });
  const oldPoll = defer<Response>();
  const download = defer<Response>();
  let current = state();
  let channelCommitted = false;
  let stateRequests = 0;
  let catalogRequested = false;
  const muting: boolean[] = [];
  let heldLevels: ReturnType<typeof defer<Response>> | undefined;
  let devices = ["input"];
  t.mock.method(globalThis, "fetch", (input: string, options?: RequestInit) => {
    const path = new URL(input).pathname;
    if (path === "/api/v1/state") return ++stateRequests === 2 ? oldPoll.promise : Promise.resolve(Response.json(current));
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
      channelCommitted = true;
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
    return Promise.resolve(Response.json(current));
  });
  const engine = createNativeEngine({ origin, token }, error => assert.fail(String(error)));
  t.after(() => engine.close());
  await engine.start();
  await until(() => stateRequests === 2);
  await engine.control({ action: "route", config: { ...config, channel: 1 } });
  assert.equal(channelCommitted, true);
  oldPoll.resolve(Response.json(state()));
  await delay(40);
  assert.equal(engine.store.get().config.channel, 1);

  const tone: Tone = { id: 1, title: "Tone", user: { username: "test" }, format: "nam", gear: "amp" };
  const model: Model = { id: 1, name: "Delayed", model_url: "https://www.tone3000.com/file" };
  const result = engine.applyTone(1, tone, model, { preset: 0, scene: 0 }, new AbortController().signal);
  await until(() => catalogRequested);
  await engine.control({ action: "levels", input_db: 0, output_db: -12, muted: true });
  assert.deepEqual(muting, [true]);
  assert.equal(engine.store.get().levels?.muted, true);
  download.resolve(Response.json(state(1)));
  await result;
  assert.equal(engine.store.get().levels?.muted, true);

  const levelsResponse = defer<Response>();
  heldLevels = levelsResponse;
  const first = engine.control({ action: "levels", input_db: 0, output_db: -18, muted: false });
  await until(() => muting.length === 2);
  const superseded = engine.control({ action: "levels", input_db: 0, output_db: -22, muted: true });
  const latest = engine.control({ action: "levels", input_db: 0, output_db: -26, muted: false });
  assert.deepEqual(muting, [true, false]);
  levelsResponse.resolve(Response.json(state(1, false)));
  await Promise.all([first, superseded, latest]);
  assert.deepEqual(muting, [true, false, false]);
  assert.equal(engine.store.get().levels?.muted, false);

  devices = ["usb"];
  current = state(1, true, "Input scan complete.");
  await until(() => engine.telemetry.get().inputs.some(input => input.id === "usb"));
  assert.equal(engine.telemetry.get().inputs.some(input => input.id === "input"), false);
  assert.equal(engine.store.get().outputs.some(output => output.id === "usb"), true);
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
  let saved: BrowserRig | undefined;
  let allowSave = false;
  const storage = {
    load: () => Promise.resolve(saved),
    save: (rig: BrowserRig) => {
      if (!allowSave) return Promise.reject(new Error("Storage quota reached."));
      saved = rig;
      return Promise.resolve();
    },
  };
  const engine = createBrowserEngine(storage);
  t.after(async () => { await engine.close(); });
  await engine.start();
  const tone: Tone = { id: 1, title: "Tone", user: { username: "test" }, format: "nam", gear: "amp" };
  const model: Model = { id: 1, name: "Delayed", model_url: "https://www.tone3000.com/file" };
  const result = engine.applyTone(1, tone, model, { preset: 1, scene: 0 }, new AbortController().signal);
  await until(() => requested);
  await engine.importFile(1, new File(["manual"], "manual.nam"));
  download.resolve(new Response("old"));
  await result;
  assert.equal(engine.store.get().captures[1]?.name, "manual.nam");
  assert.match(engine.store.get().storage_error ?? "", /Could not save this rig/);
  allowSave = true;
  await engine.retryStorage();
  assert.equal(engine.store.get().storage_error, null);
  await engine.close();
  const reloaded = createBrowserEngine(storage);
  t.after(() => reloaded.close());
  await reloaded.start();
  assert.equal(reloaded.store.get().captures[1]?.name, "manual.nam");
});

await test("switching a browser variant preserves the selected size and amp type", async t => {
  setupBrowser(new Map([["toanwood.tone3000", JSON.stringify({
    access_token: "access", refresh_token: "refresh", expires_in: 120, expiresAt: Date.now() + 120000,
  })]]));
  const modelBytes = JSON.stringify({ architecture: "SlimmableContainer", config: { submodels: [{}, {}] } });
  const tone: Tone = { id: 1, title: "Tone", user: { username: "test" }, format: "nam", gear: "amp" };
  const first: Model = { id: 11, name: "Clean", model_url: "https://www.tone3000.com/clean" };
  const next: Model = { id: 12, name: "Crunch", model_url: "https://www.tone3000.com/crunch" };
  const target = { preset: 1, scene: 0 };
  const signal = new AbortController().signal;
  let saved: BrowserRig | undefined;
  t.mock.method(globalThis, "fetch", () => Promise.resolve(new Response(modelBytes)));
  const storage = {
    load: () => Promise.resolve(saved),
    save: (rig: BrowserRig) => { saved = rig; return Promise.resolve(); },
  };
  const engine = createBrowserEngine(storage);
  t.after(() => engine.close());
  await engine.start();
  await engine.applyTone(1, tone, first, target, signal);
  assert.equal(engine.store.get().captures[1]?.size, "full");
  await engine.control({ ...target, action: "nam_size", slot: 1, size: "lite" });
  await engine.control({ ...target, action: "amp_kind", kind: "amp_and_cab" });
  await engine.applyTone(1, tone, next, target, signal, first.id);
  assert.equal(engine.store.get().captures[1]?.source?.modelId, next.id);
  assert.equal(engine.store.get().captures[1]?.size, "lite");
  assert.equal(engine.store.get().amp_kind, "amp_and_cab");
  await assert.rejects(engine.applyTone(1, tone, next, target, signal, first.id), /capture changed/);
  assert.equal(saved?.captures[1]?.size, "lite");
});
