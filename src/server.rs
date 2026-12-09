//! Loopback HTTP control for the native guitar engine.
mod catalog;

use self::catalog::Catalog;
use crate::{
    session::Session,
    settings::{self, AudioSettings},
    workspace::{Stamp, Workspace},
};
use axum::{
    Router,
    body::{Body, to_bytes},
    extract::{
        Request, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode},
    response::Response,
    routing::get,
};
use directories::BaseDirs;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, Write},
    net::{Ipv4Addr, SocketAddrV4},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::Duration,
};
use toanwood::{
    Result,
    audio::{self, Config, scan},
    graph::Graph,
    preset::{CaptureImport, CaptureSource, IrImport, NamImport, RigSlot, SignalGraph},
};
use tokio::{net::TcpListener, sync::watch};
use url::Url;

const API: &str = "/api/v1";
const CAPTURE_LIMIT: usize = 32 * 1024 * 1024;
const JSON_LIMIT: usize = 256 * 1024;
const POLL: Duration = Duration::from_millis(40);
const STARTUP_GRACE: Duration = Duration::from_secs(45);
const RECONNECT_GRACE: Duration = Duration::from_secs(10);
const SLOTS: [RigSlot; 4] = [
    RigSlot::Nam,
    RigSlot::Nam,
    RigSlot::Cabinet,
    RigSlot::Reverb,
];

pub struct Options {
    pub port: u16,
    pub open_browser: bool,
    pub reuse_existing: bool,
    pub start_audio: bool,
    pub web_root: Option<PathBuf>,
    pub extra_origins: Vec<String>,
}

pub struct Setup {
    pub session: Session,
    pub settings: AudioSettings,
    pub workspace: Option<Workspace>,
    pub config: Config,
    pub preset: usize,
    pub scene: usize,
    pub input_db: f32,
    pub output_db: f32,
}

struct Native {
    setup: Setup,
    play: bool,
    pending: bool,
    search: Option<scan::Search>,
    reports: Vec<scan::InputReport>,
    search_status: Option<String>,
}

#[derive(Deserialize)]
struct Target {
    preset: usize,
    scene: usize,
    slot: usize,
    node: String,
    graph: Option<SignalGraph>,
    expected_revision: Option<u64>,
    #[serde(default)]
    keep_size: bool,
}

impl Target {
    fn slot(&self) -> Result<RigSlot> {
        SLOTS
            .get(self.slot)
            .copied()
            .ok_or_else(|| "Unknown rig slot".into())
    }
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum Action {
    Play,
    Stop,
    Route {
        config: Config,
    },
    Levels {
        input_db: Option<f32>,
        output_db: Option<f32>,
        muted: Option<bool>,
    },
    Rig {
        preset: usize,
        scene: usize,
    },
    Copy {
        preset: usize,
    },
    Rename {
        preset: usize,
        name: String,
    },
    Graph {
        preset: usize,
        scene: usize,
        graph: SignalGraph,
        expected_revision: Option<u64>,
    },
    Analysis {
        enabled: bool,
        reference: f32,
    },
    Scan,
    CancelScan,
}

impl Native {
    fn stamp(&self) -> Stamp {
        Stamp {
            revision: self.setup.session.library.edit_revision(),
            preset: self.setup.preset,
            scene: self.setup.scene,
        }
    }

    fn tick(&mut self) {
        let stamp = self.stamp();
        let setup = &mut self.setup;
        setup.session.poll();
        if self.pending && !setup.session.busy() {
            self.pending = false;
            if self.play {
                setup
                    .session
                    .start(setup.preset, setup.scene, setup.config.clone());
            }
        }
        if let Some(workspace) = &mut setup.workspace {
            workspace.update(stamp, &setup.session.library);
        }
        let mut finished = false;
        if let Some(search) = &self.search {
            for event in search.events.try_iter() {
                match event {
                    scan::Event::Opening(name) => {
                        self.search_status = Some(format!("Opening {name}…"))
                    }
                    scan::Event::Listening { devices } => {
                        self.search_status = Some(format!("Listening to {devices} inputs…"))
                    }
                    scan::Event::Measured(report) => self.reports.push(report),
                    scan::Event::Warning(warning) => self.search_status = Some(warning),
                    scan::Event::Finished { cancelled } => {
                        self.search_status = Some(
                            if cancelled {
                                "Input scan canceled."
                            } else {
                                "Input scan complete."
                            }
                            .into(),
                        );
                        finished = true;
                    }
                }
            }
        }
        if finished {
            self.search = None;
        }
    }

