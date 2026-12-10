import { z } from "zod/mini";
import type { Store } from "./store.ts";

export const slotSchema = z.union([z.literal(0), z.literal(1), z.literal(2), z.literal(3)]);
export type Slot = z.infer<typeof slotSchema>;
export const architectureSchema = z.enum(["1", "2"]);
export type Architecture = z.infer<typeof architectureSchema>;
export const feedSchema = z.enum(["trending", "latest", "favorited", "created", "downloaded"]);
export type Feed = z.infer<typeof feedSchema>;
export const namSizeSchema = z.enum(["full", "lite"]);
export type NamSize = z.infer<typeof namSizeSchema>;

export const userSchema = z.object({ username: z.string(), avatar_url: z.nullish(z.string()) });
export const toneSchema = z.object({
  id: z.number(), title: z.string(), user: userSchema, format: z.string(), gear: z.string(),
  images: z.nullish(z.array(z.string())), url: z.nullish(z.string()),
  description: z.nullish(z.string()), license: z.nullish(z.string()),
});
export const modelSchema = z.object({ id: z.number(), name: z.string(), model_url: z.nullish(z.string()) });
export type CatalogUser = z.infer<typeof userSchema>;
export type Tone = z.infer<typeof toneSchema>;
export type Model = z.infer<typeof modelSchema>;

export function catalogPage<T>(item: z.ZodMiniType<T>) {
  return z.object({ data: z.array(item), total_pages: z.optional(z.number()) });
}

export const captureSourceSchema = z.object({
  toneId: z.number(), title: z.string(), creator: z.string(), gear: z.optional(z.string()),
  image: z.nullish(z.string()), url: z.nullish(z.string()),
  provider: z.optional(z.string()), modelId: z.optional(z.number()), model: z.optional(z.string()),
  format: z.optional(z.string()), license: z.nullish(z.string()), downloadUrl: z.nullish(z.string()),
});
export type CaptureSource = z.infer<typeof captureSourceSchema>;
export const captureSchema = z.object({
  name: z.string(), source: z.nullish(captureSourceSchema), size: z.nullish(namSizeSchema),
});
export type Capture = z.infer<typeof captureSchema>;
export const browserCaptureSchema = z.extend(captureSchema, { file: z.instanceof(File) });
export type BrowserCapture = z.infer<typeof browserCaptureSchema>;
export const pointSchema = z.object({ x: z.number(), y: z.number() });
export const graphNodeSchema = z.object({
  id: z.string(), type: z.string(), label: z.string(), enabled: z.boolean(),
  params: z.record(z.string(), z.number()), position: z.optional(pointSchema),
  starterVariant: z.optional(z.string()),
});
export const graphEdgeSchema = z.object({
  from: z.string(), to: z.string(), fromPort: z.number(), toPort: z.number(), gain: z.number(),
});
export const graphSchema = z.object({ nodes: z.array(graphNodeSchema), edges: z.array(graphEdgeSchema) });
export type EffectNode = z.infer<typeof graphNodeSchema>;
export type EffectEdge = z.infer<typeof graphEdgeSchema>;
export type EffectGraph = z.infer<typeof graphSchema>;
export const rigBaselineSchema = z.object({
  server: z.string(), id: z.string(), name: z.string(), scene: z.number(), digest: z.string(),
  revision: z.string(),
});
export const rigRevisionSchema = z.object({
  id: z.string(), parent: z.nullable(z.string()), label: z.string(),
  created_at: z.int().check(z.minimum(0), z.maximum(8_640_000_000_000_000)),
});
export const rigHistorySchema = z.object({ current: z.string(), revisions: z.array(rigRevisionSchema) });
export type RigHistory = z.infer<typeof rigHistorySchema>;
const browserRevisionSchema = z.extend(rigRevisionSchema, {
  graph: graphSchema, captures: z.record(z.string(), browserCaptureSchema),
});
export const browserHistorySchema = z.extend(rigHistorySchema, { revisions: z.array(browserRevisionSchema) });
export const browserRigSchema = z.object({
  name: z.string(), graph: graphSchema, captures: z.record(z.string(), browserCaptureSchema),
  baseline: z.optional(rigBaselineSchema),
  history: browserHistorySchema,
});
export const browserWorkspaceSchema = z.object({
  preset: z.int().check(z.minimum(0)), rigs: z.array(browserRigSchema).check(z.minLength(1)),
});
export const savedWorkspaceSchema = z.extend(browserWorkspaceSchema, { storageVersion: z.string() });
export type BrowserRig = z.infer<typeof browserRigSchema>;
export type BrowserWorkspace = z.infer<typeof browserWorkspaceSchema>;
export type SavedBrowserWorkspace = z.infer<typeof savedWorkspaceSchema>;

