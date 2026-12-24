use super::{
    db,
    filter::{Biquad, tone},
};
use crate::{
    BLOCK, Result, SAMPLE_RATE,
    preset::{Library, NamSize, Node},
};
use nam_rs::{GatingMode, Model, ModelConfig, NamModel};

pub(crate) const NAM_RIG_BUDGET: usize = 64 * 1024 * 1024;

pub(crate) struct PreparedNam {
    file: NamModel,
    instance_bytes: usize,
    parsed_bytes: usize,
}

impl PreparedNam {
    pub(crate) fn is_slimmable(&self) -> bool {
        matches!(&self.file.config, ModelConfig::Slimmable(config) if config.submodels.len() > 1)
    }
    pub(crate) fn parse(bytes: &[u8]) -> Result<Self> {
        let file = NamModel::from_json_str(std::str::from_utf8(bytes)?)?;
        if (file.expected_sample_rate() - SAMPLE_RATE as f64).abs() > 1.0 {
            return Err(format!(
                "NAM requires {} Hz; ToanWood runs at {SAMPLE_RATE} Hz",
                file.expected_sample_rate()
            )
            .into());
        }
        let mut plan = NamMemory::default();
        plan.model(&file)?;
        Ok(Self {
            file,
            instance_bytes: plan.floats * size_of::<f32>(),
            parsed_bytes: plan.weights * size_of::<f32>(),
        })
    }

    fn charge(&self, mono: bool, remaining: &mut usize) -> Result<()> {
        let instances = if mono { 1 } else { 2 };
        let bytes = self.parsed_bytes + self.instance_bytes * instances;
        *remaining = remaining
            .checked_sub(bytes)
            .ok_or("Rig exceeds the NAM memory budget")?;
        Ok(())
    }

    pub(crate) fn validate_import(&self) -> Result<()> {
        build_model(&self.file, NamSize::Full).map(drop)
    }
}

// nam-rs reserves scratch for 1024 frames even for smaller caller blocks.
const NAM_BLOCK: usize = 1024;
const MAX_HISTORY: usize = 192_000;

#[derive(Default)]
struct NamMemory {
    floats: usize,
    weights: usize,
}

impl NamMemory {
    fn add(&mut self, floats: usize) -> Result<()> {
        self.floats = self.floats.saturating_add(floats);
        if self.floats.saturating_add(self.weights) > NAM_RIG_BUDGET / size_of::<f32>() {
            return Err("Unsupported NAM memory requirements".into());
        }
        Ok(())
    }

    fn scratch(&mut self, channels: usize) -> Result<()> {
        self.add(channels * (NAM_BLOCK + 1))
    }

    fn conv(&mut self, input: usize, kernel: usize, dilation: usize) -> Result<usize> {
        let history = kernel.saturating_sub(1).saturating_mul(dilation);
        if kernel == 0 || dilation == 0 || history > MAX_HISTORY {
            return Err("Unsupported NAM convolution history".into());
        }
        if history > 0 {
            self.add(input * Self::history_storage(history))?;
        }
        Ok(history)
    }

    fn history_storage(history: usize) -> usize {
        // Planar history with room for the next block, plus a settled snapshot.
        2 * history + history.max(NAM_BLOCK)
    }

