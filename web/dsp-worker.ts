import { BLOCK, isAudioBlock, isDsp, isWorkletOptions } from "./worklet-types.ts";

function setup(message: unknown) {
  if (typeof message !== "object" || message === null || !("options" in message) ||
      !isWorkletOptions(message.options) || !("port" in message) || !(message.port instanceof MessagePort)) {
    throw new Error("Invalid ToanWood audio worker setup.");
  }
  const { module, preset, captures, ampMode, mix, trim, level, mute } = message.options;
  const dsp = new WebAssembly.Instance(module).exports;
  if (!isDsp(dsp)) throw new Error("Invalid ToanWood WebAssembly exports.");
  const engineError = () => new TextDecoder().decode(
    new Uint8Array(dsp.memory.buffer, dsp.error_buffer(), dsp.error_size()),
  );
  dsp.initialize(preset, trim, level, mute);
  for (const [slot, capture] of captures.entries()) {
    if (capture === null) continue;
    const bytes = new Uint8Array(capture);
    const ptr = dsp.capture_buffer(bytes.length);
    if (!ptr) throw new Error(engineError());
    new Uint8Array(dsp.memory.buffer, ptr, bytes.length).set(bytes);
    if (!dsp.load_capture(slot, ampMode, mix)) throw new Error(engineError());
  }
  if (!dsp.build_graph()) throw new Error(engineError());
  const input = new Float32Array(dsp.memory.buffer, dsp.input_buffer(), BLOCK);
  const output = new Float32Array(dsp.memory.buffer, dsp.output_buffer(), BLOCK * 2);
  const port = message.port;
  port.onmessage = ({ data }: MessageEvent<unknown>) => {
    if (!isAudioBlock(data)) return;
    // The tail of the reusable buffer contains its sequence and control values.
    input.set(data.subarray(0, BLOCK));
    dsp.process_block(data[3 * BLOCK + 1] ?? 0, data[3 * BLOCK + 2] ?? -12,
      data[3 * BLOCK + 3] ?? 0, data[3 * BLOCK + 4] ?? 0.22);
    data.set(output, BLOCK);
    port.postMessage(data, [data.buffer]);
  };
}

// Type only the shared subset of the worker global used by this entry point.
declare function postMessage(status: { ready: true } | { error: string }): void;
addEventListener("message", ({ data }: MessageEvent<unknown>) => {
  try {
    setup(data);
    postMessage({ ready: true });
  } catch (error) {
    postMessage({ error: error instanceof Error ? error.message : String(error) });
  }
}, { once: true });
