import { z } from "zod/mini";
import {
  activeRigSchema, analysisSchema, apiErrorSchema, catalogPage, configSchema, defaultConfig, errorMessage,
  graphSchema, levelsSchema, metersSchema, modelSchema, namSizeSchema, pairingMessageSchema, parseStored, queryParams, rigBaselineSchema, rigHistorySchema, rigNameSchema, rigRevisionSchema,
  tokenSchema, toneSchema, userSchema,
  type BrowserRig, type BrowserWorkspace, type SavedBrowserWorkspace, type CaptureDestination, type CatalogService, type LevelChanges, type NativeControl, type NativeEngine, type NativeEngineState, type NativeTelemetry, type Query,
  type SharedControl, type Slot,
} from "./types.ts";
import { createStore } from "./store.ts";
import { directGraph } from "./effect-graph.ts";
import { matchesTrendingGear } from "./tone3000.ts";

const LOOPBACK = "http://127.0.0.1:44100";
const TOKEN_KEY = "toanwood.local-audio";
const sleep = (ms: number, signal?: AbortSignal) => new Promise<void>((resolve, reject) => {
  if (signal?.aborted) return reject(signal.reason);
  const timer = setTimeout(() => {
    signal?.removeEventListener("abort", cancel);
    resolve();
  }, ms);
  function cancel() { clearTimeout(timer); reject(signal?.reason); }
  signal?.addEventListener("abort", cancel, { once: true });
});

const savedTokens = z.record(z.string(), tokenSchema);
function storedToken(origin: string) {
  try { return parseStored(TOKEN_KEY, savedTokens)?.[origin]; } catch { return undefined; }
}

function rememberToken(origin: string, token: string) {
  try {
    const tokens = parseStored(TOKEN_KEY, savedTokens) ?? {};
    tokens[origin] = token;
    localStorage.setItem(TOKEN_KEY, JSON.stringify(tokens));
  } catch {}
}

interface RequestOptions {
  token?: string;
  data?: SharedControl | NativeControl | { action: "play" } | { architecture: "2" }
    | (CaptureDestination & { slot: Slot; tone: number; model: number; expected_model?: number | undefined }) | Record<string, never>;
  file?: Blob;
  signal?: AbortSignal;
  timeout?: number;
  bootstrap?: boolean;
}

async function requestResponse(origin: string, path: string, options: RequestOptions = {}) {
  const { token, data, file, signal, timeout = 5000, bootstrap } = options;
  const headers: Record<string, string> = {};
  if (token) headers.Authorization = `Bearer ${token}`;
  if (data) headers["Content-Type"] = "application/json";
  if (file) headers["Content-Type"] = "application/octet-stream";
  if (bootstrap) headers["X-ToanWood-Client"] = "1";
  const deadline = AbortSignal.timeout(timeout);
  const result = await fetch(`${origin}/api/v1${path}`, {
    method: data || file ? "POST" : "GET", headers, body: file ?? (data ? JSON.stringify(data) : null),
    cache: "no-store", credentials: "omit", mode: "cors", targetAddressSpace: "loopback",
    signal: signal ? AbortSignal.any([signal, deadline]) : deadline,
  });
  if (!result.ok) {
    const value: unknown = await result.json();
    const details = apiErrorSchema.safeParse(value);
    throw new Error(details.success ? details.data.error : `Local server returned HTTP ${result.status}.`);
  }
  return result;
}

async function request<T>(schema: z.ZodMiniType<T>, origin: string, path: string, options?: RequestOptions): Promise<T> {
  return schema.parse(await (await requestResponse(origin, path, options)).json());
}

async function discover(origin: string, timeout: number) {
  try {
    const { app, version } = await request(z.object({ app: z.string(), version: z.number() }), origin, "/hello", { timeout });
    return app === "toanwood" && version === 1;
  } catch { return false; }
}

export type LocalConnection = { origin: string; token?: string };
export type PairedConnection = { origin: string; token: string };