    fn edit_graph_capture(
        &mut self,
        target: Target,
        capture: CaptureImport,
        source: Option<CaptureSource>,
        expected: Option<u64>,
    ) -> Result<()> {
        let slot = target.slot()?;
        let library = &mut self.setup.session.library;
        let mut candidate = (**library).clone();
        if let Some(graph) = target.graph {
            if target
                .expected_revision
                .is_some_and(|revision| revision != library.edit_revision())
            {
                return Err("The graph changed before the capture could be placed".into());
            }
            candidate.replace_graph(target.preset, target.scene, graph)?;
        }
        let node = candidate
            .graph(target.preset, target.scene)?
            .nodes
            .iter()
            .find(|node| node.id == target.node && node.capture_slot() == Some(slot))
            .ok_or("The capture effect no longer exists")?;
        if let Some(expected) = expected {
            let previous = candidate.node_capture(node).and_then(|(_, source)| source);
            if !previous.is_some_and(|old| {
                source
                    .as_ref()
                    .is_some_and(|new| old.tone_id == new.tone_id)
                    && old.model.as_ref().is_some_and(|model| model.id == expected)
            }) {
                return Err("The capture changed while its variant was downloading".into());
            }
        }
        candidate.set_node_capture(
            target.preset,
            target.scene,
            &target.node,
            capture,
            source,
            expected.is_some() || target.keep_size,
        )?;
        Graph::new_mono_input(candidate.graph(target.preset, target.scene)?, &candidate)?;
        *library = Arc::new(candidate);
        self.pending |=
            self.play && (target.preset, target.scene) == (self.setup.preset, self.setup.scene);
        Ok(())
    }

    fn control(&mut self, action: Action) -> Result<()> {
        let setup = &mut self.setup;
        match action {
            Action::Play => {
                if !self.play || setup.session.active.is_none() {
                    self.pending = true;
                }
                self.play = true;
            }
            Action::Stop => {
                self.play = false;
                self.pending = false;
                setup.session.stop();
            }
            Action::Route { config } => {
                config.validate()?;
                if config != setup.config {
                    setup.config = config;
                    self.pending |= self.play;
                }
            }
            Action::Levels {
                input_db,
                output_db,
                muted,
            } => {
                if input_db.is_some_and(|value| !(-36.0..=24.0).contains(&value))
                    || output_db.is_some_and(|value| !(-60.0..=6.0).contains(&value))
                {
                    return Err("Audio gain is outside the supported range".into());
                }
                if let Some(input_db) = input_db {
                    setup.input_db = input_db;
                    setup.session.controls.set_input(input_db);
                }
                if let Some(output_db) = output_db {
                    setup.output_db = output_db;
                    setup.session.controls.set_output(output_db);
                }
                if let Some(muted) = muted {
                    setup.session.controls.mute.store(muted, Ordering::Relaxed);
                }
            }
            Action::Rig { preset, scene } => {
                setup.session.library.graph(preset, scene)?;
                self.pending |= self.play && (setup.preset != preset || setup.scene != scene);
                setup.preset = preset;
                setup.scene = scene;
            }
            Action::Copy { preset } => {
                setup.preset = Arc::make_mut(&mut setup.session.library).copy_rig(preset)?;
                setup.scene = 0;
                self.pending |= self.play;
            }
            Action::Rename { preset, name } => {
                Arc::make_mut(&mut setup.session.library).rename_rig(preset, &name)?
            }
            Action::Graph {
                preset,
                scene,
                graph,
                expected_revision,
            } => {
                if expected_revision
                    .is_some_and(|revision| revision != setup.session.library.edit_revision())
                {
                    return Err("Another tab changed the rig. Try the edit again.".into());
                }
                let changed = Arc::make_mut(&mut setup.session.library)
                    .replace_graph(preset, scene, graph)?;
                self.pending |=
                    changed && self.play && (preset, scene) == (setup.preset, setup.scene);
            }
            Action::Analysis { enabled, reference } => {
                if !(400.0..=480.0).contains(&reference) {
                    return Err("Tuning reference must be 400–480 Hz".into());
                }
                setup
                    .session
                    .controls
                    .analysis
                    .reference_hz
                    .store(reference.to_bits(), Ordering::Relaxed);
                setup.session.controls.analysis.set_enabled(enabled);
            }
            Action::Scan => {
                if self.search.is_none() {
                    self.reports.clear();
                    self.search_status = Some("Finding capture devices…".into());
                    self.search = Some(scan::Search::start()?);
                }
            }
            Action::CancelScan => {
                if let Some(search) = &self.search {
                    search.cancel();
                }
            }
        }
        self.save_settings(false);
        self.tick();
        Ok(())
    }

