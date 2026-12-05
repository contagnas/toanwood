import { createStore } from "./store.js";

const LOOPBACK = "http://127.0.0.1:44100";
const TOKEN_KEY = "toanwood.local-audio";
const localPage = ["127.0.0.1", "localhost", "[::1]"].includes(location.hostname);
const sleep = (ms, signal) => new Promise((resolve, reject) => {
  if (signal?.aborted) return reject(signal.reason);
  const timer = setTimeout(() => {
    signal?.removeEventListener("abort", cancel);
    resolve();
  }, ms);
  function cancel() { clearTimeout(timer); reject(signal.reason); }
  signal?.addEventListener("abort", cancel, { once: true });
});

function storedToken(origin) {
  try { return JSON.parse(localStorage.getItem(TOKEN_KEY))?.[origin]; } catch {}
}

function rememberToken(origin, token) {
  try {
    const tokens = JSON.parse(localStorage.getItem(TOKEN_KEY)) ?? {};
    tokens[origin] = token;
    localStorage.setItem(TOKEN_KEY, JSON.stringify(tokens));
  } catch {}
}

async function request(origin, path, options = {}) {
  const { token, data, file, method = data || file ? "POST" : "GET", signal, timeout = 5000, bootstrap } = options;
  const headers = {};
  if (token) headers.Authorization = `Bearer ${token}`;
  if (data) headers["Content-Type"] = "application/json";
  if (file) headers["Content-Type"] = "application/octet-stream";
  if (bootstrap) headers["X-ToanWood-Client"] = "1";
  const deadline = AbortSignal.timeout(timeout);
  const result = await fetch(`${origin}/api/v1${path}`, {
    method, headers, body: file ?? (data ? JSON.stringify(data) : undefined),
    cache: "no-store", credentials: "omit", mode: "cors", targetAddressSpace: "loopback",
    signal: signal ? AbortSignal.any([signal, deadline]) : deadline,
  });
  const value = await result.json();
  if (!result.ok) {
    const error = new Error(value.error ?? `Local server returned HTTP ${result.status}.`);
    error.status = result.status;
    throw error;
  }
  return value;
}

async function discover(origin, timeout) {
  try {
    const { app, version } = await request(origin, "/hello", { timeout });
    return app === "toanwood" && version === 1;
  } catch { return false; }
}

export async function findLocalServer(interactive = false, timeout = interactive ? 30000 : 1500) {
  if (!interactive && !localPage && !storedToken(LOOPBACK)) {
    // Avoid prompting again on every reload before the user opts into local audio.
    try {
      const permission = await navigator.permissions.query({ name: "loopback-network" });
      if (permission.state !== "granted") return null;
    } catch { return null; }
  }
  for (const origin of new Set(localPage ? [location.origin, LOOPBACK] : [LOOPBACK])) {
    if (!await discover(origin, timeout)) continue;
    if (origin === location.origin) {
      const { token } = await request(origin, "/bootstrap", { bootstrap: true });
      return { origin, token };
    }
    const token = storedToken(origin);
    if (token) {
      try {
        await request(origin, "/state", { token });
        return { origin, token };
      } catch { /* Restore control through pairing. */ }
    }
    return { origin };
  }
  return null;
}

export class LocalAudioUnavailable extends Error {}

export async function waitForLocalServer() {
  const deadline = performance.now() + 18000;
  do {
    const connection = await findLocalServer(true, Math.min(6000, Math.max(1, deadline - performance.now())));
    if (connection) return connection;
    await sleep(400);
  } while (performance.now() < deadline);
  throw new LocalAudioUnavailable("Couldn’t start ToanWood Local. If it’s already downloaded, open it once to set up browser launch.");
}

export async function connectFromPopup() {
  // Reserve a popup while the click still has transient activation.
  const popup = window.open("", "_blank", "popup,width=520,height=400");
  if (!popup) throw new Error("Allow pop-ups to pair with local ToanWood.");
  try {
    const found = await findLocalServer(true);
    if (!found) throw new LocalAudioUnavailable("Couldn’t reach ToanWood Local. Start it or allow localhost access in your browser.");
    if (found.token) return found;
    const state = crypto.randomUUID();
    const url = new URL("/pair", found.origin);
    url.search = new URLSearchParams({ origin: location.origin, state });
    const token = await new Promise((resolve, reject) => {
      const timeout = setTimeout(() => finish(new Error("Local audio pairing timed out.")), 120000);
      const watcher = setInterval(() => {
        if (popup.closed) finish(new Error("Local audio pairing was closed."));
      }, 500);
      function finish(error, value) {
        clearTimeout(timeout);
        clearInterval(watcher);
        window.removeEventListener("message", receive);
        if (error) reject(error);
        else resolve(value);
      }
      function receive(event) {
        if (event.source !== popup || event.origin !== found.origin || event.data?.state !== state
            || event.data?.type !== "toanwood-pair" || !/^[a-f0-9]{64}$/.test(event.data.token)) return;
        finish(null, event.data.token);
      }
      window.addEventListener("message", receive);
      popup.location.replace(url.href);
    });
    rememberToken(found.origin, token);
    return { origin: found.origin, token };
  } finally {
    popup.close();
  }
}

