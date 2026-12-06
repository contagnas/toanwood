# Audio test fixtures

`test-model.nam` is an original single-unit LSTM fixture with fixed weights
for testing NAM import and signal routing. It models no recorded gear.
IR tests generate their WAV impulses in memory.

The WaveNet and LSTM parity tests use the MIT-licensed reference captures
from the pinned nam-rs source. See [the WaveNet fixture](https://github.com/OpenSauce/nam-rs/blob/97fba1ea22dc19e68d408adf2abd72252af5e4d6/tests/fixtures/reference_standard.nam),
[the LSTM fixture](https://github.com/OpenSauce/nam-rs/blob/97fba1ea22dc19e68d408adf2abd72252af5e4d6/tests/fixtures/reference_lstm_standard.nam),
and [the upstream license](nam-rs-LICENSE).

`native-state.json` comes from the Rust server's state serializer. Rust checks
that it still matches the response, and the TypeScript test parses it with the
same schema the UI uses.

## Raw-input analysis recordings

- [Acoustic major/minor chords](guitar-chords.md): 48 labelled recordings,
  with separate development and reserved voicings.
- [Electric DI and extended chords](guitar-techs.md): 444 real recordings from
  two players/instruments, including dominant, major and minor sevenths,
  diminished, augmented and half-diminished chords. Unsupported/ambiguous types
  are reported separately. Exact initial counts are in `guitar-techs-baseline.json`.

Both archives are vendored CC BY 4.0 test data with source hashes and adaptation
details. Bazel reads the bundled archives during offline tests.
