export interface WorkletOptions {
  module: WebAssembly.Module;
  captures: (ArrayBuffer | null)[];
  preset: number;
  ampMode: number;
  mix: number;
  trim: number;
  level: number;
  mute: number;
}

interface Dsp {
  memory: WebAssembly.Memory;
  initialize(preset: number, trim: number, level: number, mute: number): void;
  capture_buffer(size: number): number;
  load_capture(slot: number, ampMode: number, mix: number): number;
  build_graph(): number;
  input_buffer(): number;
  output_buffer(): number;
  error_buffer(): number;
  error_size(): number;
  process_block(trim: number, level: number, mute: number, mix: number): void;
}

export const BLOCK = 128;
export const BUFFERED_BLOCKS = 3;
export const BLOCK_POOL_SIZE = BUFFERED_BLOCKS + 3;
export const BLOCK_SEQUENCE_LIMIT = 1 << 20;

export function isAudioBlock(value: unknown): value is Float32Array<ArrayBuffer> {
  return value instanceof Float32Array &&
    value.buffer instanceof ArrayBuffer && value.length === 3 * BLOCK + 5;
}

// Rust defines the numeric ABI. Check the exports before calling into the module.
export function isDsp(exports: WebAssembly.Exports): exports is WebAssembly.Exports & Dsp {
  return exports.memory instanceof WebAssembly.Memory &&
    typeof exports.initialize === "function" && typeof exports.capture_buffer === "function" &&
    typeof exports.load_capture === "function" && typeof exports.build_graph === "function" &&
    typeof exports.input_buffer === "function" && typeof exports.output_buffer === "function" &&
    typeof exports.error_buffer === "function" && typeof exports.error_size === "function" &&
    typeof exports.process_block === "function";
}

export function isWorkletOptions(options: unknown): options is WorkletOptions {
  return typeof options === "object" && options !== null &&
    "module" in options && options.module instanceof WebAssembly.Module &&
    "captures" in options && Array.isArray(options.captures) &&
    options.captures.every((capture: unknown) => capture === null || capture instanceof ArrayBuffer) &&
    "preset" in options && typeof options.preset === "number" &&
    "ampMode" in options && typeof options.ampMode === "number" &&
    "mix" in options && typeof options.mix === "number" &&
    "trim" in options && typeof options.trim === "number" &&
    "level" in options && typeof options.level === "number" &&
    "mute" in options && typeof options.mute === "number";
}
