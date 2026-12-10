# ToanWood

ToanWood is a guitar and bass effects processor for Neural Amp Modeler (NAM)
captures and WAV impulse responses. Play at [toanwood.com](https://toanwood.com/)
using your audio interface. In browser mode, an AudioWorklet runs the
WebAssembly audio engine on your device. Allow
microphone access and use the meters in **Audio settings** to find your guitar channel.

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
`http://127.0.0.1:44100/`. The native server stops 10 seconds after the last
connected tab closes. **Connect local audio** starts it again when needed.

Connected tabs share the rigs, audio settings, and selected rig on the local
server. On connection, ToanWood merges saved browser rigs and captures into the
local workspace. It saves a copy of the shared rigs in the browser for use when
local audio is off. A merge preserves both histories, so either version can
be restored.
Each audio mode saves its own audio settings.

## Rigs and captures

Use the sidebar search to find effects by name, category, or capture variant.
Drag an effect onto a cable to insert it between its endpoints. Adding another
effect replaces the last addition until you interact with it. Connect the right port of
one effect to the left port of the next to route audio from **Guitar input** to
**Audio output**. A node can feed multiple branches. Use a **Mixer** to recombine
them. Adjust or bypass each effect directly on its node. Drag the panel dividers
to resize the **Effects** and **Audio settings** panels. Use the bottom bar for
volume and live diagnostics.

Click or drag a capture from **NAM** in the sidebar, or choose **Import NAM**
to add your own. Find cabinet and reverb captures under **IR** in the sidebar,
or use **Import IR** to add a WAV. Only the selected variant downloads. Open
**TONE3000** in the sidebar to browse NAM and IR captures together. Choose a
variant and click **Demo** to hear it while keeping the catalog open, or **Select**
to load it and close the catalog. Closing the catalog keeps your last demo in the rig. Use
**Search on TONE3000** to open the full picker.

Both audio modes save graphs, captures, and audio settings automatically.
**New rig** copies the selected rig and **Rename** changes its name. On Linux, local rigs
are stored in `$XDG_DATA_HOME/toanwood/rigs.zip` and audio settings in
`$XDG_CONFIG_HOME/toanwood/audio.json`, with defaults of `~/.local/share` and
`~/.config`. Browser audio keeps its rigs and audio settings in browser
storage.

**Undo** moves to the parent revision of the current rig. **Redo** moves to a
child and prompts you to choose a branch when there is more than one. Editing
after undo creates another branch. Open **History** to switch to any saved
revision, including a revision from a tree brought in by a workspace merge.
Each revision records its time and stores a full effect graph. Revisions share
the capture files they use. Moving nodes saves their placement separately
from the revision history.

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
bazel run //:toanwood -- preview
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
bazel run //:toanwood -- demo --output /tmp/demo.wav
bazel run //:toanwood -- render --nam amp-head.nam --ir cabinet.wav \
  --input dry.wav --output wet.wav
```

Use `--scene` to select a scene or `--archive` to load a ToanWood preset archive.
Without a saved rig or explicit capture, ToanWood starts with Starter Overdrive.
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