    fn model(&mut self, file: &NamModel) -> Result<usize> {
        let width = |value| (1..=1024).contains(&value);
        self.weights = self.weights.saturating_add(file.weights.len());
        // Coefficients and an allowance for model headers and allocations.
        self.add(file.weights.len().saturating_add(1024))?;
        match &file.config {
            ModelConfig::WaveNet(config) => {
                if !width(config.in_channels) || !(1..=128).contains(&config.layers.len()) {
                    return Err("Unsupported NAM layer dimensions".into());
                }
                let condition_width = match &config.condition_dsp {
                    Some(condition) => self.model(condition)?,
                    None => 1,
                };
                let mut history = 0;
                let mut signal_width = 1;
                let mut carry_width = 1;
                let mut output_width = 1;
                for array in &config.layers {
                    let channels = array.channels;
                    let bottleneck = array.bottleneck;
                    let condition = array.condition_size;
                    let head = if array.head1x1.active {
                        array.head1x1.out_channels.unwrap_or(channels)
                    } else {
                        bottleneck
                    };
                    if ![
                        channels,
                        bottleneck,
                        condition,
                        head,
                        array.input_size,
                        array.head_size,
                    ]
                    .into_iter()
                    .all(width)
                        || !(1..=128).contains(&array.dilations.len())
                        || array.kernel_sizes.len() != array.dilations.len()
                    {
                        return Err("Unsupported NAM layer dimensions".into());
                    }
                    let mid = if array.gating_mode() == GatingMode::None {
                        bottleneck
                    } else {
                        2 * bottleneck
                    };
                    signal_width = signal_width.max(channels);
                    carry_width = carry_width.max(channels).max(head).max(array.head_size);
                    output_width = array.head_size;
                    self.add(256)?;
                    self.scratch(2 * channels + head)?;
                    self.conv(array.input_size, 1, 1)?;
                    history += self.conv(head, array.head_kernel_size, array.head_dilation)?;

                    for (&kernel, &dilation) in array.kernel_sizes.iter().zip(&array.dilations) {
                        self.add(1024)?;
                        self.scratch(2 * channels + 3 * mid + condition + 2 * bottleneck + head)?;
                        history += self.conv(channels, kernel, dilation)?;
                        self.conv(condition, 1, 1)?;
                        if array.layer1x1.active {
                            self.conv(bottleneck, 1, 1)?;
                        }
                        if array.head1x1.active {
                            self.conv(bottleneck, 1, 1)?;
                        }
                        for (film, rows) in [
                            (&array.conv_pre_film, channels),
                            (&array.conv_post_film, mid),
                            (&array.input_mixin_pre_film, condition),
                            (&array.input_mixin_post_film, mid),
                            (&array.activation_pre_film, mid),
                            (&array.activation_post_film, bottleneck),
                            (&array.layer1x1_post_film, channels),
                            (&array.head1x1_post_film, head.max(channels)),
                        ] {
                            if film.active {
                                self.conv(condition, 1, 1)?;
                                self.scratch(if film.shift { 2 * rows } else { rows })?;
                            }
                        }
                        if history > MAX_HISTORY {
                            return Err("Unsupported NAM convolution history".into());
                        }
                    }
                }
                self.scratch(2 * signal_width + 2 * carry_width + condition_width + 1)?;
                if let Some(head) = &config.post_stack_head {
                    if !width(head.channels)
                        || !width(head.out_channels)
                        || !(1..=128).contains(&head.kernel_sizes.len())
                    {
                        return Err("Unsupported NAM layer dimensions".into());
                    }
                    self.scratch(
                        output_width + 2 * output_width.max(head.channels).max(head.out_channels),
                    )?;
                    let mut input = output_width;
                    for &kernel in &head.kernel_sizes {
                        self.add(128)?;
                        history += self.conv(input, kernel, 1)?;
                        input = head.channels;
                    }
                    if history > MAX_HISTORY {
                        return Err("Unsupported NAM convolution history".into());
                    }
                    output_width = head.out_channels;
                } else {
                    self.scratch(1)?;
                }
                Ok(output_width)
            }
            ModelConfig::Slimmable(config) => {
                if !(1..=128).contains(&config.submodels.len()) {
                    return Err("Unsupported NAM model count".into());
                }
                let mut output_width = 1;
                for submodel in &config.submodels {
                    output_width = output_width.max(self.model(&submodel.model)?);
                }
                Ok(output_width)
            }
            ModelConfig::Lstm(config) => {
                if !width(config.input_size)
                    || !width(config.hidden_size)
                    || !(1..=128).contains(&config.num_layers)
                {
                    return Err("Unsupported NAM layer dimensions".into());
                }
                let hidden = config.hidden_size;
                // nam-rs pads cells to eight lanes on x86-64 and four on aarch64.
                let padded = hidden.next_multiple_of(8);
                self.add(2 * hidden)?;
                for layer in 0..config.num_layers {
                    let input = if layer == 0 {
                        config.input_size
                    } else {
                        hidden
                    };
                    let row = input + hidden;
                    // Extra coefficient padding, gates, input, and recurrent state.
                    let coefficient_padding = 4 * (padded - hidden) * (row + 1);
                    let state_and_scratch = 10 * padded - 2 * hidden + row;
                    self.add(coefficient_padding + state_and_scratch + 128)?;
                }
                Ok(1)
            }
            ModelConfig::Linear(config) => {
                let history = config.receptive_field.saturating_sub(1);
                if history > MAX_HISTORY {
                    return Err("Unsupported NAM convolution history".into());
                }
                self.add(Self::history_storage(history))?;
                Ok(1)
            }
            ModelConfig::Sequential(config) => {
                if !(1..=128).contains(&config.models.len()) {
                    return Err("Unsupported NAM model count".into());
                }
                for model in &config.models {
                    self.model(model)?;
                }
                Ok(1)
            }
            _ => Err("Unsupported NAM model architecture".into()),
        }
    }
}