export type Target = { preset: number; scene: number; node?: string | undefined };
export type CaptureDestination = Target & {
  node: string;
  graph?: EffectGraph | undefined;
  expected_revision?: number | undefined;
  keep_size?: boolean | undefined;
};
export type CatalogSelection = { slot?: Slot | undefined; architecture: Architecture };
export type CatalogPage<T> = { data: T[]; total_pages?: number | undefined };
export interface CatalogService {
  session(): Promise<{ user?: CatalogUser | null | undefined; busy?: boolean | undefined; error?: string | null | undefined }>;
  authorize(signal: AbortSignal, selection?: CatalogSelection): Promise<number | null>;
  feed(slot: Slot | undefined, feed: Feed, page: number): Promise<{ data: Tone[]; more: boolean }>;
  trending(signal: AbortSignal): Promise<Tone[]>;
  tone(id: number | string): Promise<Tone>;
  models(tone: Tone, architecture: Architecture, page: number): Promise<CatalogPage<Model>>;
  signout(): Promise<unknown>;
}

export const configSchema = z.object({
  backend: z.string(), input: z.string(), output: z.string(), channel: z.number(),
  input_channels: z.number(), output_channels: z.number(), buffer_frames: z.number(), latency_us: z.number(),
});
export type AudioConfig = z.infer<typeof configSchema>;
export const defaultConfig: AudioConfig = {
  backend: "default", input: "default", output: "default", channel: 0,
  input_channels: 2, output_channels: 2, buffer_frames: 128, latency_us: 0,
};
export const levelsSchema = z.object({ input_db: z.number(), output_db: z.number(), muted: z.boolean() });
export type Levels = z.infer<typeof levelsSchema>;
export type LevelChanges = Partial<Levels>;
export const rigNameSchema = z.object({ name: z.string(), scenes: z.array(z.string()) });
export const activeRigSchema = z.object({ preset: z.number(), scene: z.number(), revision: z.number() });
export const metersSchema = z.object({
  input_buffer: z.number(), output_buffer: z.number(), input_peaks: z.array(z.number()),
  cpu_percent: z.number(), xruns: z.number(),
  capture_drops: z.optional(z.number()), playback_drops: z.optional(z.number()),
  underruns: z.optional(z.number()), backend_xruns: z.optional(z.number()),
  callback_peak_us: z.optional(z.number()), processing_peak_us: z.optional(z.number()),
  input_wait_peak_us: z.optional(z.number()), realtime_denied: z.optional(z.number()),
  capture_queued: z.optional(z.number()), playback_queued: z.optional(z.number()),
  worker_policy: z.optional(z.enum(["default", "round_robin", "realtime_denied"])),
});
export const analysisSchema = z.object({
  enabled: z.boolean(), reference: z.number(), chord: z.nullable(z.string()),
  pitch: z.nullable(z.object({ midi: z.number(), hz: z.number(), cents: z.number() })),
});
export type AnalysisState = z.infer<typeof analysisSchema>;
export interface BrowserDiagnostics {
  capture: number | undefined;
  playback: number;
  device: number | undefined;
  quantum: number;
  warning: string;
}
export interface InputDevice {
  id: string;
  label: string;
  count: number;
  levels: number[];
  unavailable: boolean;
  counts?: number[] | undefined;
}

interface CommonState extends Target {
  config: AudioConfig;
  outputs: { id: string; name: string }[];
  rigs: z.infer<typeof rigNameSchema>[];
  graph: EffectGraph;
  graph_captures: Record<string, Capture>;
  history?: RigHistory | null | undefined;
  status: string;
  busy: boolean;
  playing: boolean;
  outputSupported: boolean;
  error?: string | null | undefined;
  storage_error?: string | null;
  deviceError?: string;
}