    fn save_settings(&mut self, closing: bool) {
        self.setup.settings.remember(
            &self.setup.config,
            self.setup.input_db,
            self.setup.output_db,
            self.setup.session.controls.mute.load(Ordering::Relaxed),
            closing,
        );
    }

    fn state(&self) -> Value {
        let Setup {
            session,
            config,
            preset,
            scene,
            input_db,
            output_db,
            workspace,
            settings,
        } = &self.setup;
        let library = &session.library;
        let racks = library.presets.iter().map(|rig| json!({
            "name": rig.name, "scenes": rig.scenes.iter().map(|s| &s.title).collect::<Vec<_>>()
        })).collect::<Vec<_>>();
        let analysis = &session.controls.analysis;
        let reading = analysis.reading();
        let graph = library.graph(*preset, *scene).ok();
        let graph_captures: serde_json::Map<String, Value> = graph
            .into_iter()
            .flat_map(|g| &g.nodes)
            .filter_map(|node| {
                library.node_capture(node).map(|(size, source)| {
                    (
                        node.id.clone(),
                        json!({"name": node.label, "size": size, "source": source}),
                    )
                })
            })
            .collect();
        json!({
            "workspace_revision": library.edit_revision(),
            "config": config, "backend": config.backend_name().ok(), "requested": self.play,
            "busy": session.busy() || self.pending, "playing": session.active.is_some(),
            "error": session.error, "storage_error": workspace.as_ref().and_then(|w| w.error.as_ref()).or(settings.error.as_ref()),
            "input_db": input_db, "output_db": output_db, "muted": session.controls.mute.load(Ordering::Relaxed),
            "preset": preset, "scene": scene, "rigs": racks,
            "graph": graph, "graph_captures": graph_captures,
            "rig_revision": library.revision(*preset, *scene),
            "meters": session.active.as_ref().map(|a| a.meters.snapshot()),
            "active_config": session.active.as_ref().map(|a| &a.config),
            "active_rig": session.active.as_ref().map(|a| json!({"preset":a.preset, "scene":a.scene, "revision":a.revision})),
            "analysis": {
                "enabled": analysis.enabled(), "reference": analysis.reference(),
                "signal": reading.is_some_and(|r| r.signal),
                "pitch": reading.and_then(|r| r.pitch).map(|p| json!({"hz": p.hz, "midi": p.midi, "cents": p.cents})),
                "chord": reading.and_then(|r| r.chord).map(|c| c.name()),
                "chroma": reading.map(|r| r.chroma),
            },
            "scan": {"running": self.search.is_some(), "reports": self.reports, "status": self.search_status},
        })
    }

    fn finish(&mut self) -> bool {
        self.save_settings(true);
        let audio_closed = self.setup.session.shutdown();
        let stamp = self.stamp();
        if let Some(workspace) = &mut self.setup.workspace {
            workspace.finish(stamp, &self.setup.session.library);
        }
        audio_closed
    }
}

struct App {
    events: watch::Sender<Arc<str>>,
    connections: watch::Sender<Connections>,
    sequence: AtomicU64,
    native: Mutex<Native>,
    device_probe: Mutex<()>,
    catalog: Catalog,
    port: u16,
    origins: HashSet<String>,
    web_root: Option<PathBuf>,
    token: String,
}

#[derive(Clone, Copy, Default)]
struct Connections {
    tabs: usize,
    opened: bool,
}

struct ConnectedTab(watch::Sender<Connections>);

impl ConnectedTab {
    fn new(connections: &watch::Sender<Connections>) -> Self {
        connections.send_modify(|state| {
            state.opened = true;
            state.tabs += 1;
        });
        Self(connections.clone())
    }
}

impl Drop for ConnectedTab {
    fn drop(&mut self) {
        self.0.send_modify(|state| state.tabs -= 1);
    }
}

async fn wait_for_idle(
    mut connections: watch::Receiver<Connections>,
    startup: Duration,
    reconnect: Duration,
) {
    loop {
        let state = *connections.borrow_and_update();
        if state.tabs > 0 {
            if connections.changed().await.is_err() {
                return;
            }
        } else {
            let grace = if state.opened { reconnect } else { startup };
            tokio::select! {
                biased;
                changed = connections.changed() => if changed.is_err() { return; },
                _ = tokio::time::sleep(grace) => return,
            }
        }
    }
}

type HttpResponse = Response;

fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok()
}

