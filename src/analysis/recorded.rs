//! Offline recordings with source labels, provenance and hashes in the archive.
use super::*;
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    io::{Cursor, Read},
};

#[derive(Deserialize)]
struct Manifest {
    files: Vec<Clip>,
}
#[derive(Deserialize)]
struct Clip {
    name: String,
    root: usize,
    quality: String,
    split: String,
}

#[derive(Default, serde::Serialize)]
struct Score {
    files: usize,
    correct_files: usize,
    frames: usize,
    correct: usize,
    wrong: usize,
    unclear: usize,
}

fn evaluate(split: &str) -> Score {
    let mut archive = zip::ZipArchive::new(Cursor::new(include_bytes!(
        "../../tests/data/guitar-chords.zip"
    )))
    .unwrap();
    let manifest: Manifest =
        serde_json::from_reader(archive.by_name("manifest.json").unwrap()).unwrap();
    let mut score = Score::default();
    for clip in manifest
        .files
        .into_iter()
        .filter(|clip| clip.split == split)
    {
        let mut bytes = Vec::new();
        archive
            .by_name(&clip.name)
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        let (rate, frames) = crate::wav::decode(&bytes).unwrap();
        let frames = crate::wav::resample(&frames, rate, SAMPLE_RATE);
        let expected = if clip.quality == "major" {
            Quality::Major
        } else {
            Quality::Minor
        };
        let mut detector = Detector::new();
        let mut counts = BTreeMap::new();
        let (mut correct, mut wrong, mut unclear) = (0, 0, 0);
        let mut diagnostic = None;
        for (i, frame) in frames.into_iter().enumerate() {
            detector.push(frame[0]);
            if !detector.ready() {
                continue;
            }
            let reading = detector.analyse(440.0);
            // Same interval for every recording: avoid the documented ~1s
            // leading silence and initial strum; include the decay/restrums.
            if i < SAMPLE_RATE as usize * 3 / 2
                || i >= SAMPLE_RATE as usize * 9 / 2
                || !reading.signal
            {
                continue;
            }
            if diagnostic.is_none() {
                diagnostic = Some(reading.chroma);
            }
            if let Some(chord) = reading.chord {
                *counts.entry(chord.name()).or_insert(0) += 1;
                if chord.root == clip.root && chord.quality == expected {
                    correct += 1;
                } else {
                    wrong += 1;
                }
            } else {
                unclear += 1;
            }
        }
        let expected_name = Chord {
            root: clip.root,
            quality: expected,
            similarity: 1.0,
        }
        .name();
        let winner = counts
            .iter()
            .max_by_key(|(_, count)| *count)
            .map(|(name, _)| name);
        score.files += 1;
        score.correct_files += usize::from(winner == Some(&expected_name));
        score.frames += correct + wrong + unclear;
        score.correct += correct;
        score.wrong += wrong;
        score.unclear += unclear;
        eprintln!(
            "{} expected {expected_name}: {correct} correct / {wrong} wrong / {unclear} unclear; labels {counts:?}",
            clip.name
        );
        if std::env::var_os("TOANWOOD_ANALYSIS_TRACE").is_some() {
            eprintln!("chroma {:.2?}", diagnostic.unwrap_or_default());
        }
    }
    eprintln!("{split}: {}", serde_json::to_string(&score).unwrap());
    assert_eq!(score.files, 24);
    score
}

#[test]
fn recorded_development_chords_remain_recognizable() {
    let score = evaluate("development");
    assert!(score.correct_files >= 20);
    assert!(score.correct * 100 >= score.frames * 75);
    assert!(score.wrong * 100 <= score.frames * 12);
}

#[test]
fn recorded_held_out_voicings_remain_recognizable() {
    let score = evaluate("held-out");
    assert!(score.correct_files >= 22);
    assert!(score.correct * 100 >= score.frames * 80);
    assert!(score.wrong * 100 <= score.frames * 10);
}

#[test]
#[ignore = "manual detailed recording evaluation"]
fn recorded_guitar_evaluation() {
    let split = std::env::var("TOANWOOD_CHORD_EVAL_SPLIT").unwrap_or_else(|_| "development".into());
    evaluate(&split);
}

#[test]
#[ignore = "manual independent FFT diagnosis of recording fundamentals"]
fn inspect_recorded_spectrum() {
    let mut archive = zip::ZipArchive::new(Cursor::new(include_bytes!(
        "../../tests/data/guitar-chords.zip"
    )))
    .unwrap();
    for name in [
        "development/00-minor.wav",
        "development/02-major.wav",
        "development/04-major.wav",
        "development/07-major.wav",
    ] {
        let mut bytes = Vec::new();
        archive
            .by_name(name)
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        let (_, frames) = crate::wav::decode(&bytes).unwrap();
        let mut work = vec![rustfft::num_complex::Complex32::default(); WINDOW * 4];
        for i in 0..WINDOW {
            work[i].re = frames[RATE * 2 + i][0]
                * (0.54 - 0.46 * (std::f32::consts::TAU * i as f32 / (WINDOW - 1) as f32).cos());
        }
        rustfft::FftPlanner::new()
            .plan_fft_forward(work.len())
            .process(&mut work);
        let mut peaks: Vec<_> = (80..2000)
            .filter(|&i| work[i].norm() > work[i - 1].norm() && work[i].norm() > work[i + 1].norm())
            .map(|i| {
                let hz = i as f32 * RATE as f32 / work.len() as f32;
                let midi = 69.0 + 12.0 * (hz / 440.0).log2();
                (
                    note_name(midi.round() as i32),
                    hz,
                    100.0 * (midi - midi.round()),
                    work[i].norm(),
                )
            })
            .collect();
        peaks.sort_by(|a, b| b.3.total_cmp(&a.3));
        peaks.truncate(24);
        eprintln!("{name}: {peaks:.1?}");
    }
}
