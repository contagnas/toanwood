# Recorded-guitar chord regressions

Source: [Isolated Guitar Chords Dataset, distributed by rodriler on Hugging Face](https://huggingface.co/datasets/rodriler/isolated-guitar-chords).
Revision: `07371b25b9cdd830638c4ffd5ed8b8a150d7f696`.
License: [Creative Commons Attribution 4.0 International](https://creativecommons.org/licenses/by/4.0/).
Credit: the Isolated Guitar Chords Dataset project and its publisher, rodriler.
The published dataset card does not identify an individual author (its citation
template contains placeholders); no individual attribution is invented here.
No endorsement is implied.

The source card describes recordings of a Fender FA-15 acoustic guitar, one
player, and a room with minor ambient noise. It assigns major/minor chord
labels by directory and describes different fingerings and strum patterns.
These are the source labels, not labels inferred by ToanWood.

`guitar-chords.zip` contains 48 adapted clips: the first and fourth WAVs in
lexicographic order in each of the source Test split's 24 chord directories.
The first clips were used for development; the fourth clips were reserved to
check the completed changes on different fingerings/strums. This is a local
development/held-out distinction, not the dataset author's Train/Test split.
No clip was removed based on detector performance.

Adaptation: retain the first up to 5 seconds, convert to mono 12 kHz PCM16 using
ffmpeg 9.0.2's swresample with no dithering. No gain normalization, pitch shifting,
denoising, effects or model-generated audio. The archive's `manifest.json`
records each source URL, source SHA-256, adapted SHA-256, class and duration.
Archive SHA-256: `82ce9c9ae638210e66d764691d8255fccd41b724f46b74b2bf64a3350bdbbce4`.

## Evaluation

The tests upsample the clips to 48 kHz and use the actual raw-input Detector,
including its FIR decimator, YIN, chord windows, rejection and smoothing.
They need no audio device, network, effects graph or external program.

Every clip uses the same evaluation interval, 1.5–4.5 seconds, to avoid the
source's documented approximately one-second leading silence and initial
strum. Every signal-bearing pitch-analysis refresh in that interval is scored:
60 per clip, including repeats between chord updates. Thus these are display
frame fractions, not independent observations or onset/transition accuracy.
Incorrect quality (e.g. Cmaj7 for C, or E5 for E) counts as wrong. **Unclear**
counts separately, not as correct. File correctness means the most frequently
emitted non-Unclear label matches the source class; frame coverage is reported
alongside it so sparse emissions cannot masquerade as high recognition accuracy.

| Version / subset | Correct file labels | Correct frames | Wrong frames | Unclear frames |
| --- | ---: | ---: | ---: | ---: |
| Before fixes, development | 10/24 | 219/1440 (15.2%) | 167/1440 (11.6%) | 1054/1440 (73.2%) |
| Updated, development | 21/24 | 1192/1440 (82.8%) | 134/1440 (9.3%) | 114/1440 (7.9%) |
| Updated, held-out voicings | 23/24 | 1240/1440 (86.1%) | 76/1440 (5.3%) | 124/1440 (8.6%) |

Remaining failures include very weak thirds (sometimes classified as power
chords), a development G recording still sometimes labeled Gmaj7, and the
held-out A-flat major recording losing its third during the decay. This small
single-instrument corpus does not establish electric-DI, bass, seventh-chord,
live-device, arbitrary-voicing or cross-player accuracy. Synthetic regressions
still check actual seventh chords and all-key voicings so reducing false
extensions does not simply disable that vocabulary. The before-fix numbers
are a captured baseline, not a second baseline implementation kept in the app.

## Reproduce

Both subsets are normal offline regressions in `bazel test //...`. Detailed
reports and an independent FFT diagnostic are available explicitly:

```bash
bazel test //:engine_test --test_arg=recorded_guitar_evaluation --test_arg=--ignored --test_arg=--nocapture --test_output=all
bazel test //:engine_test --test_arg=recorded_guitar_evaluation --test_arg=--ignored --test_arg=--nocapture --test_env=TOANWOOD_CHORD_EVAL_SPLIT=held-out --test_output=all
bazel test //:engine_test --test_arg=inspect_recorded_spectrum --test_arg=--ignored --test_arg=--nocapture --test_output=all
```

For fixture maintenance only, `python3 tests/data/fetch_guitar_chords.py
--ffmpeg /path/to/ffmpeg --output /tmp/guitar-chords.zip` fetches the pinned
sources and regenerates the archive. It refuses to overwrite an existing file.
This script is never run by Bazel. The vendored archive keeps builds/tests
hermetic and offline; ffmpeg/Python are not runtime or build dependencies.