fn add_header(response: &mut HttpResponse, name: &'static str, value: &str) {
    if let Ok(value) = HeaderValue::from_str(value) {
        response
            .headers_mut()
            .insert(HeaderName::from_static(name), value);
    }
}

fn bytes(status: u16, mime: &str, data: Vec<u8>) -> HttpResponse {
    let mut response = Response::new(Body::from(data));
    *response.status_mut() = StatusCode::from_u16(status).expect("valid HTTP status");
    add_header(&mut response, "content-type", mime);
    add_header(&mut response, "x-content-type-options", "nosniff");
    add_header(&mut response, "cache-control", "no-store");
    response
}

fn embedded_asset(name: &str) -> Option<&'static [u8]> {
    macro_rules! files {
        ($($file:literal),+ $(,)?) => {
            match name {
                $($file => Some(include_bytes!(concat!(env!("TOANWOOD_WEB_ROOT"), "/", $file))),)+
                _ => None,
            }
        };
    }
    files!(
        "index.html",
        "app.js",
        "app.css",
        "pair.js",
        "tone3000-callback.js",
        "style.css",
        "worklet.js",
        "browser_dsp.wasm",
        "starter-overdrive.nam",
        "tone3000-logo.png",
        "tone3000-callback.html",
        "LICENSE",
        "THIRD_PARTY_NOTICES.md",
    )
}

fn response(status: u16, value: Value) -> HttpResponse {
    bytes(
        status,
        "application/json",
        serde_json::to_vec(&value).expect("encode response"),
    )
}

fn failure(status: u16, message: impl ToString) -> HttpResponse {
    response(status, json!({"error": message.to_string()}))
}

fn json_body<T: DeserializeOwned>(data: &[u8]) -> Result<T> {
    Ok(serde_json::from_slice(data)?)
}

async fn http(State(app): State<Arc<App>>, request: Request) -> HttpResponse {
    let (parts, body) = request.into_parts();
    let origin = header(&parts.headers, "origin");
    if !app.accepts(&parts.headers) {
        return failure(403, "This origin cannot access ToanWood.");
    }

    let path = parts.uri.path();
    let api = path.strip_prefix(API);
    let mut reply = async {
        if parts.method == Method::OPTIONS && api.is_some() {
            return bytes(204, "text/plain", vec![]);
        }
        if api.is_some_and(|path| !matches!(path, "/hello" | "/bootstrap"))
            && !app.authorized(&parts.headers)
        {
            return failure(401, "Connect to the local audio server first.");
        }
        if parts.method == Method::GET && matches!(api, Some("/hello" | "/bootstrap" | "/session"))
        {
            return app.route(
                Method::GET,
                path,
                parts.uri.query().unwrap_or_default(),
                &parts.headers,
                &[],
            );
        }
        let limit = match (parts.method.clone(), api) {
            (Method::POST, Some("/capture")) => {
                Some((CAPTURE_LIMIT + JSON_LIMIT, "application/octet-stream"))
            }
            (Method::POST, Some(_)) => Some((JSON_LIMIT, "application/json")),
            _ => None,
        };
        let data = if let Some((limit, mime)) = limit {
            if !header(&parts.headers, "content-type")
                .is_some_and(|type_| type_.split(';').next() == Some(mime))
            {
                return failure(400, format!("Expected {mime}"));
            }
            match tokio::time::timeout(Duration::from_secs(60), to_bytes(body, limit)).await {
                Ok(Ok(data)) => data,
                _ => {
                    return failure(
                        400,
                        "Could not read the request body within its size and time limits.",
                    );
                }
            }
        } else {
            Default::default()
        };
        let method = parts.method.clone();
        let uri = parts.uri.clone();
        let headers = parts.headers.clone();
        tokio::task::spawn_blocking(move || {
            app.route(
                method,
                uri.path(),
                uri.query().unwrap_or_default(),
                &headers,
                &data,
            )
        })
        .await
        .unwrap_or_else(|_| failure(500, "Local request failed."))
    }
    .await;
    add_header(
        &mut reply,
        "vary",
        "Origin, Access-Control-Request-Private-Network",
    );
    if let Some(origin) = origin {
        add_header(&mut reply, "access-control-allow-origin", origin);
        if parts.method == Method::OPTIONS {
            add_header(
                &mut reply,
                "access-control-allow-methods",
                "GET, POST, OPTIONS",
            );
            add_header(
                &mut reply,
                "access-control-allow-headers",
                "Authorization, Content-Type, X-ToanWood-Client",
            );
            if header(&parts.headers, "access-control-request-private-network") == Some("true") {
                add_header(&mut reply, "access-control-allow-private-network", "true");
            }
            add_header(&mut reply, "access-control-max-age", "300");
        }
    }
    reply
}

