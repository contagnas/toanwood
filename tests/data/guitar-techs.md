# Electric DI and extended-chord recordings

Source: [Guitar-TECHS, Zenodo record 14963133, version v1](https://zenodo.org/records/14963133).
License: [Creative Commons Attribution 4.0 International](https://creativecommons.org/licenses/by/4.0/).
Credit: Hegel Emmanuel Pedroza Villalobos, Termeh Taheri, Wallace Abreu,
Ryan Corey, and Iran R. Roman (the creators listed in the source record).
No endorsement is implied.

Paper: Pedroza et al., *Guitar-TECHS: An Electric Guitar Dataset Covering
Techniques, Musical Excerpts, Chords and Scales Using a Diverse Array of
Hardware*, ICASSP 2025, DOI
[10.1109/ICASSP49660.2025.10887996](https://doi.org/10.1109/ICASSP49660.2025.10887996).
The authors' [project page](https://guitar-techs.github.io/) describes the
recording setup and grants CC BY 4.0 for all data.

## What is included

Only the original `audio/directinput` signals are used: ordinary guitar pickup
output captured through an interface, not synthesized notes, amplifier audio,
the egocentric/exocentric microphones, or the MIDI pickup's audio. MIDI comes
from a separate Fishman Triple Play Connect pickup and supplies note labels.

Player P1 uses an Ibanez PF300, bridge pickup, 0.011–0.050 strings; P2 uses an
EVH Wolfgang, neck pickup, 0.009–0.042 strings. Both use an Audient iD14, according
to the project page. P1 is the development subset; P2 is reserved for checking
cross-player/instrument generalization. No detector parameters were changed
while adding or evaluating this corpus, so the initial results are an
untuned baseline on both players, not evidence of subsequent improvement.

The selected source tracks are:

| Voicing group | Triads | Four-note chords |
| --- | --- | --- |
| Set1 | major, minor, diminished, augmented | dominant 7, major 7, minor 7, half-diminished |
| Set2 | major, minor, diminished, augmented | dominant 7, major 7, minor 7, half-diminished |
| Drop3 | none | dominant 7, major 7, minor 7, half-diminished |

These groups cover different strings and inversions. A single short clip does
not cover every inversion. Augmented triads have three equivalent roots, hence
only four distinct pitch-class sets per track, not twelve.

The archive has **444 two-second clips**: 223 for P1 and 221 for P2. There are
47 major, 48 minor, 48 diminished, 16 augmented, 71 dominant-7, 70 major-7,
72 minor-7 and 72 half-diminished clips. All twelve roots occur for every
quality across the selected groups. Four expected group/root combinations
have no qualifying stable MIDI span: P1 Set1 A-flat major, P2 Set1 F-sharp and
B major-seventh, and P2 Drop3 C-sharp dominant-seventh. This is a label/timing
selection limitation, not an exclusion based on detector performance.

Archive SHA-256:
`4374576c47fee4795ff5d95263f255887a0f45c1d8bfd12a1a2235af079ac0b0`.

## Deterministic selection and adaptation

`fetch_guitar_techs.py` verifies the original archives against the source's MD5s
and records their SHA-256s. Its standard-library MIDI reader merges tracks,
handles tempo changes and running status, and reconstructs active pitch-class
spans. No ToanWood detector output is used to select or label recordings.

For each track and each distinct pitch-class set matching the track's named
quality, take the **first** stable MIDI interval lasting at least 2.3 seconds.
Match the complete active pitch-class set, not a subset: missing/extra notes
cannot silently be assigned the intended chord. Root labels are obtained by
matching the MIDI pitch classes against the quality's interval definition;
they are not names inferred from the audio or from our recognizer.

Keep two seconds starting 150 ms inside that stable interval. This leaves at
least 150 ms at each boundary for the source's documented possible <=100 ms
audio/MIDI skew. This is a boundary guard, not an estimated timing correction
or a guarantee that the automatic MIDI transcription contains no errors.
Spans that are too short/incomplete are not replaced based on detector score;
the manifest records selected/expected coverage for every track.

Select source channel 0 (like the app's mono input selection), then convert to
12 kHz PCM16 with ffmpeg's swresample and no dithering. Do not sum stereo
channels or apply a downmix gain. No
normalization, denoising, effects, pitch shifting, or artificial chord mixing.
Original recordings and MIDI files are unchanged. The adapted WAVs and original
selected-track MIDI annotations are vendored in `guitar-techs.zip`.
Its `manifest.json` records source hashes, original archive member paths,
timing boundaries, MIDI note/pitch-class labels, adaptations, ffmpeg version,
and individual adapted-file hashes. The multi-gigabyte source archives are not
vendored, and no download/conversion runs during a build or test.

## Evaluation

Each clip independently resets the actual raw-input detector. The test
upsamples to 48 kHz and exercises the existing FIR decimator, pitch/chord
analysis, smoothing and rejection. It scores every analysis/display tick from
0.6 to 1.8 seconds (24 ticks per clip). Repeated labels between 10 Hz chord
updates are included; these are correlated display-frame counts, not
independent examples, onset/transition accuracy, or accuracy on whole tracks.
Low-level/silent ticks count as Unclear, never disappear from the denominator.

A supported chord is correct only when both root and quality match the source
MIDI label. A clip is correct only when correct ticks are a strict majority of
**all** its scored ticks, including Unclear. This is stricter than the acoustic
corpus's most-frequent-non-Unclear-label file metric; do not directly compare
the two file percentages.

Report major, minor, diminished, dominant 7, major 7 and minor 7 separately and
in the supported total. Half-diminished is outside the current vocabulary and
augmented root identity is ambiguous: neither is added to the supported
recognition denominator or credited as recognized for saying Unclear. Their
emissions/rejections are reported separately. Minor-seventh/sixth equivalent
names are displayed together by the app; the underlying minor-seventh root
and quality are used for scoring.

This corpus is still limited to two instruments/players, the selected pickup
settings, steady chords, and source MIDI quality. It does not establish
arbitrary live-device, bass, distorted-input, omitted-tone, ninth/eleventh,
or changing-chord accuracy.

## Initial results

No detector tuning or vocabulary changes were made for this corpus. Correct
display-frame fractions, with Unclear included in the denominator:

| Quality | P1 correct clips | P1 correct frames | P2 correct clips | P2 correct frames |
| --- | ---: | ---: | ---: | ---: |
| Major | 22/23 | 94.4% | 23/24 | 97.2% |
| Minor | 22/24 | 92.5% | 24/24 | 100.0% |
| Diminished | 24/24 | 98.8% | 24/24 | 98.3% |
| Dominant 7 | 35/36 | 98.1% | 34/35 | 96.1% |
| Major 7 | 32/36 | 88.8% | 30/34 | 87.5% |
| Minor 7 | 30/36 | 80.4% | 32/36 | 86.9% |
| Supported total | 165/179 | 91.6% | 167/177 | 93.5% |

P1 supported totals: 3933/4296 correct frames, 163 wrong (3.8%), 200 Unclear
(4.7%). P2: 3974/4248 correct, 172 wrong (4.0%), 102 Unclear (2.4%). Rounding
can make percentages sum to slightly more/less than 100%.

All 384 augmented frames are Unclear, consistent with ambiguous root identity.
Half-diminished frames are Unclear 763/864 times on P1 and 837/864 on P2; the
remaining 101 and 27 ticks emit other labels. These are **not** successful
half-diminished recognition, and are excluded from the supported total.

Errors include P1 Drop3 Dmaj7 becoming D, Fmaj7 becoming Am, and several Drop3
minor sevenths losing their seventh and becoming minor triads. P2 has similar
major/minor seventh reductions and a Set1 C7 example labelled Edim. This
identifies reproducible failures, but the test alone does not establish
whether each lost tone is caused by weak source audio, MIDI error, the spectral
front end or the classifier's rejection rules.

Exact per-quality counts and detector-source hashes are frozen in
`guitar-techs-baseline.json`. Normal tests preserve those counts per player and
quality with two percentage points of frame tolerance and at most one fewer
correct clip, while preventing increased false-label rates. These are
non-regression checks against the initial imperfect baseline, not assertions
that every recording is recognized. The original acoustic and synthetic
regressions remain in place. P2 has not been used to tune any detector settings.

## Reproduce

Normal Bazel tests are hermetic and offline. A detailed report is available:

```bash
bazel test //:engine_test --test_arg=electric_di_evaluation --test_arg=--ignored --test_arg=--nocapture --test_output=all --test_env=TOANWOOD_CHORD_EVAL_PLAYER=P1
bazel test //:engine_test --test_arg=electric_di_evaluation --test_arg=--ignored --test_arg=--nocapture --test_output=all --test_env=TOANWOOD_CHORD_EVAL_PLAYER=P2
```

Fixture maintenance only: download `P1_chords.zip` and `P2_chords.zip` from the
pinned source record into a scratch directory. They must have MD5s
`be9ef8bbdceb1912d565254e607a6d94` and
`eb6f74dd19162237189281688ad7ad2e`, respectively. Then:

```bash
python3 tests/data/fetch_guitar_techs.py --self-test
python3 tests/data/fetch_guitar_techs.py --source-dir /path/to/original-archives --ffmpeg /path/to/ffmpeg --output /tmp/guitar-techs.zip
```

The script refuses to overwrite an existing output. Python/ffmpeg are
maintenance tools, not app, build, or ordinary-test dependencies.
