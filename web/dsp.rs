use std::cell::RefCell;
use toanwood::{
    BLOCK, Result,
    effects::{Buffer, db},
    graph::Graph,
    preset::{IrImport, IrKind, Library, NamImport, NamKind, NamSize, RigSlot},
};

const MAX_CAPTURE_BYTES: usize = 32 * 1024 * 1024;

struct Engine {
    library: Library,
    preset: usize,
    graph: Option<Graph>,
    capture: Vec<u8>,
    error: String,
    input: [f32; BLOCK],
    output: Buffer,
    input_gain: f32,
    output_gain: f32,
}

impl Engine {
    fn load_capture(&mut self, slot: u32, amp_mode: u32, mix: f32, lite: bool) -> Result<()> {
        let bytes = std::mem::take(&mut self.capture);
        let bytes = bytes.as_slice();
        match slot {
            0 | 1 => {
                let slot = if slot == 0 {
                    RigSlot::Pedal
                } else {
                    RigSlot::Amp
                };
                let capture = NamImport::read(slot.label(), String::new(), bytes)?;
                self.library.set_nam(self.preset, 0, slot, capture)?;
                if lite {
                    self.library
                        .set_nam_size(self.preset, 0, slot, NamSize::Lite)?;
                }
                if slot == RigSlot::Amp && amp_mode != 0 {
                    let kind = if amp_mode == 1 {
                        NamKind::Head
                    } else {
                        NamKind::AmpAndCab
                    };
                    self.library.set_amp_kind(self.preset, 0, kind)?;
                }
            }
            2 | 3 => {
                let kind = if slot == 2 {
                    IrKind::Cabinet
                } else {
                    IrKind::Reverb
                };
                let ir = IrImport::read(kind.label(), kind, bytes)?;
                self.library.set_ir(self.preset, 0, ir)?;
                if kind == IrKind::Reverb {
                    self.library.set_reverb_mix(self.preset, 0, mix)?;
                }
            }
            _ => return Err("Unknown capture slot".into()),
        }
        Ok(())
    }

    fn process(&mut self, input_db: f32, output_db: f32, muted: bool, reverb_mix: f32) {
        let Some(graph) = &mut self.graph else { return };
        graph.set_reverb_mix(reverb_mix);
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
pub extern "C" fn initialize(preset: usize, input_db: f32, output_db: f32, muted: u32) {
    ENGINE.set(Some(Engine {
        library: Library::factory().expect("build starter rigs"),
        preset,
        graph: None,
        capture: Vec::new(),
        error: String::new(),
        input: [0.0; BLOCK],
        output: [[0.0; 2]; BLOCK],
        input_gain: db(input_db),
        output_gain: if muted == 0 { db(output_db) } else { 0.0 },
    }));
}

#[unsafe(no_mangle)]
pub extern "C" fn capture_buffer(size: usize) -> *mut u8 {
    with_engine(|engine| {
        if size == 0 || size > MAX_CAPTURE_BYTES {
            engine.error = "Capture files must be between 1 byte and 32 MiB".into();
            return std::ptr::null_mut();
        }
        engine.capture.resize(size, 0);
        engine.capture.as_mut_ptr()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn load_capture(slot: u32, amp_mode: u32, mix: f32, lite: u32) -> u32 {
    configure(|engine| engine.load_capture(slot, amp_mode, mix, lite != 0))
}

#[unsafe(no_mangle)]
pub extern "C" fn build_graph() -> u32 {
    configure(|engine| {
        engine.graph = Some(Graph::new_mono_input(
            engine.library.graph(engine.preset, 0)?,
            &engine.library,
        )?);
        Ok(())
    })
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
pub extern "C" fn process_block(input_db: f32, output_db: f32, muted: u32, reverb_mix: f32) {
    with_engine(|engine| engine.process(input_db, output_db, muted != 0, reverb_mix));
}