async fn events(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    socket: WebSocketUpgrade,
) -> Response {
    if !app.accepts(&headers) || header(&headers, "origin").is_none() {
        return failure(403, "This origin cannot connect to ToanWood.");
    }
    socket
        .max_message_size(256)
        .max_frame_size(256)
        .on_upgrade(move |socket| send_events(app, socket))
}

async fn send_events(app: Arc<App>, mut socket: WebSocket) {
    let token = tokio::time::timeout(Duration::from_secs(5), socket.recv()).await;
    if !matches!(token, Ok(Some(Ok(Message::Text(ref token)))) if secret_eq(token.as_str(), &app.token))
    {
        return;
    }
    let _tab = ConnectedTab::new(&app.connections);
    let mut states = app.events.subscribe();
    loop {
        let state = states.borrow_and_update().clone();
        if !matches!(
            tokio::time::timeout(
                Duration::from_secs(5),
                socket.send(Message::text(state.as_ref()))
            )
            .await,
            Ok(Ok(()))
        ) {
            return;
        }
        loop {
            tokio::select! {
                change = states.changed() => {
                    if change.is_err() { return; }
                    break;
                }
                message = socket.recv() => match message {
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => (),
                    _ => return,
                }
            }
        }
    }
}

impl App {
    fn allows_host(&self, host: &str) -> bool {
        host == format!("127.0.0.1:{}", self.port) || host == format!("localhost:{}", self.port)
    }

    fn accepts(&self, headers: &HeaderMap) -> bool {
        header(headers, "host").is_some_and(|host| self.allows_host(host))
            && (!headers.contains_key("origin")
                || header(headers, "origin").is_some_and(|origin| self.origins.contains(origin)))
    }

    fn authorized(&self, headers: &HeaderMap) -> bool {
        header(headers, "authorization")
            .and_then(|value| value.strip_prefix("Bearer "))
            .is_some_and(|value| secret_eq(value, &self.token))
    }

    fn publish(&self, native: &Native) -> Value {
        let mut state = native.state();
        state["sequence"] = json!(self.sequence.fetch_add(1, Ordering::Relaxed));
        self.events.send_replace(Arc::from(state.to_string()));
        state
    }

    fn route(
        &self,
        method: Method,
        path: &str,
        query: &str,
        headers: &HeaderMap,
        data: &[u8],
    ) -> HttpResponse {
        let params: HashMap<_, _> = url::form_urlencoded::parse(query.as_bytes())
            .into_owned()
            .collect();
        match (method, path.strip_prefix(API)) {
            (Method::GET, Some("/hello")) => response(200, json!({"app":"toanwood","version":1})),
            (Method::GET, Some("/bootstrap")) => {
                // A cross-origin caller cannot forge Fetch Metadata.
                let same_site = header(headers, "sec-fetch-site") == Some("same-origin");
                let explicit = header(headers, "x-toanwood-client") == Some("1");
                let trusted_pair = params
                    .get("origin")
                    .is_none_or(|o| self.origins.contains(o));
                if same_site && explicit && trusted_pair {
                    response(200, json!({"token": self.token}))
                } else {
                    failure(403, "Open the local ToanWood page to pair.")
                }
            }
            (method, Some(api_path)) => match self.api(method, api_path, &params, data) {
                Ok(value) => response(200, value),
                Err(error) => failure(400, error),
            },
            (Method::GET, None) if path == "/pair" => {
                if params
                    .get("origin")
                    .is_some_and(|o| self.origins.contains(o))
                {
                    let mut reply = bytes(
                        200,
                        "text/html; charset=utf-8",
                        include_bytes!("server/pair.html").to_vec(),
                    );
                    add_header(&mut reply, "x-frame-options", "DENY");
                    add_header(
                        &mut reply,
                        "content-security-policy",
                        "frame-ancestors 'none'; base-uri 'none'; object-src 'none'",
                    );
                    reply
                } else {
                    failure(
                        403,
                        "Approve this exact origin in the server configuration first.",
                    )
                }
            }
            (Method::GET | Method::HEAD, None) => asset(
                self.web_root.as_deref(),
                if path == "/" {
                    "index.html"
                } else {
                    path.trim_start_matches('/')
                },
            ),
            _ => failure(404, "Not found"),
        }
    }

