import { BLOCK, isDsp, isWorkletOptions, type Dsp, type WorkletOptions } from "./worklet-types.ts";

type AudioBus = Float32Array[][];
type Parameters = Readonly<Record<string, Float32Array>>;
type NodeOptions = { processorOptions?: unknown };

declare class AudioWorkletProcessor {
  readonly port: MessagePort;
}
declare function registerProcessor(name: string, processor: new (options: NodeOptions) => AudioWorkletProcessor): void;

function prepare({ module, graph, captures, trim, level, mute }: WorkletOptions) {
  const exports = new WebAssembly.Instance(module).exports;
  if (!isDsp(exports)) throw new Error("Invalid ToanWood WebAssembly exports.");
  const dsp = exports;
  const engineError = () => {
    const bytes = new Uint8Array(dsp.memory.buffer, dsp.error_buffer(), dsp.error_size());
    return typeof TextDecoder === "function"
      ? new TextDecoder().decode(bytes)
      : String.fromCharCode(...bytes.subarray(0, 4096));
  };
  function transfer(bytes: ArrayBuffer) {
    const ptr = dsp.data_buffer(bytes.byteLength);
    if (!ptr) throw new Error(engineError());
    new Uint8Array(dsp.memory.buffer, ptr, bytes.byteLength).set(new Uint8Array(bytes));
  }
  dsp.initialize(trim, level, mute);
  transfer(graph);
  if (!dsp.load_graph()) throw new Error(engineError());
  for (const [index, capture] of captures.entries()) {
    if (capture === null) continue;
    transfer(capture);
    if (!dsp.load_capture(index)) throw new Error(engineError());
  }
  if (!dsp.build_graph()) throw new Error(engineError());
  return {
    dsp,
    input: new Float32Array(dsp.memory.buffer, dsp.input_buffer(), BLOCK),
    output: new Float32Array(dsp.memory.buffer, dsp.output_buffer(), BLOCK * 2),
  };
}

export class ToanWoodProcessor extends AudioWorkletProcessor {
  static get parameterDescriptors() {
    return [
      { name: "trim", defaultValue: 0, minValue: -36, maxValue: 24, automationRate: "k-rate" },
      { name: "level", defaultValue: -12, minValue: -60, maxValue: 6, automationRate: "k-rate" },
      { name: "mute", defaultValue: 0, minValue: 0, maxValue: 1, automationRate: "k-rate" },
    ];
  }

  private engine: { dsp: Dsp; input: Float32Array; output: Float32Array } | undefined;

  constructor({ processorOptions }: NodeOptions) {
    super();
    this.port.onmessage = ({ data }: MessageEvent<unknown>) => {
      if (data === "dispose") {
        this.engine = undefined;
        this.port.close();
      }
    };
    try {
      if (!isWorkletOptions(processorOptions)) throw new Error("Invalid ToanWood audio setup.");
      this.engine = prepare(processorOptions);
      this.port.postMessage({ ready: true, latencyFrames: this.engine.dsp.latency_frames() });
    } catch (error) {
      this.port.postMessage({ error: error instanceof Error ? error.message : String(error) });
    }
  }

  process(inputs: AudioBus, outputs: AudioBus, parameters: Parameters) {
    if (!this.engine) return false;
    const { dsp, input, output } = this.engine;
    const left = outputs[0]?.[0];
    const right = outputs[0]?.[1];
    if (!left || !right) return true;
    if (left.length === 0 || left.length % BLOCK !== 0) {
      this.port.postMessage({ error: `This browser supplied ${left.length}-frame audio blocks. ToanWood needs a multiple of ${BLOCK}.` });
      return false;
    }
    const source = inputs[0]?.[0];
    const trim = parameters.trim?.[0] ?? 0;
    const level = parameters.level?.[0] ?? -12;
    const mute = Number((parameters.mute?.[0] ?? 0) > 0);
    for (let offset = 0; offset < left.length; offset += BLOCK) {
      for (let i = 0; i < BLOCK; i++) input[i] = source?.[offset + i] ?? 0;
      dsp.process_block(trim, level, mute);
      for (let i = 0; i < BLOCK; i++) {
        left[offset + i] = output[2 * i] ?? 0;
        right[offset + i] = output[2 * i + 1] ?? 0;
      }
    }
    return true;
  }
}

registerProcessor("toanwood", ToanWoodProcessor);
