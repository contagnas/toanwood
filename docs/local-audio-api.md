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
instance. ToanWood Local allows 45 seconds for the first tab to connect and
stops 10 seconds after the last authenticated WebSocket disconnects.

## Hosted UI

Build `//web:dist` with Bazel and serve `bazel-bin/web/dist/` over HTTPS. The
built-in allowlist contains `https://toanwood.com`, `https://www.toanwood.com`,
and the loopback UI URLs on ports 8080 and 44100. For a preview URL, add its
exact origin.

The public site uses [Caddy](../deploy/Caddyfile) on Contabo. It serves the
`//:production` build from `/srv/toanwood/current` and renews the HTTPS certificates
automatically. Run `nix develop .#deploy` for the GitHub, Contabo, and Porkbun CLIs.
The hosted OAuth callback is `https://toanwood.com/tone3000-callback.html`.

Pushes to `main` build the site, desktop installers, and
starter-tone catalog tool with Bazel. The production job runs
`nix run .#deploy-production -- "$RUNNER_TEMP/production.tar.gz" "$GITHUB_SHA"`
on the Bazel archive. Nix packages the site, starter tones, static Caddy
executable and CA bundle, configuration, and service setup files. The command
checks that the commit is still on the tip of `main` and uses
`TOANWOOD_DEPLOY_KEY` to upload and activate the bundle on Contabo. The host
keeps its Caddy certificate state across releases. Activation restores the
previous release if its HTTPS check fails.

Build the complete release locally with Bazel.

```bash
nix develop .#release --command bazel build //:production
```

`bazel-bin/production/` includes the web app
and its Linux installer script, Windows MSI, and universal macOS package.
The release shell provides a pinned Apple SDK on Linux and
macOS. Platform signing and notarization are separate distribution steps.

On x86-64 Linux, assemble the deployment bundle with Nix.

```bash
nix run .#package-production -- bazel-bin/production /tmp/toanwood-production.tar.gz
```

To provision or rotate the deployment key, run `deploy/bootstrap.sh` as root on
the server with the CI public key file. Keep the other files from `deploy/`
alongside the script. They are also included under `runtime/` in the bundle.
Store the matching private key in the GitHub production environment using
`gh secret set TOANWOOD_DEPLOY_KEY --env production`. Bootstrap installs the
systemd units once. Subsequent deploys reload Caddy when its configuration
changes and restart it when its executable or CA bundle changes.

```bash
nix run . -- serve --allow-origin https://preview.example.org
```

Origins include the scheme, host and any nondefault port. The server
rejects wildcard origins, paths, public HTTP origins, and unexpected Host
headers. The listener stays on IPv4 loopback.

On the hosted page, click **Connect local audio**, grant Chrome local network
access if prompted, then approve the requesting origin in the localhost pairing
window. The hosted UI remembers the token for that server. If the UI server uses
Cross-Origin-Opener-Policy, allow the pairing popup to retain its opener. If it
sets a Content Security Policy, include `http://127.0.0.1:44100` in
`connect-src` along with `ws://127.0.0.1:44100`. On supported Chrome versions, the UI marks the fetch destination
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
`Content-Type: application/json`. Workspace downloads contain binary data.
Failures include an `error` string. Tabs receive rig, routing, playback, and diagnostic
snapshots over the WebSocket. The server checks the browser's exact origin at
upgrade and expects the bearer token as the first text frame. The token stays
out of the URL. WebSocket snapshots and mutation responses carry a `sequence`
so a delayed reply cannot replace newer state.