    fn api(
        &self,
        method: Method,
        path: &str,
        params: &HashMap<String, String>,
        data: &[u8],
    ) -> Result<Value> {
        let param = |name: &str| params.get(name).map(String::as_str).unwrap_or_default();
        match (method, path) {
            (Method::GET, "/state") => Ok(self.native.lock().unwrap().state()),
            (Method::GET, "/session") => Ok(json!({})),
            (Method::GET, "/devices") => {
                // A device backend can stall during enumeration. Leave other workers available.
                let _probe = self
                    .device_probe
                    .try_lock()
                    .map_err(|_| "Audio devices are already being checked")?;
                let backend = if param("backend").is_empty() {
                    "default"
                } else {
                    param("backend")
                };
                Ok(json!({"backends": audio::backends(), "devices": audio::devices(backend)?}))
            }
            (Method::POST, "/control") => {
                let action = json_body(data)?;
                let mut native = self.native.lock().unwrap();
                native.control(action)?;
                Ok(self.publish(&native))
            }
            (Method::POST, "/capture") => {
                let graph_bytes = params
                    .get("graph_bytes")
                    .map(|value| value.parse::<usize>())
                    .transpose()?
                    .unwrap_or(0);
                if graph_bytes > JSON_LIMIT {
                    return Err("Capture graph is too large".into());
                }
                if data.len() > CAPTURE_LIMIT + graph_bytes {
                    return Err("Capture file exceeds 32 MiB".into());
                }
                let (graph, data) = data
                    .split_at_checked(graph_bytes)
                    .ok_or("Missing capture graph")?;
                let target = Target {
                    preset: param("preset").parse()?,
                    scene: param("scene").parse()?,
                    slot: param("slot").parse()?,
                    node: params
                        .get("node")
                        .filter(|id| !id.is_empty())
                        .ok_or("A capture needs a node")?
                        .clone(),
                    graph: if graph.is_empty() {
                        None
                    } else {
                        Some(serde_json::from_slice(graph)?)
                    },
                    expected_revision: params
                        .get("expected_revision")
                        .map(|value| value.parse())
                        .transpose()?,
                    keep_size: param("keep_size") == "true",
                };
                let name = param("name");
                if name.is_empty() || name.len() > 1024 {
                    return Err("A capture needs a file name".into());
                }
                let capture = if let Some(kind) = target.slot()?.ir() {
                    CaptureImport::Ir(IrImport::read(name, kind, data)?)
                } else {
                    CaptureImport::Nam(NamImport::read(name, data)?)
                };
                let mut native = self.native.lock().unwrap();
                native.edit_graph_capture(target, capture, None, None)?;
                Ok(self.publish(&native))
            }
            (Method::POST, "/catalog/apply") => {
                let requested: catalog::Apply = json_body(data)?;
                let (capture, source) = self.catalog.download(&requested)?;
                let mut native = self.native.lock().unwrap();
                native.edit_graph_capture(
                    requested.target,
                    capture,
                    Some(source),
                    requested.expected_model,
                )?;
                Ok(self.publish(&native))
            }
            (method, path) if path.starts_with("/catalog/") => {
                self.catalog.api(method, path, params, data)
            }
            _ => Err("Unknown API method or path".into()),
        }
    }
}

fn asset(web_root: Option<&std::path::Path>, name: &str) -> HttpResponse {
    if name.starts_with('.')
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    {
        return failure(404, "Not found");
    }
    let mime = match name.rsplit('.').next() {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("png") => "image/png",
        Some("wasm") => "application/wasm",
        Some("nam") => "application/octet-stream",
        Some("LICENSE" | "md") => "text/plain; charset=utf-8",
        _ => return failure(404, "Not found"),
    };
    let data = match web_root {
        Some(root) => fs::read(root.join(name)).ok(),
        None => embedded_asset(name).map(<[u8]>::to_vec),
    };
    match data {
        Some(data) => {
            let mut reply = bytes(200, mime, data);
            add_header(&mut reply, "x-frame-options", "DENY");
            add_header(
                &mut reply,
                "content-security-policy",
                "frame-ancestors 'none'; base-uri 'none'; object-src 'none'",
            );
            reply
        }
        None if name == "index.html" => bytes(
            503,
            "text/plain; charset=utf-8",
            b"The specified web UI directory does not contain index.html.".to_vec(),
        ),
        None => failure(404, "Not found"),
    }
}

