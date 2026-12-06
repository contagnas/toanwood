# Attribution and third-party notices

ToanWood is licensed under MIT. See LICENSE.

The TONE3000 catalog uses the official TONE3000 logo from its API brand assets.
Tones downloaded through the catalog retain the licenses assigned by their
creators. https://www.tone3000.com/api#design-requirements

## Runtime dependencies

Pinned versions and source checksums are in `third_party/rust/Cargo.lock` and
`web/pnpm-lock.yaml`.
Dependencies retain their upstream licenses:

| Component | License | Use |
| --- | --- | --- |
| React and React DOM | MIT | Browser interface |
| React Flow | MIT | Effect graph editor |
| Zod | MIT | Validation of web API messages and browser storage |
| tiny_http | MIT OR Apache-2.0 | Loopback HTTP control |
| ctrlc | MIT OR Apache-2.0 | Graceful server shutdown |
| webbrowser | MIT OR Apache-2.0 | Open the local UI |
| nam-rs | MIT | Neural amp inference |
| directories | MIT OR Apache-2.0 | Audio settings location |
| ureq | MIT OR Apache-2.0 | TONE3000 HTTPS requests |
| base64, getrandom, sha2, url | MIT OR Apache-2.0 | TONE3000 OAuth |
| rustfft | MIT OR Apache-2.0 | FFT convolution and raw-input analysis |
| hound | Apache-2.0 | WAV input/output |
| serde / serde_json | MIT OR Apache-2.0 | Preset and control data |
| cpal | Apache-2.0 | Cross-platform audio I/O |
| ringbuf | MIT OR Apache-2.0 | Bounded capture/playback queue |
| alsa / alsa-sys | MIT OR Apache-2.0 | CPAL's Linux ALSA backend |
| jack / jack-sys | MIT OR Apache-2.0 | Optional JACK backend |
| pulseaudio | MIT | PulseAudio protocol client for Linux |
| zip | MIT | Preset archive reader |

Full license texts ship with the corresponding dependency sources downloaded
by Bazel. The Linux system-audio builds use the operating system's ALSA library,
licensed separately under LGPL-2.1-or-later.

Windows links import libraries supplied by the pinned Rust/Windows crates and
Rust's MinGW component. Those retain their upstream licenses and applicable
runtime exceptions. Platform system frameworks and drivers are supplied by the
operating system, not included with ToanWood.

## Input-analysis references

The offline analysis tests include adapted acoustic guitar clips from the
[Isolated Guitar Chords Dataset, distributed by rodriler](https://huggingface.co/datasets/rodriler/isolated-guitar-chords),
licensed under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/).
Credit belongs to that dataset project and publisher. Source revision,
individual source URLs/hashes, adaptations and limitations are recorded in
`tests/data/guitar-chords.md` and the archive manifest. These recordings are
test fixtures, not app presets or runtime dependencies.

Electric DI test fixtures and their MIDI annotations are adapted from
[Guitar-TECHS, Zenodo record 14963133](https://zenodo.org/records/14963133),
licensed under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/).
Credit: Hegel Emmanuel Pedroza Villalobos, Termeh Taheri, Wallace Abreu,
Ryan Corey, and Iran R. Roman. No endorsement is implied. Source archive and
member hashes, selections, timing/format adaptations and evaluation limits
are recorded in `tests/data/guitar-techs.md` and the fixture archive manifest.
These recordings and annotations are used only in offline tests.

The Rust tuner implements the YIN method described by Alain de Cheveigné and
Hideki Kawahara, JASA 111(4), 2002, DOI 10.1121/1.1458024.

The chord front end independently implements the NNLS/chroma method described
by Matthias Mauch and Simon Dixon, ISMIR 2010, *Approximate Note Transcription
for the Improved Identification of Difficult Chords*. Its implementation
reference is [NNLS-chroma / Chordino](https://github.com/c4dm/nnls-chroma),
copyright 2008–2010 Matthias Mauch and Queen Mary University of London, distributed
under GPL-2.0-or-later. No Chordino source, binary, Vamp SDK, or C++ dependency is
included. Differences and recognition limitations are documented in
`docs/input-analysis.md`.

## Neural Amp Modeler references

nam-rs carries notices for its inference references: neural-amp-modeler,
NeuralAmpModelerCore and NeuralAudio. These projects are MIT licensed.

## MIT license text

Copyright (c) 2019-2025 webkid GmbH (React Flow and `@xyflow/system`).

Copyright (c) 2023 Steven Atkinson (NeuralAmpModelerCore).

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
