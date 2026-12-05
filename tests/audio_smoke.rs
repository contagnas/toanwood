//! Opt-in device test. Output is muted before either callback can run.
use std::{
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};
use toanwood::{
    audio::{Config, Controls, Player},
    graph::Graph,
    preset::Library,
};

#[test]
fn live_input_search_measures_and_cancels_without_output() {
    use toanwood::audio::scan::{Event, Search};
    for cancel_while_listening in [false, true] {
        let search = Search::start().unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut measured = false;
        let mut listening = false;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let event = search
                .events
                .recv_timeout(remaining)
                .expect("input search timed out");
            match event {
                Event::Opening(name) => println!("Opening: {name}"),
                Event::Listening { devices } => {
                    assert!(devices > 0);
                    listening = true;
                    println!("Listening to {devices} devices together");
                    if cancel_while_listening {
                        search.cancel();
                    }
                }
                Event::Warning(error) => println!("Unavailable: {error}"),
                Event::Measured(report) => {
                    if let Some(error) = report.error {
                        println!("{}: {error}", report.device.name);
                    } else {
                        assert_eq!(report.levels.len(), report.channels);
                        assert!(report.channels > 0);
                        assert!(
                            report
                                .levels
                                .iter()
                                .all(|l| l.rms.is_finite() && l.peak.is_finite())
                        );
                        println!(
                            "Measured {} channels on {}",
                            report.channels, report.device.name
                        );
                        measured = true;
                    }
                }
                Event::Finished { cancelled } => {
                    assert!(listening, "no input streams were opened");
                    assert_eq!(cancelled, cancel_while_listening);
                    if !cancel_while_listening {
                        assert!(measured, "no input device supplied samples");
                    }
                    break;
                }
            }
        }
    }
}

#[test]
fn live_capture_and_playback_start_process_and_stop() {
    let library = Library::factory().unwrap();
    let preset = &library.presets[library.find("Crunch").unwrap()];
    let signal = preset
        .scenes
        .first()
        .map(|s| &s.graph)
        .unwrap_or(&preset.graph);
    let graph = Graph::new(signal, &library).unwrap();
    let env = |name: &str, default: &str| std::env::var(name).unwrap_or_else(|_| default.into());
    let config = Config {
        backend: env("TOANWOOD_TEST_BACKEND", "default"),
        input: env("TOANWOOD_TEST_INPUT", "default"),
        output: env("TOANWOOD_TEST_OUTPUT", "default"),
        input_channels: env("TOANWOOD_TEST_INPUT_CHANNELS", "2").parse().unwrap(),
        output_channels: env("TOANWOOD_TEST_OUTPUT_CHANNELS", "2").parse().unwrap(),
        ..Config::default()
    };
    let controls = Arc::new(Controls::default());
    controls.set_output(-12.0);
    controls.mute.store(true, Ordering::Relaxed);
    let mut player = Player::start_with_controls(config, graph, controls).unwrap();
    let seconds: u64 = env("TOANWOOD_TEST_SECONDS", "3").parse().unwrap();
    assert!((1..=30).contains(&seconds));
    std::thread::sleep(Duration::from_secs(seconds));
    let meters = player.meters.snapshot();
    assert!(!meters.stopped, "stream stopped unexpectedly");
    assert!(meters.blocks > 0, "no DSP blocks processed");
    assert!(meters.input_peak.is_finite());
    assert_eq!(meters.output_peak, 0.0, "muted stream must remain silent");
    println!(
        "{} blocks, {} XRuns, {:.1}% DSP CPU, {}/{} input/output callback frames, max output callback {} us, queues {:.1} ms",
        meters.blocks,
        meters.xruns,
        meters.cpu_percent,
        meters.input_buffer,
        meters.output_buffer,
        meters.callback_peak_us,
        meters.queued_frames as f32 / 48.0
    );
    println!(
        "XRun events: {} backend, {} capture drops, {} playback drops, {} output underruns",
        meters.backend_xruns, meters.capture_drops, meters.playback_drops, meters.underruns
    );
    player.stop().unwrap();
    assert!(player.meters.snapshot().stopped);
}