| Method and path | Result |
| --- | --- |
| `GET /hello` | Public discovery, including `app: "toanwood"` and `version: 1` |
| `GET /state` | Rig names, scenes, the selected graph and node captures, routing, levels, analysis and scan results |
| `GET /session` | Verify a previously paired bearer token |
| `GET /events` (WebSocket) | Authenticated stream of complete state snapshots |
| `GET /workspace` | Download the shared rigs and captures for use in the browser |
| `POST /workspace` | Merge browser rigs and captures and return the merged workspace |
| `GET /devices?backend=default` | Native backend names and the devices for the requested backend |
| `POST /control` | Apply a control action and return the updated state |
| `POST /capture?preset=0&scene=0&slot=1&node=amp&name=example.nam` | Import the raw NAM or WAV body into a graph node using `application/octet-stream` |
| `GET /catalog/session` | TONE3000 account and pending authorization status |
| `GET /catalog/trending` | Up to 10 trending TONE3000 tones for a signed-in account. Supply `gear` to filter by gear type |
| `POST /catalog/authorize` | Return the TONE3000 sign-in URL. Supply architecture to open the external picker, with an optional slot to restrict it |
| `POST /catalog/cancel`, `POST /catalog/signout` | Cancel authorization or remove the saved account |
| `GET /catalog/feed`, `/catalog/tone`, `/catalog/models` | Bounded catalog lists, tone details and model variants. Feed accepts an optional slot |
| `POST /catalog/apply` | Download and load a model using `preset`, `scene`, `node`, `slot`, `tone` and `model` IDs |

Control actions use an `action` field. They include `play`, `stop`, `route`
with a `config` object, `levels` with `input_db`, `output_db` and `muted`,
`rig` with `preset` and `scene`, `copy`, `rename`, `graph`,
`analysis`, `scan`, and `cancel_scan`. Use `graph` with `preset`, `scene`,
and a `graph` object containing `nodes` and `edges`. Graphs are directed and
acyclic with fixed `__input__` and `__output__` IDs. Each node can include an
`{x, y}` position. Changes to positions alone keep the playing graph intact.
Pass the latest `workspace_revision` as `expected_revision` when replacing a
graph so concurrent edits cannot overwrite newer changes.
Use `checkout` with `preset`, `scene`, `revision` and `expected_revision` to
make a saved revision active. State snapshots include the active rig's
revision IDs, parent IDs, labels and creation times in Unix milliseconds.
Revisions track audio graph and capture changes. Layout edits save separately.
Use `node` with imports and catalog operations to target an effect
instance. Use `slot=1` for NAM, `slot=2` for a cabinet IR, or `slot=3` for
a reverb IR. To create a node and load its capture in one operation, prefix
the raw capture with the graph JSON and supply its byte count as `graph_bytes`.
For a TONE3000 download, pass the optional `graph` in the JSON body.
The API transmits controls, files and measurements. Guitar capture, DSP and
playback stay on the machine running the audio server.

An authenticated snapshot advertises `workspace_sync` when the server has a
persistent workspace. The server keeps its selected rig. Each upload includes
`rigs` with names, graphs, timestamped histories, capture metadata keyed by
node ID, and any `baseline` from the last download. The server uses the baseline
to choose each active revision and retains the original
parent links from both histories. Capture descriptors reference an entry in
`files`, a required array of byte lengths for the capture data appended after
the manifest. Use an empty array when there are no captures. Historical
snapshots share entries with the active graph. Uploads and downloads start
with the UTF-8 manifest length as a four-byte little-endian integer. The
download manifest includes the workspace `revision`, current `preset`
and `scene`, and `rigs`.

## Starter tone library

Nix fetches the NAM and WAV attachments listed in
[the starter tone lock file](../deploy/starter-tones.json) and verifies each
SHA-256 digest. To update the library, publish the new files as GitHub Release
assets and update the pinned release URL, filenames, and digests.

The Nix build runs the Bazel-built tool over the embedded NAM metadata and WAV
RIFF INFO tags. The index includes gear categories for the NAM library. Caddy
serves the generated `/starter-tones/catalog.json` and
the selected capture at `/starter-tones/files/<sha256>.<ext>`. Both paths allow
cross-origin reads from ToanWood Local. Content-addressed files stay available
across releases for pickers that are already open.
