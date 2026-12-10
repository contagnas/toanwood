export interface WorkletOptions {
  module: WebAssembly.Module;
  graph: ArrayBuffer;
  captures: (ArrayBuffer | null)[];
  trim: number;
  level: number;
  mute: number;
}

export interface Dsp {
  memory: WebAssembly.Memory;
  initialize(trim: number, level: number, mute: number): void;
  data_buffer(size: number): number;
  load_graph(): number;
  load_capture(index: number): number;
  build_graph(): number;
  latency_frames(): number;
  input_buffer(): number;
  output_buffer(): number;
  error_buffer(): number;
  error_size(): number;
  process_block(trim: number, level: number, mute: number): void;
}

export const BLOCK = 128;

// Rust defines the numeric ABI. Check the exports before calling into the module.
export function isDsp(exports: WebAssembly.Exports): exports is WebAssembly.Exports & Dsp {
  return exports.memory instanceof WebAssembly.Memory &&
    typeof exports.initialize === "function" && typeof exports.data_buffer === "function" &&
    typeof exports.load_graph === "function" && typeof exports.load_capture === "function" &&
    typeof exports.build_graph === "function" && typeof exports.latency_frames === "function" &&
    typeof exports.input_buffer === "function" &&
    typeof exports.output_buffer === "function" && typeof exports.error_buffer === "function" &&
    typeof exports.error_size === "function" && typeof exports.process_block === "function";
}

export function isWorkletOptions(options: unknown): options is WorkletOptions {
  return typeof options === "object" && options !== null &&
    "module" in options && options.module instanceof WebAssembly.Module &&
    "graph" in options && options.graph instanceof ArrayBuffer &&
    "captures" in options && Array.isArray(options.captures) &&
    options.captures.every((capture: unknown) => capture === null || capture instanceof ArrayBuffer) &&
    "trim" in options && typeof options.trim === "number" &&
    "level" in options && typeof options.level === "number" &&
    "mute" in options && typeof options.mute === "number";
}