fn secret_eq(value: &str, secret: &str) -> bool {
    value.len() == secret.len()
        && value
            .bytes()
            .zip(secret.bytes())
            .fold(0, |diff, (a, b)| diff | (a ^ b))
            == 0
}

fn api_token() -> Result<String> {
    let path = BaseDirs::new().map(|dirs| dirs.config_dir().join("toanwood/local-api-token"));
    if let Some(value) = path.as_ref().and_then(|path| fs::read_to_string(path).ok()) {
        let value = value.trim();
        if value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(value.into());
        }
    }
    let mut random = [0; 32];
    getrandom::fill(&mut random).map_err(|_| "Could not generate the local API token")?;
    let token: String = random.into_iter().map(|b| format!("{b:02x}")).collect();
    if let Some(path) = path {
        settings::write_private_file(&path, |file| Ok(writeln!(file, "{token}")?))?;
    }
    Ok(token)
}

fn origins(port: u16, extra: Vec<String>) -> Result<HashSet<String>> {
    let mut allowed = HashSet::from([
        "https://toanwood.com".into(),
        "https://www.toanwood.com".into(),
        "http://127.0.0.1:8080".into(),
        "http://localhost:8080".into(),
        format!("http://127.0.0.1:{port}"),
        format!("http://localhost:{port}"),
    ]);
    for origin in extra {
        let url = Url::parse(&origin)?;
        let origin_value = url.origin().ascii_serialization();
        let loopback = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
        if origin != origin_value
            || !(url.scheme() == "https" || url.scheme() == "http" && loopback)
        {
            return Err(
                "Allowed origins must be exact HTTPS origins or loopback HTTP origins".into(),
            );
        }
        allowed.insert(origin);
    }
    Ok(allowed)
}

fn is_running(port: u16) -> bool {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_millis(250)))
        .max_redirects(0)
        .proxy(None)
        .build()
        .into();
    for _ in 0..8 {
        if let Ok(mut response) = agent
            .get(format!("http://127.0.0.1:{port}/api/v1/hello"))
            .call()
            && let Ok(body) = response
                .body_mut()
                .with_config()
                .limit(1024)
                .read_to_string()
            && let Ok(identity) = serde_json::from_str::<Value>(&body)
            && identity == json!({"app":"toanwood","version":1})
        {
            return true;
        }
        thread::sleep(Duration::from_millis(100));
    }
    false
}

fn open_local_ui(address: &str) {
    if let Err(error) = webbrowser::open(address) {
        eprintln!("Open {address} in your browser. {error}");
    }
}

pub fn run(mut setup: Setup, options: Options) -> Result<()> {
    let listener =
        match std::net::TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, options.port)) {
            Ok(listener) => listener,
            Err(error)
                if options.reuse_existing
                    && error.kind() == io::ErrorKind::AddrInUse
                    && is_running(options.port) =>
            {
                if options.open_browser {
                    open_local_ui(&format!("http://127.0.0.1:{}/", options.port));
                }
                return Ok(());
            }
            Err(error) => return Err(error.into()),
        };
    let port = listener.local_addr()?.port();
    listener.set_nonblocking(true)?;
    let stamp = Stamp {
        revision: setup.session.library.edit_revision(),
        preset: setup.preset,
        scene: setup.scene,
    };
    if let Some(workspace) = &mut setup.workspace {
        workspace.begin(stamp);
    }
    let app = Arc::new(App {
        events: watch::channel(Arc::from("")).0,
        connections: watch::channel(Connections::default()).0,
        sequence: AtomicU64::new(1),
        native: Mutex::new(Native {
            setup,
            play: options.start_audio,
            pending: options.start_audio,
            search: None,
            reports: vec![],
            search_status: None,
        }),
        device_probe: Mutex::new(()),
        catalog: Catalog::new(),
        port,
        origins: origins(port, options.extra_origins)?,
        web_root: options.web_root,
        token: api_token()?,
    });
    app.publish(&app.native.lock().unwrap());
    let (shutdown, mut stopped) = watch::channel(false);
    ctrlc::set_handler(move || {
        let _ = shutdown.send(true);
    })?;
    let runtime = runtime()?;
    let address = format!("http://127.0.0.1:{port}/");
    println!("ToanWood is available at {address}");
    if options.open_browser {
        open_local_ui(&address);
    }
    let result = runtime.block_on(async {
        let listener = TcpListener::from_std(listener)?;
        let state = Arc::clone(&app);
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(POLL);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut ticks = 0;
            loop {
                ticker.tick().await;
                if let Ok(mut native) = state.native.try_lock() {
                    native.tick();
                    if ticks % 3 == 0 {
                        state.publish(&native);
                    }
                    ticks += 1;
                }
            }
        });
        let router = Router::new()
            .route("/api/v1/events", get(events))
            .fallback(http)
            .with_state(Arc::clone(&app));
        tokio::select! {
            result = axum::serve(listener, router) => result,
            _ = stopped.changed() => Ok(()),
            _ = wait_for_idle(app.connections.subscribe(), STARTUP_GRACE, RECONNECT_GRACE) => {
                println!("No tabs are connected. Stopping ToanWood Local.");
                Ok(())
            },
        }
    });
    runtime.shutdown_timeout(Duration::from_millis(100));
    let audio_closed = app.native.lock().unwrap().finish();
    app.catalog.cancel();
    if !audio_closed {
        eprintln!("The audio backend did not close in time. Exiting ToanWood.");
        // Exit handlers in the driver can also block if the audio worker
        // is stuck. The workspace and routing have already been saved.
        #[cfg(unix)]
        {
            unsafe extern "C" {
                fn _exit(status: i32) -> !;
            }
            // SAFETY: POSIX _exit terminates the entire process and never returns.
            unsafe { _exit(0) }
        }
        #[cfg(not(unix))]
        std::process::exit(0);
    }
    result.map_err(Into::into)
}

