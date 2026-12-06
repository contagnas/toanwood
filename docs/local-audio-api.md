# Local audio API

Install [ToanWood Local](https://toanwood.com/downloads/) on the machine with
the guitar interface. The Windows installer adds a Start menu entry. The
universal Mac package installs ToanWood Local in Applications. On Linux, the
installer puts the executable under `$XDG_DATA_HOME/toanwood/bin` and adds a
desktop entry. It checks the system loader and shared libraries before downloading
either the system build with ALSA, JACK, and PulseAudio or the static PulseAudio build.
PipeWire works through its PulseAudio service with either build or through
JACK with the system build.

On the hosted page, choose **Connect local audio**. If the engine is stopped,
the button opens `toanwood://start` and waits for the engine to respond.
Allow the app to open if prompted, then choose **Pair local audio** the first time.

With Nix, run `nix run github:contagnas/toanwood -- serve`. The server
listens on `http://127.0.0.1:44100`. Use the default port for discovery from a
hosted UI. `--port` and `--web-root` are available for a local development
instance. The server keeps running if the browser closes.

## Hosted UI

Build `//web:dist` with Bazel and serve `bazel-bin/web/dist/` over HTTPS. The
built-in allowlist contains `https://toanwood.com`, `https://www.toanwood.com`,
and the loopback UI URLs on ports 8080 and 44100. For a preview URL, add its
exact origin.

The public site uses [Caddy](../deploy/Caddyfile) on Contabo. It serves the
`//:production` build from `/srv/toanwood/current` and renews the HTTPS certificates
automatically. Run `nix develop .#deploy` for the GitHub, Contabo, and Porkbun CLIs.
The hosted OAuth callback is `https://toanwood.com/tone3000-callback.html`.

Pushes to `main` run the tests, build the site and desktop installers, and deploy
the verified output. The production environment allows deployments from `main`.
It uses `TOANWOOD_DEPLOY_KEY`, a dedicated SSH key restricted to the release
activation command. The server switches releases atomically and restores the
previous release if its HTTPS check fails. The workflow can also be run manually
from `main`.

Build the complete release locally with Bazel.

```bash
nix develop .#release --command bazel build //:production
```

`bazel-bin/production/` includes the web app
and its Linux installer script, Windows MSI, and universal macOS package.
The release shell provides a pinned Apple SDK on Linux and
macOS. Platform signing and notarization are separate distribution steps.

To provision or rotate the deployment key, run `deploy/bootstrap.sh` as root on
the server with the CI public key file. Keep `activate.sh` and `Caddyfile` alongside
the script. Store the matching private key in the GitHub production environment
using `gh secret set TOANWOOD_DEPLOY_KEY --env production`. Caddy configuration
changes are applied by the bootstrap script.

```bash
TOANWOOD_ALLOWED_ORIGINS=https://preview.example.org nix run . -- serve
```

The environment variable accepts comma-separated origins. `--allow-origin` adds
one origin. Origins include the scheme, host and any nondefault port. The server
rejects wildcard origins, paths, public HTTP origins, and unexpected Host
headers. The listener stays on IPv4 loopback.

On the hosted page, click **Connect local audio**, grant Chrome local network
access if prompted, then approve the requesting origin in the localhost pairing
window. The hosted UI remembers the token for that server. If the UI server uses
Cross-Origin-Opener-Policy, allow the pairing popup to retain its opener. If it
sets a Content Security Policy, include `http://127.0.0.1:44100` in
`connect-src`. On supported Chrome versions, the UI marks the fetch destination
as loopback. [Chrome Local Network Access](https://developer.chrome.com/docs/modern-web-guidance/guides/security/local-network-access)

CORS responses echo the approved origin and include `Vary: Origin`. Preflights
allow the API methods and headers and acknowledge a private-network preflight
when sent. Control endpoints require a bearer token. Browser pairing uses the
same-origin localhost page to obtain the token after the user clicks **Allow**
and returns it to the exact approved origin. Discovery only exposes the app
identifier and API version. Tokens are stored in the user's ToanWood config
directory and kept out of the application URL.

## Version 1 endpoints

Paths are relative to `/api/v1`. JSON mutations use
`Content-Type: application/json`. Successful responses contain JSON. Failures
include an `error` string. Poll `/state` for playback and diagnostics updates.

| Method and path | Result |
| --- | --- |
| `GET /hello` | Public discovery, including `app: "toanwood"` and `version: 1` |
| `GET /state` | Rig names, scenes, selected captures, routing, levels, analysis and scan results |
| `GET /devices?backend=default` | Native backend names and the devices for the requested backend |
| `POST /control` | Apply a control action and return the updated state |
| `POST /capture?preset=0&scene=0&slot=1&name=example.nam` | Import the raw NAM or WAV body using `application/octet-stream` |
| `GET /catalog/session` | TONE3000 account and pending authorization status |
| `POST /catalog/authorize` | Return the TONE3000 sign-in URL. Supply slot and architecture for the external picker |
| `POST /catalog/cancel`, `POST /catalog/signout` | Cancel authorization or remove the saved account |
| `GET /catalog/feed`, `/catalog/tone`, `/catalog/models` | Bounded catalog lists, tone details and model variants |
| `POST /catalog/apply` | Download and load a model using `preset`, `scene`, `slot`, `tone` and `model` IDs |

Control actions use an `action` field. They include `play`, `stop`, `route`
with a `config` object, `levels` with `input_db`, `output_db` and `muted`,
`rig` with `preset` and `scene`, `copy`, `rename`, `clear`, `amp_kind`,
`reverb_mix`, `analysis`, `scan`, and `cancel_scan`. Rig, scene, slot and
channel indices are zero-based. The slot order is pedal, amp, cabinet, reverb.
The API transmits controls, files and measurements. Guitar capture, DSP and
playback stay on the machine running the audio server.

## Starter tone library

Caddy serves `/starter-tones/` from `/srv/toanwood/starter-tones`, independently
of the Bazel release. The browser and local audio UI fetch `catalog.json` when
the picker opens and fetch one capture when the user selects a variant.
An entry in `tones` has a `title`, `slot`, `creator`, `license`, optional `source`
URL, and `variants` with a `name` and lowercase `sha256` for each file. Use slot
0 for pedal NAMs, 1 for amp NAMs, 2 for cabinet IRs, and 3 for reverb IRs.

Place assets in `files/<sha256>.nam` or `files/<sha256>.wav`. Publish files
before replacing `catalog.json` so both old and new lists stay usable. Keep the
release's creator credit, license and any required notices with the catalog and
its files. Caddy allows cross-origin reads of these public assets so the UI
served by ToanWood Local can use the same library. GitHub Release assets can
hold a versioned copy of the library separately from the source tree. Attach a
tarball containing `catalog.json` and `files/` to a tag such as `starter-tones-v1`,
then stage and copy its contents to Caddy's starter tone directory. App deploys
leave that directory in place.
