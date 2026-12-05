//! Original electric DI audio; expectations come from source MIDI, not DSP.
//! See tests/data/guitar-techs.md for selection, licensing and scoring rules.
use super::*;
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Cursor, Read},
};

#[derive(Deserialize)]
struct Manifest {
    files: Vec<Clip>,
}

#[derive(Deserialize)]
struct Clip {
    name: String,
    player: String,
    quality: String,
    roots: Vec<usize>,
    pitch_classes: Vec<usize>,
    score_start: f64,
    score_end: f64,
    start_seconds: f64,
    stable_start: f64,
    stable_end: f64,
    sha256: String,
}

#[derive(Default, Debug, Deserialize, serde::Serialize)]
struct Score {
    files: usize,
    correct_files: usize,
    frames: usize,
    correct: usize,
    wrong: usize,
    unclear: usize,
}

impl Score {
    fn add(&mut self, other: &Self) {
        self.files += other.files;
        self.correct_files += other.correct_files;
        self.frames += other.frames;
        self.correct += other.correct;
        self.wrong += other.wrong;
        self.unclear += other.unclear;
    }
}

// Augmented triads have three indistinguishable roots; a short pitch-class
// frame cannot decide the intended name. Half-diminished is outside the current
// vocabulary. Report both separately, never count their rejection as recognition.
fn quality(label: &str) -> Option<Quality> {
    match label {
        "major" => Some(Quality::Major),
        "minor" => Some(Quality::Minor),
        "diminished" => Some(Quality::Diminished),
        "dominant-seventh" => Some(Quality::Seventh),
        "major-seventh" => Some(Quality::MajorSeventh),
        "minor-seventh" => Some(Quality::MinorSeventh),
        "augmented" | "half-diminished" => None,
        _ => panic!("unknown source chord quality {label}"),
    }
}

fn evaluate(player: &str, verbose: bool) -> BTreeMap<String, Score> {
    let mut archive = zip::ZipArchive::new(Cursor::new(include_bytes!(
        "../../tests/data/guitar-techs.zip"
    )))
    .unwrap();
    let manifest: Manifest =
        serde_json::from_reader(archive.by_name("manifest.json").unwrap()).unwrap();
    let mut detector = Detector::new();
    let mut scores: BTreeMap<String, Score> = BTreeMap::new();
    for clip in manifest.files.into_iter().filter(|c| c.player == player) {
        let expected = quality(&clip.quality);
        let mut bytes = Vec::new();
        archive
            .by_name(&clip.name)
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        let (rate, frames) = crate::wav::decode(&bytes).unwrap();
        assert_eq!(rate, RATE as u32);
        assert_eq!(frames.len(), RATE * 2);
        let frames = crate::wav::resample(&frames, rate, SAMPLE_RATE);
        let start = (clip.score_start * f64::from(SAMPLE_RATE)).round() as usize;
        let end = (clip.score_end * f64::from(SAMPLE_RATE)).round() as usize;
        detector.reset();
        let mut counts = BTreeMap::new();
        let mut score = Score {
            files: 1,
            ..Score::default()
        };
        for (i, frame) in frames.into_iter().enumerate() {
            detector.push(frame[0]);
            if !detector.ready() {
                continue;
            }
            let reading = detector.analyse(440.0);
            if !(start..end).contains(&i) {
                continue;
            }
            score.frames += 1;
            // Include low-level/silent frames as Unclear, not missing data.
            if let Some(chord) = reading.chord {
                *counts.entry(chord.name()).or_insert(0) += 1;
                if Some(chord.quality) == expected && clip.roots.contains(&chord.root) {
                    score.correct += 1;
                } else {
                    score.wrong += 1;
                }
            } else {
                score.unclear += 1;
            }
        }
        assert_eq!(score.frames, 24, "{}", clip.name);
        // A file is correct only if the right label accounts for >half of ALL
        // scored ticks, including Unclear. Sparse lucky emissions do not pass.
        score.correct_files = usize::from(score.correct * 2 > score.frames);
        if verbose {
            eprintln!(
                "{} roots {:?} classes {:?}: {} correct / {} wrong / {} unclear; {counts:?}",
                clip.name,
                clip.roots,
                clip.pitch_classes,
                score.correct,
                score.wrong,
                score.unclear,
            );
        }
        scores.entry(clip.quality).or_default().add(&score);
    }
    for (label, score) in &scores {
        eprintln!(
            "{player} {label}: {}",
            serde_json::to_string(score).unwrap()
        );
    }
    let mut supported = Score::default();
    for (label, score) in &scores {
        if quality(label).is_some() {
            supported.add(score);
        }
    }
    eprintln!(
        "{player} supported total: {}",
        serde_json::to_string(&supported).unwrap()
    );
    assert_eq!(scores.len(), 8);
    scores
}

