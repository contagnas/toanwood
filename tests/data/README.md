# Audio test fixtures

`test-model.nam` is an original single-unit LSTM fixture with fixed weights
for testing NAM import and signal routing. It models no recorded gear.
IR tests generate their WAV impulses in memory.

## Raw-input analysis recordings

- [Acoustic major/minor chords](guitar-chords.md): 48 labelled recordings,
  with separate development and reserved voicings.
- [Electric DI and extended chords](guitar-techs.md): 444 real recordings from
  two players/instruments, including dominant, major and minor sevenths,
  diminished, augmented and half-diminished chords. Unsupported/ambiguous types
  are reported separately. Exact initial counts are in `guitar-techs-baseline.json`.

Both archives are vendored CC BY 4.0 test data with source hashes and adaptation
details. Ordinary Bazel builds/tests need no network, Python or ffmpeg for them.