const params = fields => `?${new URLSearchParams(fields)}`;

function normalizeSource(source) {
  if (!source) return null;
  return { ...source, title: source.title, creator: source.creator, toneId: source.tone_id, url: source.tone_url };
}

export function createNativeEngine({ origin, token }, disconnected) {
  const store = createStore({ kind: "native", busy: true, config: { input: "default", output: "default" }, status: "Connecting to local audio…", inputs: [], outputs: [] });
  const abort = new AbortController();
  let finished = false;
  let devices = [];
  let backend;
  let revision = 0;
  let failures = 0;
  let actions = Promise.resolve();
  const send = (path, options) => request(origin, path, { token, signal: abort.signal, ...options });

  function channelLevel(peak) {
    return peak > 0 ? Math.max(0, Math.min(1, 1 + 20 * Math.log10(peak) / 60)) : 0;
  }

  function apply(state) {
    const current = state.config;
    const reports = state.scan.reports.filter(report =>
      devices.some(device => device.id === report.device.id));
    const nativeInputs = devices.filter(device => device.direction !== "Output");
    const items = [{ id: "default", name: "System default" }, ...nativeInputs];
    if (!items.some(item => item.id === current.input)) items.push({ id: current.input, name: "Saved input" });
    const inputs = items.map(device => {
      const report = reports.find(report => report.device.id === device.id);
      const active = state.active_config?.input === device.id;
      const levels = active
        ? state.meters?.input_peaks?.map(channelLevel) ?? []
        : report?.levels.map(level => channelLevel(level.peak)) ?? [];
      return { id: device.id, label: device.name, count: device.id === current.input ? current.input_channels : report?.channels || device.input_channels?.[0] || 2,
        levels, unavailable: Boolean(report?.error), counts: device.input_channels };
    });
    store.set({
      ...state, inputs,
      outputs: devices.filter(device => device.direction !== "Input"),
      outputSupported: true,
      captures: state.captures.map(capture => capture && { ...capture, source: normalizeSource(capture.source) }),
      status: state.playing ? "" : state.busy ? "Opening native audio…" : "Local audio is idle.",
    });
  }

  async function refreshDevices(name) {
    const result = await send(`/devices${params({ backend: name })}`);
    devices = result.devices;
    backend = name;
    store.set({ backends: result.backends });
  }

  async function poll() {
    while (!finished) {
      const before = revision;
      try {
        const state = await send("/state");
        const name = state.backend ?? state.config.backend;
        if (backend !== name) {
          try { await refreshDevices(name); } catch (error) { store.set({ deviceError: error.message }); }
        }
        if (!finished && before === revision) apply(state);
        failures = 0;
      } catch (error) {
        if (!abort.signal.aborted && ++failures >= 3) {
          disconnected(error);
          return;
        }
      }
      await sleep(225, abort.signal).catch(() => {});
    }
  }

  function change(path, options) {
    revision++;
    const perform = async () => {
      const state = await send(path, options);
      if (state.config) apply(state);
      return state;
    };
    const next = actions.catch(() => {}).then(perform);
    actions = next;
    return next;
  }

  const catalog = {
    session: () => send("/catalog/session"),
    async authorize(signal, selection) {
      const popup = window.open("", "_blank", "popup,width=960,height=760");
      if (!popup) throw new Error("Allow pop-ups for ToanWood to open TONE3000.");
      try {
        const { url } = await send("/catalog/authorize", { data: selection ?? {} });
        signal.throwIfAborted();
        popup.location.replace(url);
        do {
          await sleep(400, signal);
          const state = await send("/catalog/session");
          if (state.error) throw new Error(state.error);
          if (!state.busy) return state.tone_id;
        } while (!signal.aborted);
        signal.throwIfAborted();
      } finally {
        popup.close();
        if (signal.aborted) send("/catalog/cancel", { data: {} }).catch(() => {});
      }
    },
    async feed(slot, feed, page) {
      const result = await send(`/catalog/feed${params({ slot, feed, page })}`);
      return { data: result.data, more: page < result.total_pages };
    },
    tone: id => send(`/catalog/tone${params({ id })}`),
    models: (tone, architecture, page) => send(`/catalog/models${params({ tone: tone.id, architecture, page })}`),
    signout: () => send("/catalog/signout", { data: {} }),
  };

  return {
    store, catalog,
    enableBrowserLaunch: origin === location.origin
      ? () => send("/launch-handler", { method: "POST" })
      : null,
    async start() {
      const current = await send("/state");
      if (!current.requested && !current.playing) await change("/control", { data: { action: "play" } });
      poll();
    },
    close() {
      finished = true;
      abort.abort();
    },
    control(data) { return change("/control", { data }); },
    importFile(slot, file) {
      const { preset, scene } = store.get();
      return change(`/capture${params({ preset, scene, slot, name: file.name })}`, { file, timeout: 30000 });
    },
    applyTone(slot, tone, model, target = store.get()) {
      const { preset, scene } = target;
      return change("/catalog/apply", { data: { preset, scene, slot, tone: tone.id, model: model.id }, timeout: 45000 });
    },
  };
}
