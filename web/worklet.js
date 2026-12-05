const BLOCK = 128;

class ToanWoodProcessor extends AudioWorkletProcessor {
  static get parameterDescriptors() {
    return [
      { name: "trim", defaultValue: 0, minValue: -36, maxValue: 24, automationRate: "k-rate" },
      { name: "level", defaultValue: -12, minValue: -60, maxValue: 6, automationRate: "k-rate" },
      { name: "mute", defaultValue: 0, minValue: 0, maxValue: 1, automationRate: "k-rate" },
    ];
  }

  constructor({ processorOptions }) {
    super();
    this.port.onmessage = ({ data }) => {
      if (data === "dispose") {
        this.ready = false;
        this.port.close();
      }
    };
    try {
      const { module, preset, captures, ampMode, mix, trim, level, mute } = processorOptions;
      this.engine = new WebAssembly.Instance(module).exports;
      const dsp = this.engine;
      dsp.initialize(preset, trim, level, Number(mute));
      for (let slot = 0; slot < captures.length; slot++) {
        if (!captures[slot]) continue;
        const bytes = new Uint8Array(captures[slot]);
        const ptr = dsp.capture_buffer(bytes.length);
        if (!ptr) throw new Error(this.engineError());
        new Uint8Array(dsp.memory.buffer, ptr, bytes.length).set(bytes);
        if (!dsp.load_capture(slot, ampMode, mix)) {
          const stage = ["Pedal", "Amp", "Cabinet", "Reverb"][slot];
          throw new Error(`${stage} failed to load. ${this.engineError()}`);
        }
      }
      if (!dsp.build_graph()) throw new Error(this.engineError());
      this.input = new Float32Array(dsp.memory.buffer, dsp.input_buffer(), BLOCK);
      this.output = new Float32Array(dsp.memory.buffer, dsp.output_buffer(), BLOCK * 2);
      this.ready = true;
      this.port.postMessage({ ready: true });
    } catch (error) {
      this.port.postMessage({ error: error.message });
    }
  }

  engineError() {
    const dsp = this.engine;
    // TextDecoder is unavailable in AudioWorkletGlobalScope in some browsers.
    const bytes = new Uint8Array(dsp.memory.buffer, dsp.error_buffer(), dsp.error_size());
    if (typeof TextDecoder !== "undefined") return new TextDecoder().decode(bytes);
    return String.fromCharCode(...bytes);
  }

  process(inputs, outputs, parameters) {
    if (!this.ready) return false;
    const [left, right] = outputs[0];
    if (left.length % BLOCK !== 0) {
      this.port.postMessage({ error: `This browser supplied ${left.length}-frame audio blocks. ToanWood needs a multiple of ${BLOCK}.` });
      return false;
    }
    const source = inputs[0][0];
    for (let offset = 0; offset < left.length; offset += BLOCK) {
      for (let i = 0; i < BLOCK; i++) this.input[i] = source ? source[offset + i] : 0;
      this.engine.process_block(parameters.trim[0], parameters.level[0], Number(parameters.mute[0] > 0));
      for (let i = 0; i < BLOCK; i++) {
        left[offset + i] = this.output[2 * i];
        right[offset + i] = this.output[2 * i + 1];
      }
    }
    return true;
  }
}

registerProcessor("toanwood", ToanWoodProcessor);