export interface NativeEngineState extends CommonState {
  kind: "native";
  levels: Levels | null;
  backends: string[];
  scan: { running: boolean; status: string | null };
  active_rig: z.infer<typeof activeRigSchema> | null;
  active_config: AudioConfig | null;
  rig_revision: number | undefined;
  workspace_revision: number | undefined;
}

export interface BrowserEngineState extends CommonState {
  kind: "browser";
  levels: Levels;
}

export type EngineState = NativeEngineState | BrowserEngineState;

export interface NativeTelemetry {
  kind: "native";
  inputs: InputDevice[];
  meters: z.infer<typeof metersSchema> | null;
  analysis: AnalysisState | null;
}

export interface BrowserTelemetry {
  kind: "browser";
  inputs: InputDevice[];
  diagnostics: BrowserDiagnostics | null;
}

export type EngineTelemetry = NativeTelemetry | BrowserTelemetry;

export type SharedControl =
  | ({ action: "levels" } & LevelChanges)
  | { action: "route"; config: AudioConfig }
  | ({ action: "rig" } & Target)
  | (Target & { action: "graph"; graph: EffectGraph; expected_revision?: number | undefined })
  | (Target & { action: "checkout"; revision: string; expected_revision?: number | undefined })
  | { action: "copy"; preset: number }
  | { action: "rename"; preset: number; name: string };

export type NativeControl =
  | { action: "analysis"; enabled: boolean; reference: number }
  | { action: "scan" | "cancel_scan" };

export type Control = SharedControl | NativeControl | { action: "retry_storage" };

interface EngineBase<State, Telemetry> {
  store: Pick<Store<State>, "get" | "subscribe">;
  telemetry: Pick<Store<Telemetry>, "get" | "subscribe">;
  catalog: CatalogService;
  start(): Promise<void>;
  close(): void | Promise<void>;
  control(action: SharedControl): Promise<void>;
  importFile(slot: Slot, file: File, target: CaptureDestination, signal?: AbortSignal): Promise<void>;
  applyTone(slot: Slot, tone: Tone, model: Model, target: CaptureDestination, signal: AbortSignal, expectedModel?: number): Promise<void>;
}

export interface NativeEngine extends EngineBase<NativeEngineState, NativeTelemetry> {
  kind: "native";
  nativeControl(action: NativeControl): Promise<void>;
}

export interface BrowserEngine extends EngineBase<BrowserEngineState, BrowserTelemetry> {
  kind: "browser";
  retryStorage(): Promise<void>;
}

export type Engine = NativeEngine | BrowserEngine;

export type Task = () => Promise<void>;
export type Perform = (task: Task) => Promise<void>;
export type ControlHandler = (action: Control) => Promise<void>;

export const tokenSchema = z.string().check(z.regex(/^[a-f0-9]{64}$/));
export const apiErrorSchema = z.object({ error: z.string() });
export const pairingMessageSchema = z.object({
  type: z.literal("toanwood-pair"), state: z.string(), token: tokenSchema,
});
export type PairingMessage = z.infer<typeof pairingMessageSchema>;
export const oauthCallbackSchema = z.object({
  state: z.string(), code: z.nullable(z.string()), toneId: z.nullable(z.string()),
  error: z.nullable(z.string()), canceled: z.boolean(),
});
export const workletStatusSchema = z.union([
  z.object({ ready: z.literal(true), latencyFrames: z.int().check(z.minimum(0)) }),
  z.object({ error: z.string() }),
]);

export function errorMessage(error: unknown) {
  return error instanceof Error ? error.message : String(error);
}

export function parseStored<T>(storageKey: string, schema: z.ZodMiniType<T>): T | undefined {
  const stored = localStorage.getItem(storageKey);
  if (stored === null) return undefined;
  const value: unknown = JSON.parse(stored);
  const result = schema.safeParse(value);
  return result.success ? result.data : undefined;
}

export type Query = Record<string, string | number>;

export function queryParams(fields: Query) {
  return new URLSearchParams(Object.entries(fields).map(([key, value]) => [key, String(value)]));
}
