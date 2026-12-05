# Raw-input tuner and chord display

Start audio with the guitar's device and channel selected. Play one string for
the tuner; let a chord ring for the chord display. The tuner shows the nearest
equal-tempered note, frequency and cents (negative = flat, positive = sharp).
The green zone is ±5 cents. A4 defaults to 440 Hz and can be changed live.
Mute silences the processed output without muting these displays. Uncheck
**Tuner & chords** to stop detector work and save CPU. Stop closes the worker;
this feature does not open another device or listen while audio is stopped.

## References and implementation

Pitch uses de Cheveigné and Kawahara's
[YIN (JASA, 2002)](https://www.ee.columbia.edu/~dpwe/e6820/papers/deChevK02-yin.pdf),
steps 2–5: squared difference, cumulative-mean normalization, the first
thresholded minimum, and parabolic refinement of the raw difference. We reject
frames without a sufficiently periodic minimum instead of falling back to an
unreliable pitch. A tuner-only 1.8 kHz low-pass reduces high-partial interpolation
bias discussed in §II.E. The search range is approximately 45–1400 Hz and the
analysis window is 171 ms, updated up to 20 times per second. YIN's offline
best-local-estimate search (step 6) is not implemented.

Chord analysis follows the harmonic-note NNLS/chroma front end in Mauch and
Dixon's [ISMIR 2010 paper](https://webspace.eecs.qmul.ac.uk/s.e.dixon/pub/2010/Mauch-Dixon-ISMIR-2010.pdf),
§§2.2–2.5, with the authors' [NNLS-chroma / Chordino source](https://github.com/c4dm/nnls-chroma)
as the implementation reference. This separates overlapping harmonic note
profiles before forming pitch classes, rather than treating every spectral
peak as a played note.

Our Rust implementation uses a 4096-point Hamming-window FFT at 12 kHz, sparse
cosine-interpolated third-semitone bins, reference-tuning alignment, half-octave
local whitening, and non-negative mixtures of 20-partial harmonic profiles
(geometric decay 0.7). The bounded NNLS solver is cyclic coordinate descent
using a precomputed Gram matrix, not Chordino's Lawson–Hanson solver. Note
activations B1–E6 are folded into treble-windowed chroma. Like Chordino, notes
without positive fundamental-band evidence are excluded from the NNLS solve.
Dictionary normalization is undone before comparing activation strengths across
octaves. The variance smoother uses each bin's own local-mean residual, rather
than one mean for an entire neighborhood.

To reduce noise/partial amplification in live guitar input, whitening uses
exponent 0.7 and a standard-deviation floor of 1% of the frame's peak spectrum.
These are live application settings, not the reference's default whitening.
A separate conservative harmonic-novelty check discounts residual upper-note
activations within the geometric harmonic allowance of an evidenced lower
fundamental (partials 3–10, excluding octaves, within 35 cents). The parent must
have unwhitened fundamental-band magnitude at least 3% of the frame peak. This reduces
the chance of a strong third harmonic being interpreted as a new chord tone.

This is a **live adaptation**, not a port of Chordino's complete offline
recognizer: there is no beat synchronization, key estimation, bass/chord HMM,
or Viterbi decoding. Chroma is matched against major, minor, dominant seventh,
major seventh, minor seventh, suspended, diminished, augmented and power-chord
templates. Labels require adequate spectral fit, every required tone, high
chroma energy coverage, separation from competing templates, and two consecutive
matching frames. These rejection thresholds are application heuristics, not
probabilities or an accuracy claim from the paper. Added sevenths require
independent evidence, not just explainable partials; ordinary fifths may still
coincide with bass harmonics. Strong independent outside notes cannot be
ignored to select a smaller chord. Power chords require balanced root/fifth
evidence and no clear third. The reported pitch classes suppress explainable
outside harmonics for the selected chord.

The chord window is 341 ms, updated up to 10 times per second. A causal chroma
smoother (40% new / 60% previous) reduces strum/decay flicker, followed by an
additional confirming frame. Expect roughly half a second to settle, sometimes
longer after changes or with weak notes. Confirmed chords suppress the
monophonic tuner reading.

**Unclear** means no supported template passed these checks. Equally fitting
sus2/sus4 roots and symmetric augmented triads are intentionally left unnamed.
Chord names are estimates: inversions, extensions, omitted tones, unequal string
levels, inharmonicity and transients remain difficult. Relative major-sixth and
minor-seventh interpretations have the same pitch classes; the display gives
both names (for example **Am7 / C6**). Neither key nor musical intent can be
recovered from a short frame alone. The pitch-class line
can help with an unrecognized or ambiguous chord. This is not full polyphonic
transcription or a general chord-recognition accuracy guarantee. Genuine upper
notes that coincide with strong lower harmonics can also be discounted; this
is an ambiguity safeguard, not proof that those notes were not played.

## Audio isolation

The capture callback taps only the selected mono channel, before input gain,
the effect graph, output gain and mute. It copies samples into fixed 128-frame
packets in a bounded SPSC queue; it never runs FFTs/detectors, allocates, locks,
waits or wakes the analysis thread. Analysis has its own normal-priority worker,
separate from both CPAL callbacks and the DSP worker. That thread low-pass
filters/decimates 48 kHz input, then runs the detectors at bounded rates.

A full analysis queue drops analysis packets, never audio. Backlogs, sequence
gaps and input discontinuities reset analysis windows rather than joining
unrelated signal fragments. Results expire after 750 ms without new input;
off/on toggles invalidate old results immediately. The UI uses a nonblocking
result read. No analysis buffer is inserted in the monitoring path: display
settling time is not extra guitar-to-headphones latency. Analysis still uses
CPU and a small callback copy; disable it if CPU is scarce.

## Verification

`bazel test //...` covers standard/drop-tuned guitar pitches, cents and A4
references, silence/DC/noise rejection, independent synthetic harmonic guitar
voicings transposed through all 12 keys, single-note harmonic rejection, NNLS
reconstruction, raw-channel tapping, stale results, rapid toggles, and worker
shutdown. Recorded guitar regressions cover both development and held-out
voicings from all 24 major/minor classes; see
[fixture provenance and results](../tests/data/guitar-chords.md).
A deliberately stalled analysis consumer must leave audio samples
unchanged with zero callback allocations and no audio XRuns. The recording set
includes one acoustic guitar/player. A separate electric-DI corpus has two
players/instruments, several voicing groups and real seventh chords; see
[electric fixture provenance and results](../tests/data/guitar-techs.md).
Unsupported half-diminished chords and root-ambiguous augmented triads are
reported separately, not credited as correctly recognized for being rejected.
Neither corpus establishes broad accuracy across instruments or live setups.

Optional non-gating timing probes (results depend on the machine):

```bash
bazel test //:engine_test --test_arg=analysis_work_cost --test_arg=--ignored --test_arg=--nocapture --test_output=all
bazel test //:engine_test --test_arg=analysis_tap_cost --test_arg=--ignored --test_arg=--nocapture --test_output=all
```

No new dependency, model download, Cargo build step or native DSP library is
required; FFT and queue support use the existing pinned Bazel dependencies.
