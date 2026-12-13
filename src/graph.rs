use crate::{
    BLOCK, Result,
    effects::{Buffer, Effect, db, neural::NAM_RIG_BUDGET, time::DelayLine},
    preset::{Library, SignalGraph},
};
use std::collections::HashMap;

struct Incoming {
    source: usize,
    gain: [f32; 2],
    delay: Option<([DelayLine; 2], f32)>,
    active: bool,
}
struct Stage {
    effect: Effect,
    incoming: Vec<Incoming>,
    output: Buffer,
}
pub struct Graph {
    stages: Vec<Stage>,
    order: Vec<usize>,
    input: usize,
    output: usize,
    mono_input: bool,
    latency_frames: usize,
}
impl Graph {
    pub fn new(graph: &SignalGraph, library: &Library) -> Result<Self> {
        Self::build(graph, library, false)
    }

    /// Build for a single input channel. `process` reads the first input channel
    /// and emits stereo output through the same graph as `new`.
    pub fn new_mono_input(graph: &SignalGraph, library: &Library) -> Result<Self> {
        Self::build(graph, library, true)
    }

    fn build(graph: &SignalGraph, library: &Library, mono_input: bool) -> Result<Self> {
        if graph.nodes.len() > 256 || graph.edges.len() > 1024 {
            return Err("graph is too large".into());
        }
        let mut ids = HashMap::new();
        for (i, node) in graph.nodes.iter().enumerate() {
            if ids.insert(node.id.as_str(), i).is_some() {
                return Err(format!("duplicate node {}", node.id).into());
            }
        }
        let input = *ids.get("__input__").ok_or("graph is missing __input__")?;
        let output = *ids.get("__output__").ok_or("graph is missing __output__")?;
        if graph.nodes[input].kind != "input" || graph.nodes[output].kind != "output" {
            return Err("Invalid graph input or output".into());
        }
        let mut routes = Vec::new();
        for (i, node) in graph.nodes.iter().enumerate() {
            let mut incoming = Vec::new();
            for edge in graph.edges.iter().filter(|e| e.to == node.id) {
                let source = *ids
                    .get(edge.from.as_str())
                    .ok_or_else(|| format!("edge has unknown source {}", edge.from))?;
                if source == output {
                    return Err("Output node cannot have outgoing edges".into());
                }
                if !edge.gain.is_finite() || edge.gain.abs() > 16.0 {
                    return Err("invalid edge gain".into());
                }
                let mixer = node.kind == "mixer";
                let mut gain = [edge.gain; 2];
                let mut delay = None;
                let mut active = true;
                let port = edge.to_port;
                if mixer && port > 15 {
                    return Err("mixer input port exceeds 15".into());
                }
                if mixer && node.enabled {
                    let level = if node.p(&format!("mute_{port}"), 0.0) > 0.5 {
                        0.0
                    } else {
                        db(node.p(&format!("level_{port}"), 0.0) + node.p("masterLevel", 0.0))
                    };
                    let pan = node.p(&format!("pan_{port}"), 0.0).clamp(-1.0, 1.0);
                    let angle = (pan + 1.0) * std::f32::consts::FRAC_PI_4;
                    gain = [
                        edge.gain * level * angle.cos(),
                        edge.gain * level * angle.sin(),
                    ];
                    let samples = node.p(&format!("delay_{port}"), 0.0).clamp(0.0, 1000.0) * 48.0;
                    if samples >= 1.0 {
                        delay = Some((
                            std::array::from_fn(|_| DelayLine::new(samples.ceil() as usize + 3)),
                            samples,
                        ));
                    }
                }
                if node.kind == "ab_select" {
                    if port > 1 {
                        return Err("A/B pedal input must be A or B".into());
                    }
                    let active_port = usize::from(node.enabled && node.p("input", 0.0) > 0.5);
                    active &= port == active_port;
                } else if node.kind == "ab_switch" && port != 0 {
                    return Err("A/B output switch has only one input port".into());
                }
                let source_node = &graph.nodes[source];
                if source_node.kind == "ab_switch" {
                    if edge.from_port > 1 {
                        return Err("A/B output switch output must be A or B".into());
                    }
                    let active_port =
                        usize::from(source_node.enabled && source_node.p("output", 0.0) > 0.5);
                    active &= edge.from_port == active_port;
                } else if source_node.kind == "ab_select" && edge.from_port != 0 {
                    return Err("A/B pedal has only one output port".into());
                }
                incoming.push(Incoming {
                    source,
                    gain: if active { gain } else { [0.0; 2] },
                    delay,
                    active,
                });
            }
            if i == input && !incoming.is_empty() {
                return Err("input node cannot have incoming edges".into());
            }
            routes.push(incoming);
        }
        for edge in &graph.edges {
            if !ids.contains_key(edge.to.as_str()) {
                return Err(format!("edge has unknown destination {}", edge.to).into());
            }
        }
        let mut order = Vec::new();
        let mut placed = vec![false; routes.len()];
        while order.len() < routes.len() {
            let mut progress = false;
            for (i, incoming) in routes.iter().enumerate() {
                if !placed[i] && incoming.iter().all(|e| placed[e.source]) {
                    placed[i] = true;
                    order.push(i);
                    progress = true;
                }
            }
            if !progress {
                return Err("preset graph contains a cycle".into());
            }
        }

        // Decide before processing starts. Stateful models need both histories
        // after any stage that can make the channels differ.
        let mut mono_outputs = vec![false; routes.len()];
        let mut stages: Vec<Option<Stage>> = (0..routes.len()).map(|_| None).collect();
        let mut nam_budget = NAM_RIG_BUDGET;
        for &index in &order {
            let incoming = std::mem::take(&mut routes[index]);
            let mono = mono_input
                && incoming.iter().all(|edge| {
                    mono_outputs[edge.source] && edge.gain[0].to_bits() == edge.gain[1].to_bits()
                });
            let node = &graph.nodes[index];
            let effect = Effect::with_input(node, library, mono, &mut nam_budget)
                .map_err(|e| format!("{}: {e}", node.label))?;
            mono_outputs[index] = mono && effect.preserves_mono();
            stages[index] = Some(Stage {
                effect,
                incoming,
                output: [[0.0; 2]; BLOCK],
            });
        }
        let mut stages: Vec<_> = stages.into_iter().map(Option::unwrap).collect();
        // The full graph has been checked, including branches that could become
        // active after switching. Now drop closed A/B routes from the DSP plan.
        let mut has_signal = vec![false; stages.len()];
        let mut latencies = vec![0; stages.len()];
        for &index in &order {
            let stage = &mut stages[index];
            let root = stage.incoming.is_empty();
            stage
                .incoming
                .retain(|edge| edge.active && has_signal[edge.source]);
            has_signal[index] = root || !stage.incoming.is_empty();
            latencies[index] = stage
                .incoming
                .iter()
                .map(|edge| latencies[edge.source])
                .max()
                .unwrap_or(0)
                + stage.effect.latency_frames();
        }
        let mut audible = vec![false; stages.len()];
        audible[output] = true;
        for &index in order.iter().rev() {
            if audible[index] {
                for edge in &stages[index].incoming {
                    audible[edge.source] = true;
                }
            }
        }
        order.retain(|&index| audible[index]);
        Ok(Self {
            stages,
            order,
            input,
            output,
            mono_input,
            latency_frames: latencies[output],
        })
    }

