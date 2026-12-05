import { z } from "zod/mini";
import type { Store } from "./store.ts";

export const slotSchema = z.union([z.literal(0), z.literal(1), z.literal(2), z.literal(3)]);
export type Slot = z.infer<typeof slotSchema>;
export const architectureSchema = z.enum(["1", "2"]);
export type Architecture = z.infer<typeof architectureSchema>;
export const feedSchema = z.enum(["trending", "latest", "favorited", "created", "downloaded"]);
export type Feed = z.infer<typeof feedSchema>;
export const ampKindSchema = z.enum(["unknown", "head", "amp_and_cab"]);
export type AmpKind = z.infer<typeof ampKindSchema>;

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
export const captureSchema = z.object({ name: z.string(), source: z.nullish(captureSourceSchema) });
export type Capture = z.infer<typeof captureSchema>;
export const browserCaptureSchema = z.extend(captureSchema, { file: z.instanceof(File) });
export type BrowserCapture = z.infer<typeof browserCaptureSchema>;
export const browserRigSchema = z.object({
  preset: z.int().check(z.minimum(0), z.maximum(3)),
  captures: z.tuple([
    z.nullable(browserCaptureSchema), z.nullable(browserCaptureSchema),
    z.nullable(browserCaptureSchema), z.nullable(browserCaptureSchema),
  ]),
  ampMode: z.union([z.literal(0), z.literal(1), z.literal(2)]), mix: z.number(),
});
export type BrowserRig = z.infer<typeof browserRigSchema>;

export type Target = { preset: number; scene: number };
export type CatalogSelection = { slot: Slot; architecture: Architecture };
export type CatalogPage<T> = { data: T[]; total_pages?: number | undefined };
export interface CatalogService {
  session(): Promise<{ user?: CatalogUser | null | undefined; busy?: boolean | undefined; error?: string | null | undefined }>;
  authorize(signal: AbortSignal, selection?: CatalogSelection): Promise<number | string | null | undefined>;
  feed(slot: Slot, feed: Feed, page: number): Promise<{ data: Tone[]; more: boolean }>;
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
export const rigNameSchema = z.object({ name: z.string(), scenes: z.array(z.string()) });
export const metersSchema = z.object({
  input_buffer: z.number(), output_buffer: z.number(), input_peaks: z.array(z.number()),
  cpu_percent: z.number(), xruns: z.number(),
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
  dspFrames: number;
  underruns: number;
}
export interface InputDevice {
  id: string;
  label: string;
  count: number;
  levels: number[];
  unavailable: boolean;
  counts?: number[] | undefined;
}

export interface EngineState extends Target, Levels {
  kind: "native" | "browser";
  config: AudioConfig;
  inputs: InputDevice[];
  outputs: { id: string; name: string }[];
  rigs: z.infer<typeof rigNameSchema>[];
  captures: (Capture | null)[];
  status: string;
  busy: boolean;
  playing: boolean;
  standard_chain: boolean;
  outputSupported: boolean;
  amp_kind?: AmpKind | null | undefined;
  stock_amp?: string | null | undefined;
  stock_room?: boolean;
  reverb_mix?: number | null;
  backends?: string[];
  scan?: { running: boolean; status: string | null };
  meters?: z.infer<typeof metersSchema> | null;
  analysis?: AnalysisState;
  diagnostics?: BrowserDiagnostics | null;
  error?: string | null | undefined;
  storage_error?: string | null;
  deviceError?: string;
}

export type Control =
  | ({ action: "levels" } & Levels)
  | { action: "route"; config: AudioConfig }
  | ({ action: "rig" } & Target)
  | { action: "copy"; preset: number }
  | { action: "rename"; preset: number; name: string }
  | { action: "analysis"; enabled: boolean; reference: number }
  | { action: "scan" | "cancel_scan" | "play" | "retry_storage" }
  | ({ slot: Slot } & Target & (
    | { action: "amp_kind"; kind: AmpKind }
    | { action: "reverb_mix"; mix: number }
    | { action: "clear" }
  ));

export interface Engine {
  store: Store<EngineState>;
  catalog: CatalogService;
  start(): Promise<void>;
  close(): void | Promise<void>;
  control(action: Control): Promise<void>;
  importFile(slot: Slot, file: File): Promise<void>;
  applyTone(slot: Slot, tone: Tone, model: Model, target: Target, signal: AbortSignal): Promise<void>;
}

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
  z.object({ ready: z.literal(true) }),
  z.object({ error: z.string() }),
  z.object({ underruns: z.number() }),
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