export async function findLocalServer(interactive = false, timeout = interactive ? 30000 : 1500): Promise<LocalConnection | null> {
  const localPage = ["127.0.0.1", "localhost", "[::1]"].includes(location.hostname);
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
      const { token } = await request(z.object({ token: tokenSchema }), origin, "/bootstrap", { bootstrap: true });
      return { origin, token };
    }
    const token = storedToken(origin);
    if (token) {
      try {
        await request(z.object({}), origin, "/session", { token });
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
    if (found.token) return { origin: found.origin, token: found.token };
    const origin = found.origin;
    const state = crypto.randomUUID();
    const url = new URL("/pair", found.origin);
    url.search = queryParams({ origin: location.origin, state }).toString();
    const token = await new Promise<string>((resolve, reject) => {
      const timeout = setTimeout(() => finish(new Error("Local audio pairing timed out.")), 120000);
      const watcher = setInterval(() => {
        if (popup.closed) finish(new Error("Local audio pairing was closed."));
      }, 500);
      function finish(result: Error | string) {
        clearTimeout(timeout);
        clearInterval(watcher);
        window.removeEventListener("message", receive);
        if (result instanceof Error) reject(result);
        else resolve(result);
      }
      function receive(event: MessageEvent<unknown>) {
        if (event.source !== popup || event.origin !== origin) return;
        const message = pairingMessageSchema.safeParse(event.data);
        if (message.success && message.data.state === state) finish(message.data.token);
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

const params = (fields: Query) => `?${queryParams(fields)}`;
const deviceSchema = z.object({
  id: z.string(), name: z.string(), direction: z.optional(z.string()), input_channels: z.optional(z.array(z.number())),
});
const nativeSourceSchema = z.object({
  tone_id: z.number(), title: z.string(), creator: z.string(), tone_url: z.nullish(z.string()),
  provider: z.optional(z.string()), license: z.optional(z.string()),
  model: z.nullish(z.object({ id: z.number(), name: z.string(), download_url: z.optional(z.string()) })),
});
const nativeCaptureSchema = z.object({
  name: z.string(), source: z.nullable(nativeSourceSchema), size: z.nullish(namSizeSchema),
});
const scanSchema = z.object({
  running: z.boolean(), status: z.nullable(z.string()),
  reports: z.array(z.object({
    device: deviceSchema, channels: z.number(), error: z.nullable(z.string()),
    levels: z.array(z.object({ peak: z.number() })),
  })),
});
export const nativeStateSchema = z.extend(levelsSchema, {
  config: configSchema, backend: z.nullable(z.string()), requested: z.boolean(), busy: z.boolean(), playing: z.boolean(),
  workspace_sync: z.boolean(), workspace_revision: z.number(),
  history: z.nullable(rigHistorySchema),
  error: z.nullable(z.string()), storage_error: z.nullable(z.string()), preset: z.number(), scene: z.number(),
  rigs: z.array(rigNameSchema), graph: graphSchema, graph_captures: z.record(z.string(), nativeCaptureSchema),
  meters: z.nullable(metersSchema), active_config: z.nullable(configSchema),
  analysis: analysisSchema, scan: scanSchema, active_rig: z.nullable(activeRigSchema), rig_revision: z.number(),
});
const snapshotSchema = z.extend(nativeStateSchema, { sequence: z.number() });
type Snapshot = z.infer<typeof snapshotSchema>;
type Device = z.infer<typeof deviceSchema>;
const nativeSessionSchema = z.object({
  user: z.nullish(userSchema), busy: z.optional(z.boolean()), error: z.nullish(z.string()), tone_id: z.nullish(z.number()),
});
function normalizeSource(source: z.infer<typeof nativeSourceSchema> | null) {
  return source && {
    title: source.title, creator: source.creator, toneId: source.tone_id, url: source.tone_url,
    modelId: source.model?.id, model: source.model?.name,
    provider: source.provider, license: source.license, downloadUrl: source.model?.download_url,
  };
}

function workspaceUpload(workspace: BrowserWorkspace) {
  const files: File[] = [];
  const indexes = new Map<File, number>();
  function snapshot({ graph, captures }: Pick<BrowserRig, "graph" | "captures">) {
    return {
      graph,
      captures: Object.fromEntries(graph.nodes.flatMap(node => {
        const capture = captures[node.id];
        if (!capture) return [];
        let file = indexes.get(capture.file);
        if (file === undefined) {
          file = files.length;
          indexes.set(capture.file, file);
          files.push(capture.file);
        }
        const source = capture.source;
        return [[node.id, { name: capture.name, bytes: capture.file.size, file, source: source && {
          provider: source.provider ?? "TONE3000", tone_id: source.toneId, title: source.title,
          creator: source.creator, license: source.license ?? "", tone_url: source.url,
          model: source.modelId === undefined ? undefined : {
            id: source.modelId, name: source.model ?? capture.name, download_url: source.downloadUrl,
          },
        } }]];
      })),
    };
  }
  const rigs = workspace.rigs.map(rig => ({
    name: rig.name, baseline: rig.baseline, ...snapshot(rig),
    history: { current: rig.history.current, revisions: rig.history.revisions.map(entry => ({
      id: entry.id, parent: entry.parent, label: entry.label, created_at: entry.created_at, ...snapshot(entry),
    })) },
  }));
  const manifest = new TextEncoder().encode(JSON.stringify({
    rigs, files: files.map(file => file.size),
  }));
  const prefix = new ArrayBuffer(4);
  new DataView(prefix).setUint32(0, manifest.byteLength, true);
  return new Blob([prefix, manifest, ...files]);
}

const wireGraphSchema = z.object({
  graph: graphSchema,
  captures: z.record(z.string(), z.extend(nativeCaptureSchema, {
    bytes: z.int().check(z.minimum(1)), file: z.int().check(z.minimum(0)),
  })),
});
const wireRevisionSchema = z.extend(wireGraphSchema, rigRevisionSchema.shape);
const workspaceManifest = z.object({
  revision: z.number(), preset: z.int().check(z.minimum(0)), scene: z.number(),
  files: z.array(z.int().check(z.minimum(1))),
  rigs: z.array(z.extend(wireGraphSchema, {
    name: z.string(), baseline: rigBaselineSchema,
    history: z.object({ current: z.string(), revisions: z.array(wireRevisionSchema) }),
  })),
});

async function decodeWorkspace(body: Blob) {
  const header = new DataView(await body.slice(0, 4).arrayBuffer());
  let offset = 4 + header.getUint32(0, true);
  const metadata = workspaceManifest.parse(JSON.parse(await body.slice(4, offset).text()));
  const blobs = metadata.files.map(length => {
    const bytes = body.slice(offset, offset + length);
    offset += length;
    return bytes;
  });
  const files = new Map<number, File>();
  function snapshot({ graph, captures }: z.infer<typeof wireGraphSchema>) {
    return {
      graph,
      captures: Object.fromEntries(graph.nodes.flatMap(node => {
        const capture = captures[node.id];
        if (!capture) return [];
        const blob = blobs[capture.file];
        if (blob?.size !== capture.bytes) throw new Error("A rig capture is missing from the download.");
        const file = files.get(capture.file) ?? new File([blob], capture.name);
        files.set(capture.file, file);
        return [[node.id, { name: capture.name, file, size: capture.size, source: normalizeSource(capture.source) }]];
      })),
    };
  }
  const rigs = metadata.rigs.map(rig => ({
    name: rig.name, baseline: rig.baseline, ...snapshot(rig),
    history: { current: rig.history.current, revisions: rig.history.revisions.map(entry => ({
      id: entry.id, parent: entry.parent, label: entry.label, created_at: entry.created_at, ...snapshot(entry),
    })) },
  }));
  if (offset !== body.size || metadata.preset >= rigs.length) throw new Error("The local workspace download is incomplete.");
  return { workspace: { preset: metadata.preset, rigs }, key: workspaceKey(metadata.revision, metadata.preset, metadata.scene) };
}

const workspaceKey = (revision: number, preset: number, scene: number) => `${revision}/${preset}/${scene}`;

type WorkspaceStorage = {
  read(): Promise<SavedBrowserWorkspace | undefined>;
  save(workspace: BrowserWorkspace, expected: string | null): Promise<string | undefined>;
};

type WorkspaceMirror = {
  attempted?: string;
  saved?: string;
  browserVersion?: string;
  error?: string;
};

export function createNativeEngine(
  { origin, token }: PairedConnection,
  disconnected: (error: unknown) => void,
  workspaceStorage?: WorkspaceStorage,
): NativeEngine {
  const store = createStore<NativeEngineState>({
    kind: "native", busy: true, config: defaultConfig, status: "Connecting to local audio…", outputs: [],
    rigs: [], graph: directGraph(), graph_captures: {}, preset: 0, scene: 0, playing: false, outputSupported: false,
    levels: null, backends: [], scan: { running: false, status: null },
    active_rig: null, active_config: null, rig_revision: undefined, workspace_revision: undefined,
  });
  const telemetry = createStore<NativeTelemetry>({ kind: "native", inputs: [], meters: null, analysis: null });
  let applied = "";
  const abort = new AbortController();
  let finished = false;
  let devices: Device[] = [];
  let inventoryBackend: string | undefined;
  let inventoryChecked = -Infinity;
  let inventoryPending = false;
  let scanning = false;
  let scanStatus: string | null = null;
  let socket: WebSocket | undefined;
  let streamGeneration = 0;
  let latest: Snapshot | undefined;
  let ready = false;
  let mirror: WorkspaceMirror = {};
  let syncing = false;
  let actions = Promise.resolve();
  type LevelsRequest = { value: LevelChanges; waiters: { resolve(): void; reject(error: unknown): void }[] };
  let nextLevels: LevelsRequest | undefined;
  let sendingLevels = false;
  const send = <T>(schema: z.ZodMiniType<T>, path: string, options?: RequestOptions) => request(schema, origin, path, { token, signal: abort.signal, ...options });

  function channelLevel(peak: number) {
    return peak > 0 ? Math.max(0, Math.min(1, 1 + 20 * Math.log10(peak) / 60)) : 0;
  }

  function apply(state: Snapshot) {
    const current = state.config;
    const reports = state.scan.reports.filter(report =>
      devices.some(device => device.id === report.device.id));
    const nativeInputs = devices.filter(device => device.direction !== "Output");
    const items: Device[] = [{ id: "default", name: "System default" }, ...nativeInputs];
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
    const { sequence: _sequence, workspace_sync: _workspaceSync, input_db, output_db, muted, analysis, meters, scan: { running, status }, ...snapshot } = state;
    telemetry.set({ inputs, analysis, meters });
    const next = {
      ...snapshot, scan: { running, status }, busy: !ready || state.busy,
      storage_error: state.storage_error ?? mirror.error ?? null,
      levels: { input_db, output_db, muted },
      outputs: devices.filter(device => device.direction !== "Input"),
      outputSupported: true,
      graph_captures: Object.fromEntries(Object.entries(state.graph_captures).map(([id, capture]) =>
        [id, { ...capture, source: normalizeSource(capture.source) }])),
      status: !ready ? "Connecting to local audio…" : state.playing ? "" : state.busy ? "Opening native audio…" : "Local audio is idle.",
    };
    const encoded = JSON.stringify(next);
    if (applied !== encoded) {
      applied = encoded;
      store.set(next);
    }
  }

  async function refreshDevices(name: string) {
    inventoryBackend = name;
    inventoryChecked = performance.now();
    inventoryPending = true;
    try {
      const result = await send(z.object({ devices: z.array(deviceSchema), backends: z.array(z.string()) }), `/devices${params({ backend: name })}`);
      if (!finished) {
        devices = result.devices;
        store.set({ backends: result.backends, deviceError: "" });
        if (latest) apply(latest);
      }
    } catch (error) {
      if (!finished) store.set({ deviceError: errorMessage(error) });
    } finally {
      inventoryPending = false;
    }
  }

  function receive(state: Snapshot) {
    if (finished || (latest && latest.sequence >= state.sequence)) return;
    latest = state;
    const name = state.backend ?? state.config.backend;
    const scanEnded = !state.scan.running && (scanning ||
      (state.scan.status !== null && state.scan.status !== scanStatus));
    scanning = state.scan.running;
    scanStatus = state.scan.status;
    if (!inventoryPending && (inventoryBackend !== name || scanEnded || performance.now() - inventoryChecked >= 4000)) {
      void refreshDevices(name);
    }
    apply(state);
    void syncWorkspace();
  }

  async function syncWorkspace() {
    if (!workspaceStorage || !ready || !latest?.workspace_sync || syncing || finished) return;
    const current = mirror;
    const key = workspaceKey(latest.workspace_revision, latest.preset, latest.scene);
    if (current.saved === key) current.attempted = key;
    if (current.attempted === key) return;
    syncing = true;
    current.attempted = key;
    try {
      const browser = current.browserVersion === undefined ? await workspaceStorage.read() : undefined;
      if (current !== mirror || finished) return;
      const response = await requestResponse(origin, "/workspace", {
        token, signal: abort.signal, timeout: 60000, ...(browser && { file: workspaceUpload(browser) }),
      });
      const merged = await decodeWorkspace(await response.blob());
      if (current !== mirror || finished) return;
      const expected = current.browserVersion ?? browser?.storageVersion ?? null;
      const saved = await workspaceStorage.save(merged.workspace, expected);
      if (current !== mirror || finished) return;
      if (saved === undefined) {
        mirror = {};
        return;
      }
      current.browserVersion = saved;
      current.saved = merged.key;
      delete current.error;
    } catch (error) {
      if (current === mirror && !finished) current.error = `Could not merge rigs. ${errorMessage(error)}`;
    } finally {
      syncing = false;
      if (!finished && latest) {
        apply(latest);
        void syncWorkspace();
      }
    }
  }

  function connectSocket(): Promise<void> {
    return new Promise((resolve, reject) => {
      abort.signal.throwIfAborted();
      const url = new URL("/api/v1/events", origin);
      url.protocol = url.protocol === "https:" ? "wss:" : "ws:";
      const connection = new WebSocket(url);
      socket = connection;
      streamGeneration++;
      mirror = {};
      let receiving = false;
      const fail = () => {
        connection.close();
        reject(new Error("Could not open the local audio state stream."));
      };
      const timeout = setTimeout(fail, 5000);
      connection.onopen = () => connection.send(token);
      connection.onmessage = (event: MessageEvent<unknown>) => {
        if (typeof event.data !== "string") return fail();
        try {
          const data: unknown = JSON.parse(event.data);
          const state = snapshotSchema.parse(data);
          if (!receiving) {
            clearTimeout(timeout);
            receiving = true;
            resolve();
          }
          receive(state);
        } catch {
          fail();
        }
      };
      connection.onerror = fail;
      connection.onclose = () => {
        clearTimeout(timeout);
        if (!receiving) reject(new Error("Could not open the local audio state stream."));
        else if (socket === connection && ready && !finished) void reconnect();
      };
    });
  }

  async function reconnect() {
    ready = false;
    if (latest) apply(latest);
    try {
      for (let attempt = 0; attempt < 3; attempt++) {
        await sleep(350 * (attempt + 1), abort.signal);
        try {
          // A restarted server can use the same pairing token and reset its sequence.
          latest = undefined;
          await connectSocket();
          ready = true;
          if (latest) apply(latest);
          void syncWorkspace();
          return;
        } catch (error) {
          if (attempt === 2) throw error;
        }
      }
    } catch (error) {
      if (!finished) disconnected(error);
    }
  }

  function change(path: string, options: RequestOptions, signal?: AbortSignal) {
    const next = actions.catch(() => {}).then(async () => {
      const combined = signal ? AbortSignal.any([abort.signal, signal]) : abort.signal;
      combined.throwIfAborted();
      const generation = streamGeneration;
      const state = await send(snapshotSchema, path, { ...options, signal: combined });
      if (generation === streamGeneration) receive(state);
    });
    actions = next;
    return next;
  }

  async function sendLevels() {
    sendingLevels = true;
    try {
      while (nextLevels) {
        const { value, waiters } = nextLevels;
        nextLevels = undefined;
        try {
          const generation = streamGeneration;
          const state = await send(snapshotSchema, "/control", { data: { action: "levels", ...value } });
          if (generation === streamGeneration) receive(state);
          for (const waiter of waiters) waiter.resolve();
        } catch (error) {
          for (const waiter of waiters) waiter.reject(error);
        }
      }
    } finally {
      sendingLevels = false;
    }
  }

  function setLevels(value: LevelChanges) {
    if (!store.get().levels) return Promise.reject(new Error("Local audio is still connecting."));
    return new Promise<void>((resolve, reject) => {
      nextLevels ??= { value, waiters: [] };
      nextLevels.value = { ...nextLevels.value, ...value };
      nextLevels.waiters.push({ resolve, reject });
      if (!sendingLevels) void sendLevels();
    });
  }

  const catalogSignal = (signal?: AbortSignal) => signal ? AbortSignal.any([abort.signal, signal]) : abort.signal;
  const legacyNamRankings = new WeakMap<AbortSignal, Promise<z.infer<typeof toneSchema>[]>>();
  async function legacyTrending(slot: 1 | 2 | 3, signal: AbortSignal) {
    const load = async () => {
      const result = await send(catalogPage(toneSchema), `/catalog/feed${params({ feed: "trending", slot })}`,
        { signal: catalogSignal(signal), timeout: 30000 });
      return result.data;
    };
    if (slot !== 1) return load();
    const pending = legacyNamRankings.get(signal) ?? load();
    legacyNamRankings.set(signal, pending);
    return pending;
  }
  const catalog: CatalogService = {
    async session(signal) {
      const request = catalogSignal(signal);
      while (true) {
        const state = await send(nativeSessionSchema, "/catalog/session", { signal: request });
        if (!state.busy) return state.user ?? null;
        await sleep(250, request);
      }
    },
    async authorize(signal) {
      const popup = window.open("", "_blank", "popup,width=960,height=760");
      if (!popup) throw new Error("Allow pop-ups for ToanWood to open TONE3000.");
      const request = catalogSignal(signal);
      let launched = false;
      try {
        const user = await catalog.session(request);
        request.throwIfAborted();
        const { url } = await send(z.object({ url: z.url() }), "/catalog/authorize", { data: user ? { architecture: "2" } : {} });
        launched = true;
        request.throwIfAborted();
        popup.location.replace(url);
        while (true) {
          await sleep(400, request);
          const state = await send(nativeSessionSchema, "/catalog/session", { signal: request });
          if (state.error) throw new Error(state.error);
          if (!state.busy) return state.tone_id ?? null;
        }
      } finally {
        popup.close();
        if (launched && request.aborted) send(z.unknown(), "/catalog/cancel", { data: {} }).catch(() => {});
      }
    },
    async trending(gear, signal) {
      const result = await send(catalogPage(toneSchema), `/catalog/trending${params({ gear })}`, { signal: catalogSignal(signal), timeout: 30000 });
      if (result.data.every(tone => matchesTrendingGear(tone, gear))) return result.data;
      // Earlier servers ignore the gear parameter but support scoped feeds by rig slot.
      const slot = gear === "cab" ? 2 : gear === "space" ? 3 : 1;
      if (gear === "outboard" || gear === "experimental") {
        throw new Error("Update ToanWood Local to see the Outboard and Experimental rankings.");
      }
      return (await legacyTrending(slot, signal)).filter(tone => matchesTrendingGear(tone, gear));
    },
    tone: (id, signal) => send(toneSchema, `/catalog/tone${params({ id })}`, { signal: catalogSignal(signal) }),
    models: (tone, architecture, page, signal) => send(catalogPage(modelSchema), `/catalog/models${params({ tone: tone.id, architecture, page })}`, { signal: catalogSignal(signal) }),
    signout: () => send(z.unknown(), "/catalog/signout", { data: {} }),
  };

  return {
    kind: "native",
    store, catalog, telemetry,
    async start() {
      await connectSocket();
      if (latest && !latest.requested && !latest.playing) {
        await change("/control", { data: { action: "play" } });
      }
      if (finished) return;
      if (socket?.readyState !== WebSocket.OPEN) {
        await reconnect();
        return;
      }
      ready = true;
      if (latest) apply(latest);
      void syncWorkspace();
    },
    close() {
      finished = true;
      abort.abort();
      socket?.close();
    },
    control(data) { return data.action === "levels" ? setLevels(data) : change("/control", { data }); },
    nativeControl(data) { return change("/control", { data }); },
    importFile(slot, file, target, signal) {
      const { preset, scene, node, graph, expected_revision, keep_size } = target;
      const prefix = graph ? new TextEncoder().encode(JSON.stringify(graph)) : null;
      const body = prefix ? new Blob([prefix, file]) : file;
      return change(`/capture${params({ preset, scene, slot, node, name: file.name, graph_bytes: prefix?.byteLength ?? 0,
        ...(keep_size ? { keep_size: "true" } : {}),
        ...(expected_revision === undefined ? {} : { expected_revision }) })}`,
        { file: body, timeout: 30000 }, signal);
    },
    applyTone(slot, tone, model, target, signal, expectedModel) {
      return change("/catalog/apply", {
        data: { ...target, slot, tone: tone.id, model: model.id, expected_model: expectedModel }, timeout: 45000,
      }, signal);
    },
  };
}
