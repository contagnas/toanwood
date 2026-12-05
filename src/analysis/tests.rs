use super::*;

fn tone(midi: f32, reference: f32, index: usize, rate: usize) -> f32 {
    let hz = reference * 2.0_f32.powf((midi - 69.0) / 12.0);
    let phase = std::f32::consts::TAU * hz * index as f32 / rate as f32;
    // Independent time-domain string model, not the recognizer's dictionary.
    (1..=8)
        .filter(|&h| hz * (h as f32) < rate as f32 * 0.45)
        .map(|h| (phase * h as f32 + h as f32 * 0.17).sin() / (h as f32).powf(1.3))
        .sum::<f32>()
        * 0.1
}

#[test]
fn tuner_tracks_guitar_strings_and_alternate_reference() {
    let mut yin = pitch::Yin::new();
    for reference in [432.0, 440.0, 442.0] {
        for midi in [35, 36, 40, 45, 50, 55, 59, 64, 76, 88] {
            for cents in [-23.0, 0.0, 31.0] {
                let input: [f32; PITCH_WINDOW] =
                    std::array::from_fn(|i| tone(midi as f32 + cents / 100.0, reference, i, RATE));
                let result = yin.detect(&input, reference).expect("periodic guitar note");
                assert_eq!(result.midi, midi, "{result:?}");
                assert!(
                    (result.cents - cents).abs() < 6.0,
                    "midi {midi}, reference {reference}, cents {cents}: {result:?}"
                );
            }
        }
    }
}

#[test]
fn tuner_rejects_silence_dc_and_unpitched_noise() {
    let mut yin = pitch::Yin::new();
    assert!(yin.detect(&[0.0; PITCH_WINDOW], 440.0).is_none());
    assert!(yin.detect(&[0.3; PITCH_WINDOW], 440.0).is_none());
    let mut seed = 42_u32;
    let noise: [f32; PITCH_WINDOW] = std::array::from_fn(|_| {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        seed as f32 / u32::MAX as f32 - 0.5
    });
    assert!(yin.detect(&noise, 440.0).is_none());
}

#[test]
fn chord_recognizes_independent_harmonic_guitar_voicings() {
    use Quality::*;
    let cases: &[(&[usize], usize, Quality)] = &[
        (&[40, 47, 52, 56, 59, 64], 4, Major),
        (&[45, 52, 57, 61, 64], 9, Major),
        (&[50, 57, 62, 66], 2, Major),
        (&[43, 47, 50, 55, 59, 67], 7, Major),
        (&[48, 52, 55, 60, 64], 0, Major),
        (&[45, 52, 57, 60, 64], 9, Minor),
        (&[40, 47, 52, 55, 59, 64], 4, Minor),
        (&[50, 57, 62, 65], 2, Minor),
        (&[41, 48, 53, 57, 60, 65], 5, Major),
        (&[47, 54, 59, 62, 66], 11, Minor),
        (&[47, 51, 57, 59, 66], 11, Seventh),
        (&[50, 57, 60, 66], 2, Seventh),
        (&[45, 52, 55, 61, 64], 9, Seventh),
        (&[43, 47, 50, 55, 59, 65], 7, Seventh),
        (&[48, 52, 55, 59, 64], 0, MajorSeventh),
        (&[45, 52, 55, 60, 64], 9, MinorSeventh),
        (&[40, 47, 52], 4, Power),
    ];
    let mut recognizer = chord::Recognizer::new();
    for &(notes, root, quality) in cases {
        for transpose in -5..=6 {
            let input = std::array::from_fn(|i| {
                notes
                    .iter()
                    .enumerate()
                    .map(|(string, &midi)| {
                        tone(
                            (midi as i32 + transpose) as f32,
                            440.0,
                            i + string * 127,
                            RATE,
                        )
                    })
                    .sum::<f32>()
                    / notes.len() as f32
            });
            recognizer.reset();
            assert!(
                recognizer.detect(&input, 440.0).0.is_none(),
                "must first stabilize"
            );
            let (actual, chroma) = recognizer.detect(&input, 440.0);
            assert_eq!(
                actual.map(|c| (c.root, c.quality)),
                Some(((root as i32 + transpose).rem_euclid(12) as usize, quality)),
                "notes {notes:?}, transpose {transpose}, chroma {chroma:.2?}"
            );
        }
    }
}

#[test]
fn single_notes_do_not_turn_their_harmonics_into_chords() {
    let mut recognizer = chord::Recognizer::new();
    for midi in [35, 40, 45, 50, 55, 59, 64, 76] {
        let input = std::array::from_fn(|i| tone(midi as f32, 440.0, i, RATE));
        recognizer.reset();
        recognizer.detect(&input, 440.0);
        let (result, chroma) = recognizer.detect(&input, 440.0);
        assert!(result.is_none(), "{midi}: {result:?}, {chroma:.2?}");
    }
}

#[test]
fn raw_48khz_signal_is_decimated_and_tuned() {
    let mut detector = Detector::new();
    for i in 0..SAMPLE_RATE as usize / 2 {
        detector.push(tone(45.17, 440.0, i, SAMPLE_RATE as usize));
    }
    assert!(detector.ready());
    let result = detector.analyse(440.0);
    let pitch = result.pitch.expect("raw A2");
    assert_eq!(pitch.midi, 45);
    assert!((pitch.cents - 17.0).abs() < 2.0);
    assert!(result.signal);
    assert!(result.chord.is_none());
    detector.reset();
    assert!(!detector.ready());
    for _ in 0..WINDOW * 4 {
        detector.push(0.0);
    }
    let result = detector.analyse(440.0);
    assert!(!result.signal && result.pitch.is_none() && result.chord.is_none());
}

