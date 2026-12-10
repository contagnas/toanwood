use std::cell::RefCell;
use toanwood::{
    BLOCK, Result,
    effects::{Buffer, db},
    graph::Graph,
    preset::{CaptureImport, IrImport, Library, NamImport},
};

const MAX_CAPTURE_BYTES: usize = 32 * 1024 * 1024;

struct Engine {
    library: Library,
    graph: Option<Graph>,
    bytes: Vec<u8>,
    error: String,
    input: [f32; BLOCK],
    output: Buffer,
    input_gain: f32,
    output_gain: f32,
}

impl Engine {
    fn load_capture(&mut self, index: usize) -> Result<()> {
        let data = std::mem::take(&mut self.bytes);
        let node = self
            .library
            .graph(0, 0)?
            .nodes
            .get(index)
            .ok_or("Unknown capture effect")?;
        let slot = node.capture_slot().ok_or("Unsupported capture effect")?;
        let capture = if let Some(kind) = slot.ir() {
            CaptureImport::Ir(IrImport::read(&node.label, kind, data.as_slice())?)
        } else {
            CaptureImport::Nam(NamImport::read(&node.label, data.as_slice())?)
        };
        let target = node.id.clone();
        self.library
            .set_node_capture(0, 0, &target, capture, None, true)
    }

    fn process(&mut self, input_db: f32, output_db: f32, muted: bool) {
        let Some(graph) = &mut self.graph else { return };
        let input_target = db(input_db);
        let output_target = if muted { 0.0 } else { db(output_db) };
        for sample in &mut self.input {
            self.input_gain += (input_target - self.input_gain) * 0.002;
            *sample = if sample.is_finite() {
                *sample * self.input_gain
            } else {
                0.0
            };
        }
        graph.process_mono(&self.input, &mut self.output);
        for frame in &mut self.output {
            self.output_gain += (output_target - self.output_gain) * 0.002;
            for sample in frame {
                let value = *sample * self.output_gain;
                *sample = if value.is_finite() {
                    value.clamp(-0.98, 0.98)
                } else {
                    0.0
                };
            }
        }
    }
}

thread_local! {
    static ENGINE: RefCell<Option<Engine>> = const { RefCell::new(None) };
}

fn with_engine<T>(action: impl FnOnce(&mut Engine) -> T) -> T {
    ENGINE.with_borrow_mut(|engine| action(engine.as_mut().expect("initialize the browser engine")))
}

fn configure(action: impl FnOnce(&mut Engine) -> Result<()>) -> u32 {
    with_engine(|engine| match action(engine) {
        Ok(()) => 1,
        Err(error) => {
            engine.error = error.to_string();
            0
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn initialize(input_db: f32, output_db: f32, muted: u32) {
    ENGINE.set(Some(Engine {
        library: Library::workspace(),
        graph: None,
        bytes: Vec::new(),
        error: String::new(),
        input: [0.0; BLOCK],
        output: [[0.0; 2]; BLOCK],
        input_gain: db(input_db),
        output_gain: if muted == 0 { db(output_db) } else { 0.0 },
    }));
}

#[unsafe(no_mangle)]
pub extern "C" fn data_buffer(size: usize) -> *mut u8 {
    with_engine(|engine| {
        if size == 0 || size > MAX_CAPTURE_BYTES {
            engine.error = "Audio data must be between 1 byte and 32 MiB".into();
            return std::ptr::null_mut();
        }
        engine.bytes.resize(size, 0);
        engine.bytes.as_mut_ptr()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn load_graph() -> u32 {
    configure(|engine| {
        let graph = serde_json::from_slice(&std::mem::take(&mut engine.bytes))?;
        engine.library.replace_graph(0, 0, graph)?;
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn load_capture(index: usize) -> u32 {
    configure(|engine| engine.load_capture(index))
}

#[unsafe(no_mangle)]
pub extern "C" fn build_graph() -> u32 {
    configure(|engine| {
        engine.graph = Some(Graph::new_mono_input(
            engine.library.graph(0, 0)?,
            &engine.library,
        )?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn latency_frames() -> usize {
    with_engine(|engine| engine.graph.as_ref().map_or(0, Graph::latency_frames))
}

#[unsafe(no_mangle)]
pub extern "C" fn input_buffer() -> *mut f32 {
    with_engine(|engine| engine.input.as_mut_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn output_buffer() -> *const f32 {
    with_engine(|engine| engine.output.as_ptr().cast())
}

#[unsafe(no_mangle)]
pub extern "C" fn error_buffer() -> *const u8 {
    with_engine(|engine| engine.error.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn error_size() -> usize {
    with_engine(|engine| engine.error.len())
}

#[unsafe(no_mangle)]
pub extern "C" fn process_block(input_db: f32, output_db: f32, muted: u32) {
    with_engine(|engine| engine.process(input_db, output_db, muted != 0));
}