    pub fn latency_frames(&self) -> usize {
        self.latency_frames
    }
    pub fn process(&mut self, input: &Buffer, output: &mut Buffer) {
        let input = if self.mono_input {
            input.map(|frame| [frame[0]; 2])
        } else {
            *input
        };
        self.process_block(input, output);
    }

    pub fn process_mono(&mut self, input: &[f32; BLOCK], output: &mut Buffer) {
        self.process_block(input.map(|sample| [sample; 2]), output);
    }

    fn process_block(&mut self, input: Buffer, output: &mut Buffer) {
        for &index in &self.order {
            let mut buffer = if index == self.input {
                input
            } else {
                [[0.0; 2]; BLOCK]
            };
            // Incoming state and source outputs are disjoint by DAG construction.
            for edge_index in 0..self.stages[index].incoming.len() {
                let source = self.stages[index].incoming[edge_index].source;
                let samples = self.stages[source].output;
                let edge = &mut self.stages[index].incoming[edge_index];
                for i in 0..BLOCK {
                    for ch in 0..2 {
                        let x = if let Some((lines, delay)) = &mut edge.delay {
                            let x = lines[ch].read(*delay);
                            lines[ch].push(samples[i][ch]);
                            x
                        } else {
                            samples[i][ch]
                        };
                        buffer[i][ch] += x * edge.gain[ch];
                    }
                }
            }
            self.stages[index].effect.process(&mut buffer);
            self.stages[index].output = buffer;
        }
        *output = self.stages[self.output].output;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SAMPLE_RATE, preset::Node};
    use std::f64::consts::TAU;