fn runtime() -> io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(16)
        .enable_all()
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn idle_shutdown_waits_for_the_last_tab_and_allows_reconnects() {
        let (connections, changes) = watch::channel(Connections::default());
        let first = ConnectedTab::new(&connections);
        let second = ConnectedTab::new(&connections);
        let grace = Duration::from_millis(100);
        let mut shutdown = tokio::spawn(wait_for_idle(changes, Duration::from_secs(1), grace));
        drop(first);
        assert!(
            tokio::time::timeout(grace * 2, &mut shutdown)
                .await
                .is_err()
        );
        drop(second);
        assert!(
            tokio::time::timeout(grace / 3, &mut shutdown)
                .await
                .is_err()
        );
        let reconnect = ConnectedTab::new(&connections);
        assert!(
            tokio::time::timeout(grace * 2, &mut shutdown)
                .await
                .is_err()
        );
        drop(reconnect);
        tokio::time::timeout(grace * 3, shutdown)
            .await
            .unwrap()
            .unwrap();
    }

    #[test]
    fn native_state_contract() {
        let config = Config::default();
        let mut library = toanwood::preset::Library::starter_workspace().unwrap();
        library.new_rig();
        let mut session = Session::new(library, 3.0, -10.0).unwrap();
        session.active = Some(crate::session::Active {
            preset: 0,
            scene: 0,
            config: config.clone(),
            revision: 12,
            meters: Arc::default(),
        });
        let mut settings = AudioSettings::open(None);
        settings.error = None;
        let mut native = Native {
            setup: Setup {
                session,
                settings,
                workspace: None,
                config,
                preset: 1,
                scene: 0,
                input_db: 3.0,
                output_db: -10.0,
            },
            play: true,
            pending: false,
            search: None,
            reports: vec![],
            search_status: None,
        };
        native
            .control(Action::Levels {
                input_db: None,
                output_db: None,
                muted: Some(true),
            })
            .unwrap();
        native.pending = true;
        let mut snapshot = native.state();
        snapshot["backend"] = Value::Null; // Depends on which backends are available on the test machine.
        let fixture: Value =
            serde_json::from_str(include_str!("../tests/data/native-state.json")).unwrap();
        assert!(
            snapshot == fixture,
            "Native state fixture:\n{}",
            serde_json::to_string_pretty(&snapshot).unwrap()
        );
    }

    #[test]
    fn allowed_origins_are_exact_and_secure() {
        let list = origins(44100, vec!["https://preview.example.net".into()]).unwrap();
        assert!(list.contains("https://www.toanwood.com"));
        assert!(list.contains("http://127.0.0.1:44100"));
        assert!(!list.contains("https://toanwood.com.example.net"));
        assert!(origins(44100, vec!["http://example.net".into()]).is_err());
        assert!(origins(44100, vec!["https://example.net/path".into()]).is_err());
    }
}
