# ToanWood

ToanWood is a guitar and bass effects processor for Neural Amp Modeler (NAM)
captures and WAV impulse responses. Play at [toanwood.com](https://toanwood.com/)
using your audio interface. In browser mode, an AudioWorklet runs the
WebAssembly audio engine on your device. Allow
microphone access and use the meters in **Audio setup** to find your guitar channel.

## ToanWood Local

For native audio, install ToanWood Local from the
[downloads page](https://toanwood.com/downloads/). It offers a Windows x64
installer, a universal macOS package, and a Linux installer for x86-64 and ARM64.

On Linux, run the installer from your desktop account.

```bash
curl -fsSL https://toanwood.com/install.sh | bash
```

The Linux installer checks shared-library compatibility before downloading one
build. The system build supports ALSA, JACK, and PulseAudio. The static build
uses PulseAudio, including PipeWire's PulseAudio service.

After installation, choose **Connect local audio** on toanwood.com. Allow the
browser to open ToanWood Local if prompted, then choose **Pair local audio** to
approve the connection the first time. The local UI is also available at
`http://127.0.0.1:44100/`. The native server handles audio and stays running
when you close the page.

## Rigs and captures

Start with **Dry**, **Clean**, **Crunch**, or **Room**. The signal chain has four
slots in playback order.

1. **Pedal** takes a NAM pedal capture.
2. **Amp** takes a NAM amp head or amp-and-cab capture. Set **Capture type** to
   **Amp + cab** to bypass the cabinet slot when the capture includes a speaker.
3. **Cabinet** takes a WAV speaker and microphone impulse response.
4. **Reverb** takes a WAV room impulse response with a wet/dry **Mix** control.

Use **Load NAM** or **Load WAV** to import a file. The **Starter tones** picker
downloads a capture only when you select it. Open **TONE3000** on a slot to
browse compatible community captures. Choose a variant and click **Demo** to
hear it while keeping the catalog open, or **Select** to load it and close the
catalog. Closing the catalog keeps your last demo in the rig. Use
**Search on TONE3000** to open the full picker.

ToanWood Local saves rigs, captures, and audio settings automatically. **New
rig** copies the selected rig and **Rename** changes its name. On Linux, rigs
are stored in `$XDG_DATA_HOME/toanwood/rigs.zip` and audio settings in
`$XDG_CONFIG_HOME/toanwood/audio.json`, with defaults of `~/.local/share` and
`~/.config`. The browser saves the active rig and audio settings in browser
storage.

## Run from source

On Linux and macOS, `nix run` builds ToanWood Local with Bazel at launch.
The desktop installers are prebuilt.

```bash
nix run github:contagnas/toanwood -- serve
```

Use `nix run . -- serve` from a checkout. Omit `-- serve` to open the local UI
automatically. Press Ctrl+C to stop the server.

To build and preview the web UI from a checkout, run these commands and open
`http://127.0.0.1:8080/`.

```bash
nix develop
bazel run //web:preview
```

The TypeScript and React UI lives in `web/`. Bazel builds both audio engines
from the shared Rust code in `src/`.

Web builds run strict TypeScript checks and ESLint. Run the checks directly with
`bazel build //web:typecheck //web:lint`.

## Command line

Run these commands from the Nix development shell.

```bash
bazel run //:toanwood -- --help
bazel run //:toanwood -- devices
bazel run //:toanwood -- demo --preset Crunch --output /tmp/demo.wav
bazel run //:toanwood -- render --nam amp-head.nam --ir cabinet.wav \
  --input dry.wav --output wet.wav
```

Use `--scene` to select a scene or `--archive` to load a ToanWood preset archive.
The demo and render commands write stereo 32-bit float WAVs at 48 kHz.

## Test and package

```bash
nix develop --command bazel test //...
nix develop .#release --command bazel build //:production
```

The production target writes the website and all desktop installers to
`bazel-bin/production/`. See [the local audio API and hosting guide](docs/local-audio-api.md)
for pairing, deployment, and OAuth configuration.

## License

MIT. See [LICENSE](LICENSE) and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
