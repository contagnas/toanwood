# ToanWood

Cross-platform guitar and bass effects processor with original starter rigs,
NAM captures, and WAV cabinet and reverb impulse responses.

## Install

Open the [downloads page](https://toanwood.com/downloads/) for the Windows
or Mac installer, or the Linux install command. After installing, choose
**Connect local audio** on ToanWood.

## Run with Nix

Run the local audio server directly from this GitHub flake on Linux or macOS.
It listens on `http://127.0.0.1:44100/`. Open that address or choose
**Connect local audio** on [toanwood.com](https://toanwood.com/).

```bash
nix run github:contagnas/toanwood -- serve
```

Omit `-- serve` to open the local UI automatically. Use `nix run . -- serve`
from a checkout. Bazel builds the React UI and native Rust audio server from
the flake source. The server restores your saved rigs
and starts audio when routing is configured. Choose an interface and channel in
**Audio setup**. JACK, ALSA, Core Audio, and WASAPI run through the existing native
audio engine. Use the instrument/Hi-Z input and disable the interface's direct
monitoring to hear the processed signal.

The native server owns the rig workspace, device routing, audio processing, input
analysis, and TONE3000 sign-in and downloads. You can switch rigs or scenes, copy
and rename rigs, import NAM and WAV files, audition catalog variants, adjust levels,
or change devices from the browser. Closing the page leaves the server running.
Stop the server with Ctrl+C in its terminal.

On Linux the native server uses `$XDG_CONFIG_HOME/toanwood/audio.json` for routing
and `$XDG_DATA_HOME/toanwood/rigs.zip` for rigs, defaulting to the normal XDG paths.
Explicit CLI options override saved settings for that launch.

The hosted UI remembers an approved pairing and uses the native engine when
available. See the
[localhost API and deployment configuration](docs/local-audio-api.md).

## Browser-only build

```bash
nix develop
bazel build //web:dist
python3 web/serve.py
```

Open `http://127.0.0.1:8080/`. With no local server available, the page requests
microphone access, meters the available inputs, and runs NAM and IR processing in a
WebAssembly AudioWorklet. If Chrome pauses playback, click the page or press a key.
Browser mode keeps its current starter rig and audio settings in browser storage.

To preview the UI from another device on your LAN, run
`python3 web/serve.py --host 0.0.0.0` and open your computer's LAN IP on port
8080. Live audio input from another device requires HTTPS.

Bazel packages the React bundle, WebAssembly DSP, and static assets in
`bazel-bin/web/dist/`. To host the UI, serve that directory over HTTPS and
register `tone3000-callback.html` as an OAuth redirect URI for browser-mode
TONE3000 sign-in. Native sign-in uses its own loopback callback.

The [production build](docs/local-audio-api.md#hosted-ui) assembles the website
and all desktop installers in one Bazel invocation.

On Linux, Chrome may keep larger device buffers even when the page requests
128 frames. The native server avoids Chrome's audio buffers. For a browser-only
comparison with a smaller Chrome buffer, launch a separate Chrome profile.

```bash
google-chrome --user-data-dir="${XDG_CONFIG_HOME:-$HOME/.config}/toanwood/chrome" \
  --audio-buffer-size=128 --app=http://127.0.0.1:8080/
```

## Commands

```bash
bazel run //:toanwood -- list
bazel run //:toanwood -- backends
bazel run //:toanwood -- devices
bazel run //:toanwood -- devices --backend JACK
bazel run //:toanwood -- play --preset Crunch \
  --backend JACK --channel 1 --buffer-frames 128 --latency-ms 0
bazel run //:toanwood -- demo --preset Crunch --output /tmp/demo.wav
bazel run //:toanwood -- render --preset Clean \
  --input dry.wav --output wet.wav --tail 4
```

Use `--scene 2` for a preset's second scene, `--archive PATH` to load a compatible
`.toanwood.presets` archive, and `--help` for all options. Renders are stereo,
32-bit float WAVs at 48 kHz. The bundled presets work offline.

## Signal chain

The main view follows the order you hear.

1. **Pedal** loads an optional NAM pedal before the amp.
2. **Amp** loads an amp-head NAM or an **Amp + Cab** capture. It replaces the
   built-in shaping for the selected rig. Use the capture type picker if the
   file metadata is missing or inaccurate.
3. **Cabinet** loads the speaker and microphone response as a WAV IR. An amp
   head normally needs one. With **Amp + Cab**, the slot is bypassed and any
   loaded IR is kept for when you switch back to an amp head.
4. **Reverb** loads an optional room WAV IR. Use **Mix** to balance it with the
   dry signal.

Use **Load NAM** or **Load WAV** on the desired slot, or **Browse TONE3000** to find
matching captures on TONE3000. **New rig** copies the selected rig, including its
scenes and captures. Use **Rename** to change the selected rig's name. Changing
a stage affects that rig and scene. Dropping a WAV onto the window sends it to
**Cabinet**, while a NAM goes to **Amp** unless its metadata identifies a pedal.

The local audio server saves your rigs and their captures automatically and restores the
last selected rig and scene on launch. On Linux, the workspace is stored in
`$XDG_DATA_HOME/toanwood/rigs.zip`, defaulting to `~/.local/share/toanwood/rigs.zip`.
Its `presets.json` manifest records the TONE3000 page, model ID and download
address, creator, and license for each catalog capture. Saved URLs omit query
strings and fragments. Click the credit in the rig to open its tone page.
Launching with an explicit archive or capture file on the command line opens a
temporary workspace.

Sign in to TONE3000 in your browser. ToanWood remembers your sign-in and restores
it when you next open the catalog. **Sign out** removes the saved sign-in.
The sign-in window closes automatically when the browser allows it.
The in-app catalog shows trending and recent captures, favorites, created tones,
and download history. Scroll to see more tones or variants as they load.
**Search on TONE3000** opens the full browser picker for that slot.
Click **Demo** next to a tone in the main list to load its first matching capture
and keep browsing. Open a tone to use **Demo** on any individual variant.
Each successful demo replaces the previous one in that slot.
Closing the chooser keeps the last successful demo in the rig.
Developers and distributors can override the included publishable ID with
`TOANWOOD_TONE3000_CLIENT_ID`. Powered by [TONE3000](https://www.tone3000.com).

NAM captures run at 48 kHz. ToanWood resamples mono or stereo WAV IRs to 48 kHz
and uses up to 250 ms for cabinets or five seconds for reverb.

```bash
bazel run //:toanwood -- play --nam amp-head.nam --ir speaker.wav
bazel run //:toanwood -- render --nam amp-head.nam --ir speaker.wav \
  --reverb-ir room.wav --input dry.wav --output wet.wav
```

## Platforms and backends

CPAL uses the platform default unless Automatic infers a backend from the device
IDs or **Backend** / `--backend` selects another compiled host.
macOS (14.2+) uses CoreAudio, Windows uses WASAPI, and Linux includes ALSA
and JACK. JACK can connect through PipeWire's JACK compatibility library, which
the Linux Nix shell supplies. Native PipeWire/PulseAudio backends and ASIO are
not enabled. JACK requires a running server; it does not start one for you.

Device lists and IDs belong to a backend; explicitly switching backends resets
both device selections. In Automatic mode, changing a qualified device ID also
refreshes discovery for its backend. Conflicting input/output backends are
rejected before opening devices. Copy the exact ID from `devices`, rather than assuming an old ALSA
card alias will match CPAL's enumeration. If direct ALSA reports a busy device,
use the shared desktop route or JACK instead of stopping another application's
audio. Input and output devices may expose different channel counts.

Linux builds and live audio are tested here. Windows can be cross-built using:

```bash
nix develop --command bazel build --platforms=//bazel/platforms:windows_x86_64 //:toanwood
```

The result is `bazel-bin/toanwood.exe`. The source and Nix shells also target
Intel/Apple Silicon macOS; its native build and audio require validation on a
Mac. The macOS Nix shell supplies a pinned Apple SDK rather than discovering
Xcode from the host. Grant microphone permission when prompted.

## Presets and effects

**Dry**, **Clean**, **Crunch**, and **Room** are the built-in starter rigs.
They run offline. The demo command generates a short plucked-note signal for
checking a rig. ToanWood archives use ToanWood effect identifiers. Older
SoundShed presets need to be rebuilt with imported NAM and WAV files.

The audio graph supports parallel routing, mixing, stereo panning, bypass, EQ,
compression, saturation, modulation, delay, reverb, and pitch effects.
Unsupported effects or missing required assets produce load errors.
DAW plugins, MIDI and general preset editing are not implemented.

## Build and test

```bash
nix develop
bazel build //:toanwood
bazel test //...
bazel build --config=clippy //:engine //:toanwood
bazel run //:format -- --edition 2024 src/lib.rs src/main.rs src/server.rs src/session.rs
```

Nix supplies Bazel, Python for the static preview, and platform audio libraries
(ALSA/JACK on Linux, the pinned Apple SDK on macOS). Bazel builds the frontend
with `rules_esbuild` and resolves JavaScript dependencies from `web/pnpm-lock.yaml`.
`//:toanwood` includes the frontend as a runtime dependency. Bazel builds the
native and WebAssembly audio engines from the shared Rust sources using pinned
Rust 1.96.0 and Zig toolchains. Compiler autodetection is disabled, compilation
actions use `PATH=/nonexistent`, and action network access is disabled.
`MODULE.bazel.lock`, `third_party/rust/Cargo.lock` and `flake.lock` pin tools and
dependencies. Cargo is only used internally by Bazel's dependency resolver.

The static Linux release uses musl and the PulseAudio protocol, supported by
PulseAudio and PipeWire's PulseAudio service. The ALSA/JACK builds link ALSA
through an ELF interface generated from pinned `alsa-sys`
bindings. This file exports symbol names only and is never a runtime library;
the real `libasound.so.2` comes from Nix/the OS. No ALSA headers or `pkg-config`
are discovered during compilation. JACK is loaded by the upstream library at
runtime. Windows import libraries and the MinGW runtime are declared Bazel
inputs; Zig also supplies `dlltool` for Rust's generated Windows imports.

The Bazel helpers and toolchain configuration are adapted from `~/queensgame`.
To deliberately repin dependencies after editing their specs:

```bash
CARGO_BAZEL_REPIN=1 bazel fetch @crates//:serde_json
```

Tests check the starter rigs for usable output levels, compare FFT convolution
with direct convolution, and verify NAM and IR attachment, routing, gain,
bypass, and allocation-free processing. See [test fixtures](tests/data/README.md).
Native control tests verify loopback origin policy, session behavior and settings without a display.
Callback tests cover varying sizes, sample conversion, channel selection,
priming/recovery, limiting/mute, and allocation-free processing. An opt-in,
muted live-device check is available (excluded from `//...`):

```bash
bazel test //:audio_smoke --test_env=TOANWOOD_TEST_BACKEND=JACK \
  --test_env=TOANWOOD_TEST_INPUT=default --test_env=TOANWOOD_TEST_OUTPUT=default \
  --test_env=XDG_RUNTIME_DIR --test_arg=--nocapture --test_output=all
```

This target also tests the input-only scanner and its cancellation. To run just
that check: `bazel test //:audio_smoke --test_arg=live_input_search --test_env=XDG_RUNTIME_DIR`.

Rust source is in `src/`, the React UI is in `web/`, and audio/preset
data in `assets/`. CLI listing and WAV rendering work without a display.
TONE3000 sign-in opens your browser and uses a temporary loopback listener
to receive its redirect.

## Implementation and latency

The local audio server, DSP, NAM inference, FFT convolution and archive handling
are Rust. The runtime is not entirely Rust: CPAL calls native audio APIs
(ALSA/JACK/PipeWire on Linux, CoreAudio on macOS, WASAPI on Windows), and the
window/graphics layer uses system libraries and OpenGL drivers. There is no
remaining JUCE or application C++ engine. The Bazel toolchain also includes
small C/C++ linking support: a generated, link-only ALSA interface and
rules_rust's allocator shim, in addition to the platform C runtime.

Device callbacks only copy/convert samples, apply output gain/mute, limit
levels and notify the worker. They never execute DSP, wait for its completion,
lock application state or allocate. The worker wakes when input arrives or
output space becomes available; it does not poll a timer.
A separate ordinary-priority worker owns the graph, connected by preallocated
capture and processed-output SPSC queues. If processing stalls, output returns
silence rather than blocking JACK/PipeWire and other desktop applications.
Backlogs are trimmed to recent audio so overload does not accumulate monitoring
delay. XRuns include those drops and underruns. DSP CPU above 100% still means a
preset cannot keep up; moving it off the device callback cannot make slow DSP
fast, but isolates the rest of the audio graph from it.

The former fixed 12 ms capture priming target is removed. Default extra buffering
is 0 ms; output primes one callback. The engine processes 128 frames at 48 kHz
(2.67 ms per block). Actual delay includes worker scheduling, device/server
buffering and effect latency. No physical round-trip measurement has been made.

On Linux the Nix shell/launcher supplies `PIPEWIRE_LATENCY=128/48000` unless the
user already set it. This is a per-client request, not forced quantum metadata
or a persistent server configuration change. PipeWire may still deliver another
size; use the status bar's actual I/O frames. Override the hint at launch if
needed, e.g. `PIPEWIRE_LATENCY=256/48000 nix run .`. Native JACK remains controlled
by its server. See [PipeWire's JACK configuration](https://docs.pipewire.org/page_man_pipewire-jack_conf_5.html).

## License

MIT. See [LICENSE](LICENSE) and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
Recordings and models retain their creators' rights.
