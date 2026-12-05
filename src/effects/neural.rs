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
    build_model(&file, false)?;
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

fn build_model(file: &NamModel, warm: bool) -> Result<Model> {
    // Check construction and the mono processing path before adding a model to
    // the session. Some malformed configurations assert inside the NAM runtime.
    std::panic::catch_unwind(|| -> Result<Model> {
        let mut model = Model::from_nam(file)?;
        let mut samples = [0.01; BLOCK];
        model.process_buffer(&mut samples);
        if !samples.iter().all(|sample| sample.is_finite()) {
            return Err("NAM model produced non-finite samples".into());
        }
        model.reset();
        if warm {
            let frames = model.receptive_field().clamp(4800, 48000);
            let mut silence = [0.0; BLOCK];
            for start in (0..frames).step_by(BLOCK) {
                silence.fill(0.0);
                model.process_buffer(&mut silence[..(frames - start).min(BLOCK)]);
            }
        }
        Ok(model)
    })
    .map_err(|_| "Invalid NAM model configuration")?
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
    check_budget(&file, &mut 0)?;
    Ok(file)
}

pub(crate) fn runtime_budget(node: &Node, library: &Library) -> Result<usize> {
    let id = &node.resources.first().ok_or("NAM node has no resource")?.id;
    let model = read_model(library.resource(id)?, &format!("NAM {id}"))?;
    let mut budget = 0;
    check_budget(&model, &mut budget)?;
    Ok(budget)
}

// Dilations determine runtime allocations independently of the file's weight
// count. Bound the history shared by all arrays and nested models before build.
fn check_budget(file: &NamModel, floats: &mut usize) -> Result<()> {
    let width = |width: usize| (1..=1024).contains(&width);
    *floats = floats.saturating_add(file.weights.len());
    match &file.config {
        ModelConfig::WaveNet(config) => {
            let mut field = 0usize;
            if !width(config.in_channels) || config.layers.len() > 128 {
                return Err("Unsupported NAM layer dimensions".into());
            }
            for array in &config.layers {
                if ![
                    array.channels,
                    array.bottleneck,
                    array.input_size,
                    array.condition_size,
                    array.head_size,
                ]
                .into_iter()
                .all(width)
                    || array.dilations.len() > 128
                {
                    return Err("Unsupported NAM layer dimensions".into());
                }
                let head = array.head_kernel_size.saturating_sub(1);
                field = field.saturating_add(head);
                *floats = floats.saturating_add(head.saturating_mul(array.head_size));
                for (&kernel, &dilation) in array.kernel_sizes.iter().zip(&array.dilations) {
                    let samples = kernel.saturating_sub(1).saturating_mul(dilation);
                    field = field.saturating_add(samples);
                    *floats = floats.saturating_add(samples.saturating_mul(array.channels));
                    if kernel == 0 || dilation == 0 || field > 192000 || *floats > 8 * 1024 * 1024 {
                        return Err("Unsupported NAM convolution history".into());
                    }
                }
            }
            if let Some(head) = &config.post_stack_head {
                if !width(head.channels)
                    || !width(head.out_channels)
                    || head.kernel_sizes.len() > 128
                {
                    return Err("Unsupported NAM layer dimensions".into());
                }
                for &kernel in &head.kernel_sizes {
                    if !(1..=192000).contains(&kernel) {
                        return Err("Unsupported NAM convolution history".into());
                    }
                    *floats = floats.saturating_add(kernel.saturating_mul(head.channels));
                }
            }
            if let Some(condition) = &config.condition_dsp {
                check_budget(condition, floats)?;
            }
        }
        ModelConfig::Slimmable(config) => {
            if config.submodels.len() > 128 {
                return Err("Unsupported NAM model count".into());
            }
            for submodel in &config.submodels {
                check_budget(&submodel.model, floats)?;
            }
        }
        ModelConfig::Lstm(config) => {
            if !width(config.input_size) || !width(config.hidden_size) || config.num_layers > 128 {
                return Err("Unsupported NAM layer dimensions".into());
            }
            *floats = floats.saturating_add(config.hidden_size * config.num_layers * 8);
        }
    }
    if *floats > 8 * 1024 * 1024 {
        return Err("Unsupported NAM memory requirements".into());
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
            models.push(build_model(&file, true)?);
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
