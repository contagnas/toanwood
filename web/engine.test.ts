import assert from "node:assert/strict";
import { test } from "node:test";
import { setTimeout as delay } from "node:timers/promises";
import { z } from "zod/mini";
import { createBrowserEngine } from "./browser.ts";
import { createNativeEngine } from "./local-server.ts";
import { defaultConfig, type BrowserRig, type Model, type Tone } from "./types.ts";

const origin = "http://127.0.0.1:44100";
const token = "a".repeat(64);
const config = { ...defaultConfig };

function state(channel = 0, muted = false, scanStatus: string | null = null) {
  return {
    config: { ...config, channel }, backend: "default", requested: true, busy: false, playing: true,
    error: null, storage_error: null, input_db: 0, output_db: -12, muted, preset: 0, scene: 0,
    rigs: [{ name: "Dry", scenes: ["Dry"] }], captures: [null, null, null, null], standard_chain: true,
    amp_kind: null, stock_amp: null, stock_room: false, reverb_mix: null, meters: null, active_config: null,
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
  assert.equal(engine.store.get().muted, true);
  download.resolve(Response.json(state(1)));
  await result;
  assert.equal(engine.store.get().muted, true);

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
  assert.equal(engine.store.get().muted, false);

  devices = ["usb"];
  current = state(1, true, "Input scan complete.");
  await until(() => engine.store.get().inputs.some(input => input.id === "usb"));
  assert.equal(engine.store.get().inputs.some(input => input.id === "input"), false);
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
  await engine.control({ action: "retry_storage" });
  assert.equal(engine.store.get().storage_error, null);
  await engine.close();
  const reloaded = createBrowserEngine(storage);
  t.after(() => reloaded.close());
  await reloaded.start();
  assert.equal(reloaded.store.get().captures[1]?.name, "manual.nam");
});