    #[test]
    fn pitch_shifter_transposes_both_channels() {
        let library = Library::workspace();
        let frequencies = [82.4069, 164.8138];
        let mut output = [[0.0; 2]; BLOCK];
        for (semitones, octaves) in [
            (7.0, 0.0),
            (0.0, -1.0),
            (5.0, 1.0),
            (-3.0, -1.0),
            (-12.0, -2.0),
            (12.0, 2.0),
        ] {
            let signal = SignalGraph::chain([Node::new(
                "pitch",
                "pitch_shift",
                "Pitch Shifter",
                &[("semitones", semitones), ("octaves", octaves)],
            )]);
            let mut graph = Graph::new(&signal, &library).unwrap();
            let ratio = (f64::from(semitones + 12.0 * octaves) / 12.0).exp2();
            let mut correlation = [[0.0; 2]; 2];
            let mut samples = 0;
            for block in 0..(2 * SAMPLE_RATE as usize / BLOCK) {
                let radians = |frame| TAU * (block * BLOCK + frame) as f64 / f64::from(SAMPLE_RATE);
                let input = std::array::from_fn(|frame| {
                    frequencies.map(|hz| (radians(frame) * hz).sin() as f32 * 0.5)
                });
                assert_eq!(
                    crate::allocation_test::measure(|| graph.process(&input, &mut output)),
                    0
                );
                if block < SAMPLE_RATE as usize / (2 * BLOCK) {
                    continue;
                }
                for (frame, channels) in output.iter().enumerate() {
                    for ch in 0..2 {
                        let (sin, cos) = (radians(frame) * frequencies[ch] * ratio).sin_cos();
                        correlation[ch][0] += f64::from(channels[ch]) * sin;
                        correlation[ch][1] += f64::from(channels[ch]) * cos;
                    }
                    samples += 1;
                }
            }
            for [sin, cos] in correlation {
                let amplitude = 2.0 * sin.hypot(cos) / f64::from(samples);
                assert!(
                    amplitude > 0.35,
                    "{semitones} semitones, {octaves} octaves: {amplitude}"
                );
            }
        }
    }

    #[test]
    fn pitch_shifter_passes_dry_audio_without_delay() {
        let library = Library::workspace();
        let input = std::array::from_fn(|frame| [frame as f32 / BLOCK as f32, -0.25]);
        for params in [
            [("semitones", -12.0), ("octaves", 1.0)],
            [("octaves", 2.0), ("mix", 0.0)],
        ] {
            let signal =
                SignalGraph::chain([Node::new("pitch", "pitch_shift", "Pitch Shifter", &params)]);
            let mut graph = Graph::new(&signal, &library).unwrap();
            let mut output = [[0.0; 2]; BLOCK];
            graph.process(&input, &mut output);
            assert_eq!(input, output);
        }
    }