#[test]
fn electric_di_fixture_labels_and_player_split_are_consistent() {
    let mut archive = zip::ZipArchive::new(Cursor::new(include_bytes!(
        "../../tests/data/guitar-techs.zip"
    )))
    .unwrap();
    let manifest: Manifest =
        serde_json::from_reader(archive.by_name("manifest.json").unwrap()).unwrap();
    let mut names = BTreeSet::new();
    let mut hashes = BTreeSet::new();
    let mut players: BTreeMap<String, BTreeMap<String, BTreeSet<usize>>> = BTreeMap::new();
    assert_eq!(manifest.files.len(), 444);
    for clip in manifest.files {
        assert!(names.insert(clip.name.clone()), "duplicate {}", clip.name);
        assert!(hashes.insert(clip.sha256), "duplicate audio {}", clip.name);
        assert!(clip.name.starts_with(&format!("{}/", clip.player)));
        assert!(matches!(clip.player.as_str(), "P1" | "P2"));
        assert!(!clip.roots.is_empty());
        assert_eq!(clip.score_start, 0.6);
        assert_eq!(clip.score_end, 1.8);
        assert!((clip.start_seconds - clip.stable_start - 0.15).abs() < 1e-8);
        assert!(clip.stable_end - clip.start_seconds >= 2.15 - 1e-8);
        let intervals = match clip.quality.as_str() {
            "half-diminished" => &[0, 3, 6, 10][..],
            "augmented" => Quality::Augmented.intervals(),
            label => quality(label).unwrap().intervals(),
        };
        for &root in &clip.roots {
            assert!(root < 12);
            let mut classes: Vec<_> = intervals.iter().map(|step| (root + step) % 12).collect();
            classes.sort_unstable();
            assert_eq!(classes, clip.pitch_classes, "{}", clip.name);
        }
        players
            .entry(clip.player)
            .or_default()
            .entry(clip.quality)
            .or_default()
            .extend(clip.roots);
        assert!(archive.by_name(&clip.name).is_ok());
    }
    assert_eq!(players.len(), 2);
    for qualities in players.values() {
        assert_eq!(qualities.len(), 8);
        for roots in qualities.values() {
            assert_eq!(
                roots.len(),
                12,
                "all roots across the selected voicing groups"
            );
        }
    }
}

fn regression(player: &str) {
    #[derive(Deserialize)]
    struct Baseline {
        players: BTreeMap<String, BTreeMap<String, Score>>,
    }
    let baseline: Baseline =
        serde_json::from_str(include_str!("../../tests/data/guitar-techs-baseline.json")).unwrap();
    let actual = evaluate(player, false);
    let expected = &baseline.players[player];
    assert_eq!(
        actual.keys().collect::<Vec<_>>(),
        expected.keys().collect::<Vec<_>>()
    );
    for (label, score) in actual {
        let reference = &expected[&label];
        assert_eq!(score.files, reference.files);
        assert_eq!(score.frames, reference.frames);
        assert_eq!(score.correct + score.wrong + score.unclear, score.frames);
        // Preserve the captured baseline, not a claim of perfect recognition.
        // Two percentage points allow small cross-platform numerical changes;
        // per-quality checks stop good triads masking broken seventh chords.
        let tolerance = (score.frames * 2).div_ceil(100);
        assert!(
            score.correct + tolerance >= reference.correct,
            "{player} {label} lost correct coverage: {score:?}"
        );
        assert!(
            score.wrong <= reference.wrong + tolerance,
            "{player} {label} gained false labels: {score:?}"
        );
        assert!(
            score.correct_files + 1 >= reference.correct_files,
            "{player} {label} lost correctly recognized clips: {score:?}"
        );
    }
}

#[test]
fn electric_di_development_chords_preserve_the_baseline() {
    regression("P1");
}

#[test]
fn electric_di_reserved_player_preserves_the_baseline() {
    regression("P2");
}

#[test]
#[ignore = "manual detailed electric DI baseline, including unsupported chords"]
fn electric_di_evaluation() {
    let player = std::env::var("TOANWOOD_CHORD_EVAL_PLAYER").unwrap_or_else(|_| "P1".into());
    evaluate(&player, true);
}
