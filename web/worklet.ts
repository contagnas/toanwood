import { BLOCK, isDsp, isWorkletOptions, type Dsp, type WorkletOptions } from "./worklet-types.ts";

type AudioBus = Float32Array[][];
type Parameters = Readonly<Record<string, Float32Array>>;
type NodeOptions = { processorOptions?: unknown };

declare class AudioWorkletProcessor {
  readonly port: MessagePort;
}
declare function registerProcessor(name: string, processor: new (options: NodeOptions) => AudioWorkletProcessor): void;

function prepare({ module, preset, captures, lite, ampMode, mix, trim, level, mute }: WorkletOptions) {
  const dsp = new WebAssembly.Instance(module).exports;
  if (!isDsp(dsp)) throw new Error("Invalid ToanWood WebAssembly exports.");
  const engineError = () => {
    const bytes = new Uint8Array(dsp.memory.buffer, dsp.error_buffer(), dsp.error_size());
    return typeof TextDecoder === "function"
      ? new TextDecoder().decode(bytes)
      : String.fromCharCode(...bytes.subarray(0, 4096));
  };
  dsp.initialize(preset, trim, level, mute);
  for (const [slot, capture] of captures.entries()) {
    if (capture === null) continue;
    const ptr = dsp.capture_buffer(capture.byteLength);
    if (!ptr) throw new Error(engineError());
    new Uint8Array(dsp.memory.buffer, ptr, capture.byteLength).set(new Uint8Array(capture));
    if (!dsp.load_capture(slot, ampMode, mix, Number(lite[slot] === true))) {
      throw new Error(`${["Pedal", "Amp", "Cabinet", "Reverb"][slot] ?? "Capture"} failed to load. ${engineError()}`);
    }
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
      { name: "reverbMix", defaultValue: 0.22, minValue: 0, maxValue: 1, automationRate: "k-rate" },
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
      this.port.postMessage({ ready: true });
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
    const mix = parameters.reverbMix?.[0] ?? 0.22;
    for (let offset = 0; offset < left.length; offset += BLOCK) {
      for (let i = 0; i < BLOCK; i++) input[i] = source?.[offset + i] ?? 0;
      dsp.process_block(trim, level, mute, mix);
      for (let i = 0; i < BLOCK; i++) {
        left[offset + i] = output[2 * i] ?? 0;
        right[offset + i] = output[2 * i + 1] ?? 0;
      }
    }
    return true;
  }
}

registerProcessor("toanwood", ToanWoodProcessor);
