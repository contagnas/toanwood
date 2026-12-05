import { BLOCK, BLOCK_POOL_SIZE, BLOCK_SEQUENCE_LIMIT, BUFFERED_BLOCKS, isAudioBlock } from "./worklet-types.ts";

type AudioBus = Float32Array[][];
type Parameters = Readonly<Record<string, Float32Array>>;
type AudioBlock = Float32Array<ArrayBuffer>;

declare class AudioWorkletProcessor {
  readonly port: MessagePort;
}
declare function registerProcessor(name: string, processor: new () => AudioWorkletProcessor): void;

class ToanWoodProcessor extends AudioWorkletProcessor {
  static get parameterDescriptors() {
    return [
      { name: "trim", defaultValue: 0, minValue: -36, maxValue: 24, automationRate: "k-rate" },
      { name: "level", defaultValue: -12, minValue: -60, maxValue: 6, automationRate: "k-rate" },
      { name: "mute", defaultValue: 0, minValue: 0, maxValue: 1, automationRate: "k-rate" },
      { name: "reverbMix", defaultValue: 0.22, minValue: 0, maxValue: 1, automationRate: "k-rate" },
    ];
  }

  private worker?: MessagePort | undefined;
  private block = 0;
  private disposed = false;
  private underruns = 0;
  private readonly free = Array.from({ length: BLOCK_POOL_SIZE }, () => new Float32Array(3 * BLOCK + 5));
  private readonly ready = new Array<AudioBlock | undefined>(BLOCK_POOL_SIZE).fill(undefined);

  constructor() {
    super();
    this.port.onmessage = ({ data }: MessageEvent<unknown>) => {
      if (data === "dispose") {
        this.disposed = true;
        this.worker?.close();
        this.port.close();
      } else if (data instanceof MessagePort && !this.worker) {
        this.worker = data;
        data.onmessage = (message: MessageEvent<unknown>) => {
          const samples = message.data;
          if (!isAudioBlock(samples)) return;
          const seq = samples[3 * BLOCK] ?? -1;
          const age = (this.block + BLOCK_SEQUENCE_LIMIT - seq) % BLOCK_SEQUENCE_LIMIT;
          if (age > BUFFERED_BLOCKS) {
            this.free.push(samples);
          } else {
            this.ready[seq % BLOCK_POOL_SIZE] = samples;
          }
        };
        this.port.postMessage({ ready: true });
      }
    };
  }

  process(inputs: AudioBus, outputs: AudioBus, parameters: Parameters) {
    if (this.disposed) return false;
    const worker = this.worker;
    const left = outputs[0]?.[0];
    const right = outputs[0]?.[1];
    if (!worker || !left || !right) return true;
    if (left.length % BLOCK !== 0) {
      this.port.postMessage({ error: `This browser supplied ${left.length}-frame audio blocks. ToanWood needs a multiple of ${BLOCK}.` });
      return false;
    }
    const source = inputs[0]?.[0];
    const muted = (parameters.mute?.[0] ?? 0) > 0;
    for (let offset = 0; offset < left.length; offset += BLOCK) {
      const due = this.block - BUFFERED_BLOCKS;
      if (due >= 0) {
        const sequence = due % BLOCK_SEQUENCE_LIMIT;
        const index = sequence % BLOCK_POOL_SIZE;
        const result = this.ready[index];
        if (result?.[3 * BLOCK] === sequence) {
          if (!muted) {
            for (let i = 0; i < BLOCK; i++) {
              left[offset + i] = result[BLOCK + 2 * i] ?? 0;
              right[offset + i] = result[BLOCK + 2 * i + 1] ?? 0;
            }
          }
          this.ready[index] = undefined;
          this.free.push(result);
        } else {
          this.underruns++;
        }
      }
      const samples = this.free.pop();
      if (samples) {
        for (let i = 0; i < BLOCK; i++) samples[i] = source?.[offset + i] ?? 0;
        samples[3 * BLOCK] = this.block % BLOCK_SEQUENCE_LIMIT;
        samples[3 * BLOCK + 1] = parameters.trim?.[0] ?? 0;
        samples[3 * BLOCK + 2] = parameters.level?.[0] ?? -12;
        samples[3 * BLOCK + 3] = Number(muted);
        samples[3 * BLOCK + 4] = parameters.reverbMix?.[0] ?? 0.22;
        worker.postMessage(samples, [samples.buffer]);
      }
      if (++this.block % 256 === 0) this.port.postMessage({ underruns: this.underruns });
    }
    return true;
  }
}

registerProcessor("toanwood", ToanWoodProcessor);
