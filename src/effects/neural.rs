use super::{
    db,
    filter::{Biquad, tone},
};
use crate::{
    BLOCK, Result, SAMPLE_RATE,
    preset::{Library, NamKind, Node},
};
use nam_rs::{Model, ModelConfig, NamModel};

pub(crate) fn validate_import(bytes: &[u8]) -> Result<NamKind> {
    let file = read_model(bytes, "Model")?;
    let mut history = 0;
    check_history(&file, &mut history)?;
    // Check construction and the mono processing path before adding a model to
    // the session. Some malformed configurations assert inside the NAM runtime.
    std::panic::catch_unwind(|| -> Result<()> {
        let mut model = Model::from_nam(&file)?;
        let mut samples = [0.01; BLOCK];
        model.process_buffer(&mut samples);
        if !samples.iter().all(|sample| sample.is_finite()) {
            return Err("NAM model produced non-finite samples".into());
        }
        Ok(())
    })
    .map_err(|_| "Invalid NAM model configuration")??;
    let metadata = file.metadata_typed();
    let gear = metadata
        .gear_type
        .as_deref()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
        .replace('-', "_");
    Ok(if gear == "pedal" {
        NamKind::Pedal
    } else if !matches!(gear.as_str(), "cab" | "ir") && metadata.includes_cab() == Some(true) {
        NamKind::AmpAndCab
    } else if matches!(gear.as_str(), "amp" | "preamp" | "pedal_amp") {
        NamKind::Head
    } else {
        NamKind::Unknown
    })
}

fn read_model(bytes: &[u8], name: &str) -> Result<NamModel> {
    let file = NamModel::from_json_str(std::str::from_utf8(bytes)?)?;
    if (file.expected_sample_rate() - SAMPLE_RATE as f64).abs() > 1.0 {
        return Err(format!(
            "{name} requires {} Hz; ToanWood runs at {SAMPLE_RATE} Hz",
            file.expected_sample_rate()
        )
        .into());
    }
    Ok(file)
}

// Dilations determine runtime allocations independently of the file's weight
// count. Bound the history shared by all arrays and nested models before build.
fn check_history(file: &NamModel, history: &mut usize) -> Result<()> {
    match &file.config {
        ModelConfig::WaveNet(config) => {
            for array in &config.layers {
                for (&kernel, &dilation) in array.kernel_sizes.iter().zip(&array.dilations) {
                    let samples = kernel.saturating_sub(1).saturating_mul(dilation);
                    *history =
                        history.saturating_add(samples.saturating_mul(array.channels.max(1)));
                    if kernel == 0 || dilation == 0 || *history > 4 * 1024 * 1024 {
                        return Err("Unsupported NAM convolution history".into());
                    }
                }
            }
            if let Some(condition) = &config.condition_dsp {
                check_history(condition, history)?;
            }
        }
        ModelConfig::Slimmable(config) => {
            for submodel in &config.submodels {
                check_history(&submodel.model, history)?;
            }
        }
        ModelConfig::Lstm(_) => {}
    }
    Ok(())
}

pub struct Neural {
    models: Vec<Model>,
    input_gain: f32,
    output_gain: f32,
    filters: Vec<Biquad>,
    mix: f32,
}
impl Neural {
    pub fn new(node: &Node, library: &Library) -> Result<Self> {
        Self::with_input(node, library, false)
    }

    pub(super) fn with_input(node: &Node, library: &Library, mono: bool) -> Result<Self> {
        let id = &node.resources.first().ok_or("NAM node has no resource")?.id;
        let file = read_model(library.resource(id)?, &format!("NAM {id}"))?;
        let channels = if mono { 1 } else { 2 };
        let mut models = Vec::with_capacity(channels);
        for _ in 0..channels {
            let mut model = Model::from_nam(&file)?;
            let mut warmup = vec![0.0; model.receptive_field().max(4800)];
            model.process_buffer(&mut warmup);
            models.push(model);
        }
        let mut filters = tone(
            node.p("bass", 0.0),
            node.p("mid", 0.0),
            node.p("treble", 0.0),
            node.p("presence", 0.0),
        );
        filters.push(Biquad::cut(5.0, true));
        Ok(Self {
            models,
            input_gain: db(node.p("inputGain", 0.0)),
            output_gain: db(node.p("outputGain", 0.0)),
            filters,
            mix: node.p("mix", 1.0).clamp(0.0, 1.0),
        })
    }
    pub fn process(&mut self, buffer: &mut [[f32; 2]; BLOCK]) {
        for (ch, model) in self.models.iter_mut().enumerate() {
            let mut work = [0.0; BLOCK];
            for (i, f) in buffer.iter().enumerate() {
                work[i] = f[ch] * self.input_gain;
            }
            model.process_buffer(&mut work);
            for (i, frame) in buffer.iter_mut().enumerate() {
                let mut x = work[i];
                for filter in &mut self.filters {
                    x = filter.tick(x, ch);
                }
                frame[ch] = frame[ch] * (1.0 - self.mix) + x * self.output_gain * self.mix;
            }
        }
        if self.models.len() == 1 {
            for frame in buffer {
                frame[1] = frame[0];
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn model_count(&self) -> usize {
        self.models.len()
    }
}