#[test]
fn raw_chord_pipeline_honors_a4_and_clears_on_silence() {
    for reference in [432.0, 440.0, 442.0] {
        let mut detector = Detector::new();
        let notes = [48, 52, 55, 60, 64]; // C major, multiple string octaves.
        let mut index = 0;
        for frames in [WINDOW * 4, CHORD_HOP * 4] {
            for _ in 0..frames {
                let raw = notes
                    .iter()
                    .enumerate()
                    .map(|(string, &midi)| {
                        tone(
                            midi as f32,
                            reference,
                            index + string * 127,
                            SAMPLE_RATE as usize,
                        )
                    })
                    .sum::<f32>()
                    / notes.len() as f32;
                detector.push(raw);
                index += 1;
            }
            detector.analyse(reference);
        }
        let result = detector.reading;
        let chord = result
            .chord
            .unwrap_or_else(|| panic!("C major at A4={reference}, chroma {:?}", result.chroma));
        assert_eq!((chord.root, chord.quality), (0, Quality::Major));
        assert!(result.pitch.is_none(), "do not tune a polyphonic chord");
        for _ in 0..WINDOW * 4 {
            detector.push(0.0);
        }
        let result = detector.analyse(reference);
        assert!(result.chord.is_none() && result.pitch.is_none() && !result.signal);
        assert_eq!(result.chroma, [0.0; 12]);
    }
}

#[test]
fn unpitched_noise_does_not_produce_a_chord() {
    let mut recognizer = chord::Recognizer::new();
    for mut seed in 1..=10_u32 {
        let input = std::array::from_fn(|_| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            seed as f32 / u32::MAX as f32 - 0.5
        });
        recognizer.reset();
        recognizer.detect(&input, 440.0);
        let (chord, _) = recognizer.detect(&input, 440.0);
        assert!(chord.is_none());
    }
}

#[test]
fn readings_are_nonblocking_optional_and_expire() {
    let state = State::default();
    state.set_enabled(true);
    *state.latest.lock().unwrap() = Some((
        Instant::now(),
        state.generation.load(Ordering::Acquire),
        Reading::default(),
    ));
    assert!(state.reading().is_some());
    let guard = state.latest.lock().unwrap();
    assert!(state.reading().is_none());
    drop(guard);
    *state.latest.lock().unwrap() = Some((
        Instant::now() - MAX_AGE - Duration::from_millis(1),
        state.generation.load(Ordering::Acquire),
        Reading::default(),
    ));
    assert!(state.reading().is_none());
    state.set_enabled(false);
    assert!(state.reading().is_none());
    state
        .reference_hz
        .store(f32::NAN.to_bits(), Ordering::Relaxed);
    assert_eq!(state.reference(), 440.0);
}

#[test]
#[ignore = "manual CPU measurement, not a timing-sensitive correctness test"]
fn analysis_work_cost() {
    let input: Vec<f32> = (0..SAMPLE_RATE as usize)
        .map(|i| tone(45.0, 440.0, i, SAMPLE_RATE as usize))
        .collect();
    let started = Instant::now();
    let mut detector = Detector::new();
    let startup = started.elapsed();
    let started = Instant::now();
    let mut passes = 0;
    for i in 0..SAMPLE_RATE as usize * 3 {
        detector.push(input[i % input.len()]);
        if detector.ready() {
            detector.analyse(440.0);
            passes += 1;
        }
    }
    eprintln!(
        "Startup {startup:?}, 3 seconds of input + analysis in {:?}, {passes} passes",
        started.elapsed()
    );
}

#[test]
fn rapid_disable_enable_cannot_resurrect_old_readings_or_partial_packets() {
    let state = Arc::new(State::default());
    state.set_enabled(true);
    *state.latest.lock().unwrap() = Some((
        Instant::now(),
        state.generation.load(Ordering::Acquire),
        Reading::default(),
    ));
    let (mut tap, mut receive) = test_tap(Arc::clone(&state), 4);
    assert!(tap.begin());
    for _ in 0..BLOCK / 2 {
        tap.push(0.8);
    }
    state.set_enabled(false);
    state.set_enabled(true);
    assert!(state.reading().is_none());
    assert!(tap.begin());
    for _ in 0..BLOCK {
        tap.push(0.2);
    }
    assert_eq!(receive().unwrap(), [0.2; BLOCK]);
    assert!(receive().is_none());
}

#[test]
fn analysis_worker_listens_and_joins_without_an_audio_device() {
    let state = Arc::new(State::default());
    state.set_enabled(true);
    let (mut tap, worker) = start(Arc::clone(&state)).unwrap();
    let mut position = 0;
    let deadline = Instant::now() + Duration::from_secs(4);
    let result = loop {
        assert!(Instant::now() < deadline, "worker produced no pitch");
        assert!(tap.begin());
        for _ in 0..BLOCK * 8 {
            tap.push(tone(40.0, 440.0, position, SAMPLE_RATE as usize));
            position += 1;
        }
        thread::sleep(Duration::from_millis(10));
        if let Some(pitch) = state.reading().and_then(|r| r.pitch) {
            break pitch;
        }
    };
    assert_eq!(result.midi, 40);
    state.set_enabled(false);
    assert!(state.reading().is_none());
    drop(worker);
    assert!(!state.running());
    assert!(state.latest.lock().unwrap().is_none());
    assert_eq!(state.dropped_packets.load(Ordering::Relaxed), 0);
}