enum NamModels {
    Mono(Model),
    Stereo([Model; 2]),
}

impl NamModels {
    fn as_mut_slice(&mut self) -> &mut [Model] {
        match self {
            Self::Mono(model) => std::slice::from_mut(model),
            Self::Stereo(models) => models,
        }
    }
}

fn build_model(file: &NamModel, size: NamSize) -> Result<Model> {
    // Check construction and the mono processing path before adding a model to
    // the session. Some malformed configurations assert inside the NAM runtime.
    std::panic::catch_unwind(|| -> Result<Model> {
        let mut model = Model::from_nam(file)?;
        if size == NamSize::Lite
            && let Some(container) = model.as_slimmable_mut()
        {
            container.select(0);
        }
        let mut samples = [0.01; BLOCK];
        model.process_buffer(&mut samples);
        if !samples.iter().all(|sample| sample.is_finite()) {
            return Err("NAM model produced non-finite samples".into());
        }
        // Restore the settled state captured by Model::from_nam.
        model.reset();
        Ok(model)
    })
    .map_err(|_| "Invalid NAM model configuration")?
}

pub struct Neural {
    models: NamModels,
    input_gain: f32,
    output_gain: f32,
    filters: Vec<Biquad>,
    mix: f32,
}
impl Neural {
    pub(super) fn with_input(
        node: &Node,
        library: &Library,
        mono: bool,
        budget: &mut usize,
    ) -> Result<Self> {
        let id = &node.resources.first().ok_or("NAM node has no resource")?.id;
        let prepared = library.prepared_nam(id)?;
        prepared.charge(mono, budget)?;
        let size = NamSize::from_node(node);
        let model = build_model(&prepared.file, size)?;
        let models = if mono {
            NamModels::Mono(model)
        } else {
            NamModels::Stereo([model, build_model(&prepared.file, size)?])
        };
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
        for (ch, model) in self.models.as_mut_slice().iter_mut().enumerate() {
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
        if matches!(self.models, NamModels::Mono(_)) {
            for frame in buffer {
                frame[1] = frame[0];
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn model_count(&self) -> usize {
        if matches!(self.models, NamModels::Mono(_)) {
            1
        } else {
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slimmable_capture_uses_the_selected_model_and_saves_the_setting() {
        let full: serde_json::Value =
            serde_json::from_slice(include_bytes!("../../tests/data/test-model.nam")).unwrap();
        let mut lite = full.clone();
        lite["weights"][14] = serde_json::json!(0.5);
        let bytes = serde_json::to_vec(&serde_json::json!({
            "version": "0.7.0",
            "architecture": "SlimmableContainer",
            "sample_rate": 48000,
            "weights": [],
            "config": { "submodels": [
                { "max_value": 0.5, "model": lite },
                { "max_value": 1.0, "model": full }
            ] }
        }))
        .unwrap();
        let prepared = PreparedNam::parse(&bytes).unwrap();
        assert!(prepared.is_slimmable());
        let full = build_model(&prepared.file, NamSize::Full).unwrap();
        let lite = build_model(&prepared.file, NamSize::Lite).unwrap();
        assert_eq!(full.as_slimmable().unwrap().active_index(), 1);
        assert_eq!(lite.as_slimmable().unwrap().active_index(), 0);

        let imported = crate::preset::NamImport::read("Slimmable", bytes.as_slice()).unwrap();
        let mut library = Library::from_nam(imported).unwrap();
        let preset = 0;
        let mut graph = library.graph(preset, 0).unwrap().clone();
        let node = graph
            .nodes
            .iter_mut()
            .find(|node| node.kind == "nam")
            .unwrap();
        assert_eq!(library.node_capture(node).unwrap().0, Some(NamSize::Full));
        node.params.insert("namSize".into(), 0.0);
        library.replace_graph(preset, 0, graph).unwrap();
        let graph = library.graph(preset, 0).unwrap();
        let graph: crate::preset::SignalGraph =
            serde_json::from_slice(&serde_json::to_vec(graph).unwrap()).unwrap();
        let rebuilt = graph.nodes.iter().find(|node| node.kind == "nam").unwrap();
        assert_eq!(NamSize::from_node(rebuilt), NamSize::Lite);
    }

    #[test]
    fn reference_models_match_sample_processing_across_block_boundaries() {
        let files: [&[u8]; 2] = [
            include_bytes!("../../tests/data/nam-reference-wavenet.nam"),
            include_bytes!("../../tests/data/nam-reference-lstm.nam"),
        ];
        for bytes in files {
            let prepared = PreparedNam::parse(bytes).unwrap();
            let mut scalar = build_model(&prepared.file, NamSize::Full).unwrap();
            let mut planar = build_model(&prepared.file, NamSize::Full).unwrap();
            let mut index = 0;
            for size in [128, 37, 128, 1, 128, 83, 128, 1024, 513, 128] {
                let samples: Vec<_> = (index..index + size)
                    .map(|n| {
                        if n < 500 {
                            (n as f32 * 0.031).sin() * 0.17
                        } else {
                            0.0
                        }
                    })
                    .collect();
                let mut block = samples.clone();
                planar.process_buffer(&mut block);
                for (input, output) in samples.into_iter().zip(block) {
                    let expected = scalar.process_sample(input);
                    assert!(
                        (output - expected).abs() < 1e-5,
                        "block={output}, sample={expected}"
                    );
                }
                index += size;
            }
        }
    }

    #[test]
    fn wide_stacks_exceed_the_plan_before_model_construction() {
        let file = serde_json::json!({
            "version": "0.5.4", "architecture": "WaveNet", "sample_rate": 48000,
            "config": {
                "layers": [{
                    "input_size": 1, "condition_size": 1, "channels": 256, "head_size": 1,
                    "kernel_size": 1, "dilations": vec![1; 32], "activation": "ReLU",
                    "head_bias": false
                }],
                "head_scale": 1.0
            },
            "weights": []
        });
        let error = PreparedNam::parse(file.to_string().as_bytes())
            .err()
            .unwrap();
        assert_eq!(error.to_string(), "Unsupported NAM memory requirements");
    }

    #[test]
    fn sequential_models_charge_each_linear_child() {
        let linear = serde_json::json!({
            "version": "0.7.0", "architecture": "Linear",
            "config": {"receptive_field": 2, "bias": false},
            "weights": [0.5, 0.5],
        });
        let prepared = PreparedNam::parse(linear.to_string().as_bytes()).unwrap();
        let mut sequential = serde_json::json!({
            "version": "0.7.0", "architecture": "Sequential",
            "config": {"models": [linear.clone(), linear]},
            "weights": [],
        });
        let chain = PreparedNam::parse(sequential.to_string().as_bytes()).unwrap();
        assert_eq!(chain.parsed_bytes, 2 * prepared.parsed_bytes);
        assert!(chain.instance_bytes >= 2 * prepared.instance_bytes);
        let mut model = build_model(&chain.file, NamSize::Full).unwrap();
        let mut block = [1.0, 0.0, 0.0, 0.0];
        model.process_buffer(&mut block);
        assert_eq!(block, [0.25, 0.5, 0.25, 0.0]);

        sequential["config"]["models"][1]["config"]["receptive_field"] =
            serde_json::json!(MAX_HISTORY + 2);
        let error = PreparedNam::parse(sequential.to_string().as_bytes())
            .err()
            .unwrap();
        assert_eq!(error.to_string(), "Unsupported NAM convolution history");
    }

    #[test]
    fn stereo_charges_two_independent_histories() {
        let model = PreparedNam::parse(include_bytes!("../../tests/data/test-model.nam")).unwrap();
        let bytes = model.parsed_bytes + model.instance_bytes;
        let mut remaining = bytes;
        assert!(model.charge(false, &mut remaining).is_err());
        model.charge(true, &mut remaining).unwrap();
        assert_eq!(remaining, 0);
    }
}