    #[test]
    fn starter_rigs_produce_usable_levels_without_allocating() {
        let library = Library::starter_workspace().unwrap();
        for preset in &library.presets {
            let mut graph = Graph::new(&preset.graph, &library).unwrap();
            let mut output = [[0.0; 2]; BLOCK];
            let mut peak = 0.0_f32;
            for block in 0..64 {
                let input = std::array::from_fn(|i| {
                    let t = (block * BLOCK + i) as f32 / crate::SAMPLE_RATE as f32;
                    let x = (t * 110.0 * std::f32::consts::TAU).sin() * 0.1;
                    [x, x]
                });
                assert_eq!(
                    crate::allocation_test::measure(|| graph.process(&input, &mut output)),
                    0
                );
                assert!(
                    output.iter().flatten().all(|x| x.is_finite()),
                    "{}",
                    preset.name
                );
                peak = peak.max(output.iter().flatten().map(|x| x.abs()).fold(0.0, f32::max));
            }
            assert!((0.03..0.98).contains(&peak), "{} peak {peak}", preset.name);
        }
    }

    #[test]
    fn mono_input_shares_nams_until_the_signal_can_become_stereo() {
        use crate::preset::{CaptureImport, Edge, IrImport, IrKind, NamImport, Node};
        use std::io::Cursor;

        let mut library = Library::workspace();
        let preset = 0;
        let weights = &include_bytes!("../tests/data/test-model.nam")[..];
        let nodes = ["pedal", "amp"].map(|id| Node::new(id, "nam", id, &[]));
        library
            .replace_graph(preset, 0, SignalGraph::chain(nodes))
            .unwrap();
        for id in ["pedal", "amp"] {
            let model = NamImport::read(id, weights).unwrap();
            library
                .set_node_capture(preset, 0, id, CaptureImport::Nam(model), None, false)
                .unwrap();
        }
        let mut wav = Cursor::new(Vec::new());
        {
            let spec = hound::WavSpec {
                channels: 2,
                sample_rate: crate::SAMPLE_RATE,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            };
            let mut writer = hound::WavWriter::new(&mut wav, spec).unwrap();
            for sample in [0.5_f32, 0.1, 0.1, 0.3] {
                writer.write_sample(sample).unwrap();
            }
            writer.finalize().unwrap();
        }
        let cabinet =
            IrImport::read("Stereo cab", IrKind::Cabinet, wav.get_ref().as_slice()).unwrap();
        library.append_ir(preset, 0, cabinet).unwrap();

        let mut signal = library.graph(preset, 0).unwrap().clone();
        for panned in [false, true] {
            if panned {
                let amp = signal.nodes.iter().find(|node| node.id == "amp").unwrap();
                for edge in signal.edges.iter_mut().filter(|edge| edge.to == amp.id) {
                    edge.to = "pan".into();
                }
                signal.edges.push(Edge {
                    from: "pan".into(),
                    to: amp.id.clone(),
                    from_port: 0,
                    to_port: 0,
                    gain: 1.0,
                });
                signal.nodes.push(
                    serde_json::from_value(serde_json::json!({
                        "id": "pan", "type": "mixer", "params": {"pan_0": 0.6},
                    }))
                    .unwrap(),
                );
            }

            let mut reference = Graph::new(&signal, &library).unwrap();
            let mut mono = Graph::new_mono_input(&signal, &library).unwrap();
            let model_counts = |graph: &Graph| {
                graph
                    .stages
                    .iter()
                    .filter_map(|stage| match &stage.effect {
                        Effect::Neural(nam) => Some(nam.model_count()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            };
            assert_eq!(model_counts(&reference), [2, 2]);
            assert_eq!(model_counts(&mono), [1, if panned { 2 } else { 1 }]);
            let mut stereo_output = false;
            let mut expected = [[0.0; 2]; BLOCK];
            let mut actual = [[0.0; 2]; BLOCK];
            for block in 0..32 {
                let input =
                    std::array::from_fn(|i| ((block * BLOCK + i) as f32 * 0.031).sin() * 0.2);
                reference.process(&input.map(|sample| [sample; 2]), &mut expected);
                assert_eq!(
                    crate::allocation_test::measure(|| mono.process_mono(&input, &mut actual)),
                    0
                );
                assert_eq!(actual, expected);
                stereo_output |= actual
                    .iter()
                    .any(|frame| (frame[0] - frame[1]).abs() > 1e-5);
            }
            assert!(stereo_output);
        }
    }

    #[test]
    fn cycles_are_rejected() {
        let library = Library::workspace();
        let mut graph = library.presets[0].graph.clone();
        graph.edges.push(crate::preset::Edge {
            from: "__output__".into(),
            to: "__input__".into(),
            from_port: 0,
            to_port: 0,
            gain: 1.0,
        });
        assert!(Graph::new(&graph, &library).is_err());
    }

    #[test]
    fn existing_ab_output_switches_still_select_an_output() {
        let library = Library::workspace();
        let mut signal = SignalGraph::chain([Node::new("switch", "ab_switch", "A/B Pedal", &[])]);
        signal.edges[1].gain = 0.25;
        let mut output_b = signal.edges[1].clone();
        output_b.from_port = 1;
        output_b.gain = 0.75;
        signal.edges.push(output_b);
        let input = [[0.5, -1.0]; BLOCK];
        let mut output = [[0.0; 2]; BLOCK];

        let mut graph = Graph::new(&signal, &library).unwrap();
        graph.process(&input, &mut output);
        assert_eq!(output, [[0.125, -0.25]; BLOCK]);

        signal.nodes[1].params.insert("output".into(), 1.0);
        let mut graph = Graph::new(&signal, &library).unwrap();
        graph.process(&input, &mut output);
        assert_eq!(output, [[0.375, -0.75]; BLOCK]);

        signal.nodes[1].enabled = false;
        let mut graph = Graph::new(&signal, &library).unwrap();
        graph.process(&input, &mut output);
        assert_eq!(output, [[0.125, -0.25]; BLOCK]);

        signal.edges[2].from_port = 2;
        assert!(Graph::new(&signal, &library).is_err());
        signal.edges[2].from_port = 1;
        signal.edges[0].to_port = 1;
        assert!(Graph::new(&signal, &library).is_err());
    }

    #[test]
    fn ab_pedal_selects_one_input_and_bypasses_through_a() {
        let library = Library::workspace();
        let mut signal = SignalGraph::chain([Node::new("switch", "ab_select", "A/B Pedal", &[])]);
        signal.edges[0].gain = 0.25;
        let mut input_b = signal.edges[0].clone();
        input_b.to_port = 1;
        input_b.gain = 0.75;
        signal.edges.push(input_b);
        let input = [[0.5, -1.0]; BLOCK];
        let mut output = [[0.0; 2]; BLOCK];

        let cases = [(false, true, 0.25), (true, true, 0.75), (true, false, 0.25)];
        for (select_b, enabled, gain) in cases {
            let selection = f32::from(u8::from(select_b));
            signal.nodes[1].params.insert("input".into(), selection);
            signal.nodes[1].enabled = enabled;
            let mut graph = Graph::new(&signal, &library).unwrap();
            graph.process(&input, &mut output);
            assert_eq!(output, [[0.5 * gain, -gain]; BLOCK]);
        }

        signal.edges[2].to_port = 2;
        assert!(Graph::new(&signal, &library).is_err());
        signal.edges[2].to_port = 1;
        signal.edges[1].from_port = 1;
        assert!(Graph::new(&signal, &library).is_err());
    }

    #[test]
    fn ab_input_prunes_the_unselected_branch_until_it_has_another_output_path() {
        let library = Library::workspace();
        let mut signal: SignalGraph = serde_json::from_value(serde_json::json!({
            "nodes":[
                {"id":"__input__","type":"input"},
                {"id":"shared","type":"gain"},
                {"id":"pitch","type":"pitch_shift","params":{"semitones":7}},
                {"id":"pedal","type":"ab_select"},
                {"id":"__output__","type":"output"}
            ],
            "edges":[
                {"from":"__input__","to":"shared"},
                {"from":"shared","to":"pedal"},
                {"from":"shared","to":"pitch"},
                {"from":"pitch","to":"pedal","toPort":1},
                {"from":"pedal","to":"__output__"}
            ]
        }))
        .unwrap();
        let mut graph = Graph::new(&signal, &library).unwrap();
        assert_eq!(graph.order, [0, 1, 3, 4]);
        assert_eq!(graph.latency_frames(), 0);
        let input = [[0.25, -0.5]; BLOCK];
        let mut output = [[0.0; 2]; BLOCK];
        graph.process(&input, &mut output);
        assert_eq!(output, input);

        signal.nodes[3].params.insert("input".into(), 1.0);
        let graph = Graph::new(&signal, &library).unwrap();
        assert_eq!(graph.order, [0, 1, 2, 3, 4]);
        assert_eq!(graph.latency_frames(), pitch_shift::LATENCY_FRAMES);

        signal.nodes[3].params.insert("input".into(), 0.0);
        let mut independent_route = signal.edges[4].clone();
        independent_route.from = "pitch".into();
        signal.edges.push(independent_route);
        let graph = Graph::new(&signal, &library).unwrap();
        assert_eq!(graph.order, [0, 1, 2, 3, 4]);
        assert_eq!(graph.latency_frames(), pitch_shift::LATENCY_FRAMES);

        signal.edges[2].from = "pedal".into();
        assert!(Graph::new(&signal, &library).is_err());
    }

    #[test]
    fn ab_output_prunes_an_unfed_branch_even_when_it_connects_to_the_output() {
        let library = Library::workspace();
        let mut signal: SignalGraph = serde_json::from_value(serde_json::json!({
            "nodes":[
                {"id":"__input__","type":"input"},
                {"id":"pedal","type":"ab_switch"},
                {"id":"pitch","type":"pitch_shift","params":{"semitones":7}},
                {"id":"__output__","type":"output"}
            ],
            "edges":[
                {"from":"__input__","to":"pedal"},
                {"from":"pedal","to":"__output__"},
                {"from":"pedal","to":"pitch","fromPort":1},
                {"from":"pitch","to":"__output__"}
            ]
        }))
        .unwrap();
        let graph = Graph::new(&signal, &library).unwrap();
        assert_eq!(graph.order, [0, 1, 3]);
        assert_eq!(graph.latency_frames(), 0);

        signal.nodes[1].params.insert("output".into(), 1.0);
        let graph = Graph::new(&signal, &library).unwrap();
        assert_eq!(graph.order, [0, 1, 2, 3]);
        assert_eq!(graph.latency_frames(), pitch_shift::LATENCY_FRAMES);
    }

    #[test]
    fn parallel_routes_obey_gains_pan_and_disabled_nodes() {
        let library = Library::workspace();
        let graph: SignalGraph = serde_json::from_value(serde_json::json!({
            "nodes":[
                {"id":"__output__","type":"output","params":{"gainDb":-6.0206}},
                {"id":"mix","type":"mixer","params":{"pan_0":-1,"pan_1":1}},
                {"id":"right","type":"gain","enabled":false,"params":{"gainDb":60}},
                {"id":"left","type":"gain","params":{"gainDb":6.0206}},
                {"id":"__input__","type":"input"}
            ],
            "edges":[
                {"from":"__input__","to":"left"},
                {"from":"__input__","to":"right","gain":0.25},
                {"from":"left","to":"mix"},
                {"from":"right","to":"mix","toPort":1},
                {"from":"mix","to":"__output__"}
            ]
        }))
        .unwrap();
        let mut graph = Graph::new(&graph, &library).unwrap();
        let mut output = [[0.0; 2]; BLOCK];
        graph.process(&[[1.0; 2]; BLOCK], &mut output);
        for frame in output {
            assert!((frame[0] - 1.0).abs() < 1e-5);
            assert!((frame[1] - 0.125).abs() < 1e-5);
        }
    }
}
