use crate::settings::write_private_json;
use axum::{
    Router,
    http::{HeaderMap, StatusCode, Uri, header},
    response::{IntoResponse, Response as AxumResponse},
    routing::get,
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use directories::BaseDirs;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{
    fmt, fs,
    io::ErrorKind,
    net::{Ipv4Addr, TcpListener},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use toanwood::{
    Result,
    preset::{CaptureImport, CaptureSource, IrImport, IrKind, NamImport, RigSlot, SourceModel},
};
use ureq::{Agent, Body, http::Response};
use url::Url;

pub const DEFAULT_CLIENT_ID: &str = "t3k_pub_dKgKYuVHFT_jXyTgeFjuz5gQbvfpH1Ha";
const API: &str = "https://www.tone3000.com/api/v1";
const CALLBACK: &str = "/oauth/callback";
const AUTH_COMPLETE: &str = concat!(
    r#"<!doctype html>
<meta charset="utf-8"><title>Return to ToanWood</title>
<p>Done. You can close this tab and return to ToanWood.</p>
<script type="module">"#,
    include_str!(concat!(env!("TOANWOOD_WEB_ROOT"), "/oauth-complete.js")),
    "</script>",
);

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Architecture {
    A1,
    #[default]
    A2,
}
impl Architecture {
    fn parameter(self) -> &'static str {
        match self {
            Self::A1 => "1",
            Self::A2 => "2",
        }
    }
}

fn catalog_gears(slot: RigSlot) -> &'static [&'static str] {
    match slot {
        RigSlot::Nam => &["amp", "amp-cab", "pedal"],
        RigSlot::Cabinet => &["cab"],
        RigSlot::Reverb => &["space"],
    }
}

fn catalog_format(slot: RigSlot) -> &'static str {
    if slot.ir().is_some() { "ir" } else { "nam" }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Feed {
    #[default]
    Trending,
    Latest,
    Favorites,
    Created,
    Downloaded,
}
impl Feed {
    fn endpoint(self, page: usize, slot: Option<RigSlot>) -> String {
        let name = match self {
            Self::Trending => return "/tones/trending".into(),
            Self::Latest => return "/tones/latest".into(),
            Self::Favorites => "favorited",
            Self::Created => "created",
            Self::Downloaded => "downloaded",
        };
        let mut path = format!("/tones/{name}?page={page}&page_size=100");
        // The API accepts one gear. Amp slots accept both heads and full rigs,
        // so preserve the feed's ordering and filter those results locally.
        if let Some([gear]) = slot.map(catalog_gears) {
            path.push_str("&gear=");
            path.push_str(gear);
        }
        path
    }
}

#[derive(Clone, Deserialize, Serialize)]
pub struct User {
    pub username: String,
    pub avatar_url: Option<String>,
    #[serde(default)]
    pub url: String,
}
#[derive(Clone, Deserialize, Serialize)]
pub struct Tone {
    pub id: u64,
    pub title: String,
    pub description: Option<String>,
    pub user: User,
    pub gear: String,
    pub format: String,
    pub license: String,
    pub images: Option<Vec<String>>,
    #[serde(default)]
    pub url: String,
}
impl Tone {
    pub fn capture_source(&self, model: &Model) -> CaptureSource {
        CaptureSource {
            provider: "TONE3000".into(),
            tone_id: self.id,
            title: self.title.clone(),
            creator: self.user.username.clone(),
            license: self.license.clone(),
            tone_url: source_url(&self.url),
            model: Some(SourceModel {
                id: model.id,
                name: model.name.clone(),
                download_url: source_url(&model.model_url),
            }),
        }
    }

    pub fn ir_kind(&self) -> Option<IrKind> {
        if self.format != "ir" {
            return None;
        }
        Some(if self.gear == "space" {
            IrKind::Reverb
        } else {
            IrKind::Cabinet
        })
    }
    pub fn fits(&self, slot: RigSlot) -> bool {
        let gear = if self.gear == "full-rig" {
            "amp-cab"
        } else {
            &self.gear
        };
        self.format == catalog_format(slot)
            && (slot.ir().is_none() || catalog_gears(slot).contains(&gear))
    }
}
#[derive(Clone, Deserialize, Serialize)]
pub struct Model {
    pub id: u64,
    pub name: String,
    #[serde(skip_serializing)]
    model_url: String,
    #[serde(default)]
    pub tone_id: u64,
}
#[derive(Deserialize, Serialize)]
pub struct Page<T> {
    pub data: Vec<T>,
    #[serde(default)]
    pub total_pages: usize,
}
#[derive(Deserialize)]
struct Tokens {
    access_token: String,
    refresh_token: String,
    expires_in: u64,
}

#[derive(Clone)]
pub struct LoginStore(PathBuf);

impl LoginStore {
    pub fn find(client_id: &str) -> Option<Self> {
        let dirs = BaseDirs::new()?;
        let key = URL_SAFE_NO_PAD.encode(Sha256::digest(client_id.as_bytes()));
        let state = dirs.state_dir().unwrap_or_else(|| dirs.data_local_dir());
        Some(Self(
            state.join("toanwood").join(format!("tone3000-{key}.json")),
        ))
    }

    fn read(&self) -> Result<Option<String>> {
        match fs::read(&self.0) {
            Ok(data) => serde_json::from_slice(&data)
                .map(Some)
                .map_err(|_| "Could not read the saved TONE3000 login".into()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn save(&self, token: &str) -> Result<()> {
        write_private_json(&self.0, &token)
    }

    pub fn forget(&self) -> Result<()> {
        match fs::remove_file(&self.0) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.into()),
        }
    }
}

#[derive(Debug)]
pub struct ExpiredSignIn;

impl fmt::Display for ExpiredSignIn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TONE3000 sign-in expired. Sign in again.")
    }
}

impl std::error::Error for ExpiredSignIn {}

struct Session {
    tokens: Tokens,
    issued: Instant,
    store: Option<LoginStore>,
    login_error: Option<String>,
    expired: bool,
}

impl Session {
    fn save_login(&mut self) {
        self.login_error = self.store.as_ref().and_then(|store| {
            store
                .save(&self.tokens.refresh_token)
                .err()
                .map(|error| format!("Could not save TONE3000 sign-in: {error}"))
        });
    }

    fn refresh(&mut self, agent: &Agent, key: &str) -> Result<()> {
        match refresh_tokens(agent, key, &self.tokens.refresh_token) {
            Ok(tokens) => {
                self.tokens = tokens;
                self.issued = Instant::now();
                self.save_login();
                Ok(())
            }
            Err(error) => {
                if error.is::<ExpiredSignIn>() {
                    self.expired = true;
                    if let Some(store) = self.store.take() {
                        let _ = forget_expired(&store, &self.tokens.refresh_token);
                    }
                }
                Err(error)
            }
        }
    }
}

#[derive(Clone)]
pub struct Client {
    key: String,
    agent: Agent,
    session: Arc<Mutex<Session>>,
}

impl Client {
    fn new(key: String, agent: Agent, tokens: Tokens) -> Self {
        Self {
            key,
            agent,
            session: Arc::new(Mutex::new(Session {
                tokens,
                issued: Instant::now(),
                store: None,
                login_error: None,
                expired: false,
            })),
        }
    }

    pub fn restore(key: String, store: LoginStore) -> Result<Option<Self>> {
        Self::restore_with(key, store, refresh_tokens)
    }

    fn restore_with(
        key: String,
        store: LoginStore,
        refresh: impl FnOnce(&Agent, &str, &str) -> Result<Tokens>,
    ) -> Result<Option<Self>> {
        let Some(saved) = store.read()? else {
            return Ok(None);
        };
        let agent = agent(Duration::from_secs(25));
        match refresh(&agent, &key, &saved) {
            Ok(tokens) => Ok(Some(Self::new(key, agent, tokens))),
            Err(error) if error.is::<ExpiredSignIn>() => {
                forget_expired(&store, &saved)?;
                Err(error)
            }
            Err(error) => Err(error),
        }
    }

    pub fn remember(&self, store: LoginStore) {
        if let Ok(mut session) = self.session.lock() {
            session.store = Some(store);
            session.save_login();
        }
    }

    pub fn forget(&self) -> Result<()> {
        let mut session = self
            .session
            .lock()
            .map_err(|_| "TONE3000 session stopped")?;
        if let Some(store) = &session.store {
            store.forget()?;
        }
        session.store = None;
        Ok(())
    }

    pub fn login_error(&self) -> Option<String> {
        self.session.try_lock().ok()?.login_error.clone()
    }

    pub fn expired(&self) -> bool {
        self.session.try_lock().is_ok_and(|session| session.expired)
    }

    pub fn user(&self) -> Result<User> {
        self.get("/user")
    }
    pub fn trending(&self, gear: Option<&str>) -> Result<Page<Tone>> {
        match gear {
            None | Some("") => self.get("/tones/trending"),
            Some(gear @ ("amp" | "amp-cab" | "pedal" | "outboard" | "cab" | "space" | "experimental")) => {
                self.get(&format!("/tones/trending?gear={gear}"))
            }
            _ => Err("Unknown TONE3000 gear category".into()),
        }
    }
    pub fn feed(&self, feed: Feed, page: usize, slot: Option<RigSlot>) -> Result<Page<Tone>> {
        let mut result: Page<Tone> = if let (Feed::Trending, Some(slot)) = (feed, slot) {
            let mut data = Vec::new();
            for gear in catalog_gears(slot) {
                let response = self.trending(Some(gear))?;
                data.extend(response.data);
            }
            Page {
                data,
                total_pages: 1,
            }
        } else {
            self.get(&feed.endpoint(page, slot))?
        };
        result.data.retain(|tone| match slot {
            Some(slot) => tone.fits(slot),
            None => {
                tone.format == "nam" || tone.fits(RigSlot::Cabinet) || tone.fits(RigSlot::Reverb)
            }
        });
        Ok(result)
    }
    pub fn tone(&self, id: u64) -> Result<Tone> {
        let tone: Tone = self.get(&format!("/tones/{id}"))?;
        if tone.format != "nam" && tone.format != "ir" {
            return Err("This tone pack format is unsupported".into());
        }
        Ok(tone)
    }
    pub fn models(
        &self,
        tone: &Tone,
        architecture: Architecture,
        page: usize,
    ) -> Result<Page<Model>> {
        self.model_page(tone, architecture, page, 300)
    }
    pub fn model(&self, id: u64) -> Result<Model> {
        self.get(&format!("/models/{id}"))
    }
    fn model_page(
        &self,
        tone: &Tone,
        architecture: Architecture,
        page: usize,
        page_size: usize,
    ) -> Result<Page<Model>> {
        let mut path = format!(
            "/models?tone_id={}&page={page}&page_size={page_size}",
            tone.id
        );
        if tone.ir_kind().is_none() {
            path.push_str("&architecture=");
            path.push_str(architecture.parameter());
        }
        self.get(&path)
    }
    pub fn download(&self, tone: &Tone, model: &Model) -> Result<CaptureImport> {
        let url = Url::parse(&model.model_url)
            .ok()
            .filter(public_https)
            .ok_or("Invalid TONE3000 download address")?;
        let mut response = self.authorized(url.as_str())?;
        let name = format!("{} · {}", tone.title, model.name);
        let body = response.body_mut().as_reader();
        if let Some(kind) = tone.ir_kind() {
            return Ok(CaptureImport::Ir(IrImport::read(&name, kind, body)?));
        }
        Ok(CaptureImport::Nam(NamImport::read(&name, body)?))
    }
    fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        read_json(self.authorized(&format!("{API}{path}"))?)
    }
    fn authorized(&self, url: &str) -> Result<Response<Body>> {
        let send = |token: &str| {
            self.agent
                .get(url)
                .header("Authorization", format!("Bearer {token}"))
                .call()
        };
        let token = {
            let mut session = self
                .session
                .lock()
                .map_err(|_| "TONE3000 session stopped")?;
            if session.expired {
                return Err(ExpiredSignIn.into());
            }
            if session.issued.elapsed().as_secs() >= session.tokens.expires_in.saturating_sub(30) {
                session.refresh(&self.agent, &self.key)?;
            }
            session.tokens.access_token.clone()
        };
        match send(&token) {
            Err(ureq::Error::StatusCode(401)) => {
                let fresh = {
                    let mut session = self
                        .session
                        .lock()
                        .map_err(|_| "TONE3000 session stopped")?;
                    if session.tokens.access_token == token {
                        session.refresh(&self.agent, &self.key)?;
                    }
                    session.tokens.access_token.clone()
                };
                send(&fresh).map_err(api_error)
            }
            result => result.map_err(api_error),
        }
    }
}

fn forget_expired(store: &LoginStore, rejected: &str) -> Result<()> {
    if store.read()?.as_deref() == Some(rejected) {
        store.forget()?;
    }
    Ok(())
}

fn refresh_tokens(agent: &Agent, key: &str, refresh_token: &str) -> Result<Tokens> {
    exchange(
        agent,
        [
            ("grant_type", "refresh_token"),
            ("client_id", key),
            ("refresh_token", refresh_token),
        ],
    )
}

fn agent(timeout: Duration) -> Agent {
    Agent::config_builder()
        .timeout_global(Some(timeout))
        .https_only(true)
        .max_redirects(4)
        .build()
        .into()
}
fn api_error(error: ureq::Error) -> Box<dyn std::error::Error + Send + Sync> {
    match error {
        ureq::Error::StatusCode(401) => "TONE3000 sign-in expired. Connect again.".into(),
        ureq::Error::StatusCode(403) => "TONE3000 denied access to this request".into(),
        ureq::Error::StatusCode(404) => "This TONE3000 resource is unavailable".into(),
        ureq::Error::StatusCode(429) => "TONE3000 rate limit reached. Try again shortly.".into(),
        ureq::Error::StatusCode(code) => format!("TONE3000 returned HTTP {code}").into(),
        _ => "Could not reach TONE3000. Check your connection and try again.".into(),
    }
}
fn read_json<T: DeserializeOwned>(mut response: Response<Body>) -> Result<T> {
    let reader = response
        .body_mut()
        .with_config()
        .limit(2 * 1024 * 1024)
        .reader();
    serde_json::from_reader(reader).map_err(|_| "Invalid or incomplete TONE3000 response".into())
}
fn exchange<const N: usize>(agent: &Agent, fields: [(&str, &str); N]) -> Result<Tokens> {
    let response = agent
        .post(format!("{API}/oauth/token"))
        .config()
        .http_status_as_error(false)
        .build()
        .send_form(fields)
        .map_err(api_error)?;
    token_response(response)
}

fn token_response(response: Response<Body>) -> Result<Tokens> {
    #[derive(Deserialize)]
    struct OAuthError {
        error: String,
    }
    match response.status().as_u16() {
        200 => read_json(response),
        400 | 401 => {
            if read_json::<OAuthError>(response).is_ok_and(|body| body.error == "invalid_grant") {
                return Err(ExpiredSignIn.into());
            }
            Err(
                "TONE3000 declined authorization. Check the publishable key or connect again."
                    .into(),
            )
        }
        code => Err(api_error(ureq::Error::StatusCode(code))),
    }
}

pub struct BrowserFlow {
    listener: TcpListener,
    redirect: Url,
    key: String,
    verifier: String,
    state: String,
    pub url: String,
}

#[derive(Clone, Copy)]
pub enum BrowserPurpose {
    SignIn,
    SelectTone(Option<RigSlot>, Architecture),
}

impl BrowserFlow {
    pub fn begin(key: &str, purpose: BrowserPurpose) -> Result<Self> {
        let key = key.trim();
        if !key.starts_with("t3k_pub_")
            || key.len() <= "t3k_pub_".len()
            || !key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-/+=".contains(&b))
        {
            return Err("Enter a TONE3000 publishable key (t3k_pub_…)".into());
        }

        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let redirect = Url::parse(&format!("http://{}{CALLBACK}", listener.local_addr()?))?;
        let mut random = [0; 64];
        getrandom::fill(&mut random).map_err(|_| "Could not generate OAuth credentials")?;
        let verifier = URL_SAFE_NO_PAD.encode(&random[..32]);
        let state = URL_SAFE_NO_PAD.encode(&random[32..]);
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let mut authorize = Url::parse(&format!("{API}/oauth/authorize"))?;
        authorize.query_pairs_mut().extend_pairs([
            ("client_id", key),
            ("redirect_uri", redirect.as_str()),
            ("response_type", "code"),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
            ("state", &state),
            ("menubar", "true"),
        ]);
        if let BrowserPurpose::SelectTone(slot, architecture) = purpose {
            let mut query = authorize.query_pairs_mut();
            query.extend_pairs([("prompt", "select_tone"), ("preview", "true")]);
            if let Some(slot) = slot {
                query.append_pair("format", catalog_format(slot));
                query.append_pair("gears", &catalog_gears(slot).join("_"));
                if slot.ir().is_none() {
                    query.append_pair("architecture", architecture.parameter());
                }
            }
        }
        Ok(Self {
            listener,
            redirect,
            verifier,
            state,
            key: key.to_owned(),
            url: authorize.into(),
        })
    }

    pub fn finish(self, canceled: &AtomicBool) -> Result<Option<(Client, Option<u64>)>> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        runtime.block_on(async {
            let listener = tokio::net::TcpListener::from_std(self.listener.try_clone()?)?;
            let expected = self.state.clone();
            let host = listener.local_addr()?.to_string();
            let (requests, mut callbacks) = tokio::sync::mpsc::channel(1);
            let router = Router::new().route(CALLBACK, get(move |uri: Uri, headers: HeaderMap| async move {
                let valid_host = headers.get(header::HOST).and_then(|host| host.to_str().ok()) == Some(host.as_str());
                let callback = Callback::parse(&uri.to_string(), &expected);
                if let Ok(callback) = callback
                    && valid_host
                {
                    let (send, reply) = tokio::sync::oneshot::channel();
                    if requests.try_send((callback, send)).is_ok() {
                        let completed = reply.await.unwrap_or(false);
                        return if completed {
                            browser_reply(StatusCode::OK, "text/html", AUTH_COMPLETE)
                        } else {
                            browser_reply(StatusCode::BAD_REQUEST, "text/plain", "TONE3000 could not finish. Return to ToanWood to try again.")
                        };
                    }
                }
                browser_reply(StatusCode::BAD_REQUEST, "text/plain", "This request did not match the ToanWood sign-in.")
            }));
            let (stop, stopped) = tokio::sync::oneshot::channel();
            let server = tokio::spawn(async move {
                axum::serve(listener, router).with_graceful_shutdown(async { let _ = stopped.await; }).await
            });
            let result = tokio::select! {
                callback = callbacks.recv() => {
                    if let Some((callback, reply)) = callback {
                        let result = self.complete(callback, canceled);
                        let _ = reply.send(result.is_ok());
                        result
                    } else {
                        Err("The sign-in callback server closed".into())
                    }
                }
                _ = tokio::time::sleep(Duration::from_secs(300)) => Err("TONE3000 sign-in timed out".into()),
                _ = async {
                    while !canceled.load(Ordering::Relaxed) {
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                } => Ok(None),
            };
            let _ = stop.send(());
            let _ = tokio::time::timeout(Duration::from_secs(1), server).await;
            result
        })
    }

    fn complete(
        self,
        callback: Callback,
        canceled: &AtomicBool,
    ) -> Result<Option<(Client, Option<u64>)>> {
        if callback.denied {
            return Err("TONE3000 authorization was declined".into());
        }
        if callback.canceled || canceled.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let code = callback
            .code
            .ok_or("TONE3000 returned without a sign-in code. Try again.")?;
        let agent = agent(Duration::from_secs(25));
        let tokens = exchange(
            &agent,
            [
                ("grant_type", "authorization_code"),
                ("client_id", &self.key),
                ("redirect_uri", self.redirect.as_str()),
                ("code_verifier", &self.verifier),
                ("code", &code),
            ],
        )?;
        Ok(Some((Client::new(self.key, agent, tokens), callback.tone)))
    }
}

fn browser_reply(status: StatusCode, content_type: &str, body: &'static str) -> AxumResponse {
    (
        status,
        [
            (
                header::CONTENT_TYPE,
                format!("{content_type}; charset=utf-8"),
            ),
            (header::CACHE_CONTROL, "no-store".into()),
            (header::REFERRER_POLICY, "no-referrer".into()),
            (
                header::CONTENT_SECURITY_POLICY,
                "default-src 'none'; script-src 'unsafe-inline'; frame-ancestors 'none'".into(),
            ),
        ],
        body,
    )
        .into_response()
}

struct Callback {
    code: Option<String>,
    tone: Option<u64>,
    denied: bool,
    canceled: bool,
}
impl Callback {
    fn parse(target: &str, expected_state: &str) -> Result<Self> {
        let (path, query) = target.split_once('?').ok_or("Missing sign-in parameters")?;
        if path != CALLBACK {
            return Err("Unexpected sign-in path".into());
        }
        let mut parameters = std::collections::HashMap::new();
        for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
            if parameters.insert(key, value).is_some() {
                return Err("Duplicate sign-in parameters".into());
            }
        }
        if parameters.get("state").map(|value| value.as_ref()) != Some(expected_state) {
            return Err("TONE3000 sign-in state did not match".into());
        }
        Ok(Self {
            code: parameters
                .remove("code")
                .filter(|code| !code.is_empty())
                .map(|code| code.into_owned()),
            tone: parameters.get("tone_id").and_then(|id| id.parse().ok()),
            denied: parameters.contains_key("error"),
            canceled: parameters
                .get("canceled")
                .is_some_and(|value| value == "true"),
        })
    }
}

fn source_url(value: &str) -> Option<String> {
    let mut url = Url::parse(value).ok().filter(public_https)?;
    // Private tone links can carry share tokens. Save only the source address.
    url.set_query(None);
    url.set_fragment(None);
    Some(url.into())
}
fn public_https(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url
            .host_str()
            .is_some_and(|host| host == "tone3000.com" || host.ends_with(".tone3000.com"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpStream,
        thread,
    };

    #[test]
    fn sign_in_does_not_open_the_tone_picker() {
        let flow = BrowserFlow::begin("t3k_pub_test", BrowserPurpose::SignIn).unwrap();
        let authorize = Url::parse(&flow.url).unwrap();
        let params: std::collections::HashMap<_, _> = authorize.query_pairs().collect();
        assert_eq!(authorize.path(), "/api/v1/oauth/authorize");
        assert_eq!(params["response_type"], "code");
        assert_eq!(params["code_challenge_method"], "S256");
        assert!(!params.contains_key("prompt"));
        assert!(!params.contains_key("architecture"));
    }

    #[test]
    fn ir_picker_selects_the_ir_format_without_nam_architecture() {
        let flow = BrowserFlow::begin(
            "t3k_pub_test",
            BrowserPurpose::SelectTone(Some(RigSlot::Cabinet), Architecture::A2),
        )
        .unwrap();
        let authorize = Url::parse(&flow.url).unwrap();
        let params: std::collections::HashMap<_, _> = authorize.query_pairs().collect();
        assert_eq!(params["format"], "ir");
        assert_eq!(params["prompt"], "select_tone");
        assert!(!params.contains_key("architecture"));
    }

    #[test]
    fn general_picker_leaves_the_capture_filters_open() {
        let flow = BrowserFlow::begin(
            "t3k_pub_test",
            BrowserPurpose::SelectTone(None, Architecture::A2),
        )
        .unwrap();
        let authorize = Url::parse(&flow.url).unwrap();
        let params: std::collections::HashMap<_, _> = authorize.query_pairs().collect();
        assert_eq!(params["prompt"], "select_tone");
        for filter in ["format", "gears", "architecture"] {
            assert!(!params.contains_key(filter));
        }
    }

    #[test]
    fn select_flow_uses_pkce_and_handles_a_loopback_cancel() {
        let flow = BrowserFlow::begin(
            "t3k_pub_test",
            BrowserPurpose::SelectTone(Some(RigSlot::Nam), Architecture::A1),
        )
        .unwrap();
        let authorize = Url::parse(&flow.url).unwrap();
        let params: std::collections::HashMap<_, _> = authorize.query_pairs().collect();
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(flow.verifier.as_bytes()));
        assert_eq!(params["code_challenge"], challenge);
        assert_eq!(params["code_challenge_method"], "S256");
        assert_eq!(params["prompt"], "select_tone");
        assert_eq!(params["architecture"], "1");

        let state = flow.state.clone();
        let address = flow.listener.local_addr().unwrap();
        let worker = thread::spawn(move || flow.finish(&AtomicBool::new(false)).unwrap());
        let request = |state: &str| {
            let mut client = TcpStream::connect(address).unwrap();
            client
                .set_read_timeout(Some(Duration::from_secs(4)))
                .unwrap();
            write!(
                client,
                "GET {CALLBACK}?state={state}&canceled=true HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            let mut response = String::new();
            client.read_to_string(&mut response).unwrap();
            response
        };
        let invalid = request("wrong-state");
        assert!(invalid.starts_with("HTTP/1.1 400"));
        assert!(!invalid.contains("window.close()"));
        let complete = request(&state);
        assert!(complete.starts_with("HTTP/1.1 200"));
        assert!(
            complete
                .to_ascii_lowercase()
                .contains("content-type: text/html")
        );
        assert!(complete.contains("window.close()"));
        assert!(!complete.contains(&state));
        assert!(worker.join().unwrap().is_none());
    }

    #[test]
    fn saved_login_uses_only_the_latest_refresh_token_until_sign_out() {
        let directory = PathBuf::from(
            std::env::var_os("TEST_TMPDIR").unwrap_or_else(|| std::env::temp_dir().into()),
        )
        .join(format!("toanwood-login-{:016x}", getrandom::u64().unwrap()));
        let store = LoginStore(directory.join("token.json"));
        let tokens = |refresh_token: &str| Tokens {
            access_token: "access-only".into(),
            refresh_token: refresh_token.into(),
            expires_in: 120,
        };
        let client = Client::new(
            "t3k_pub_test".into(),
            agent(Duration::from_secs(1)),
            tokens("initial"),
        );
        assert!(store.read().unwrap().is_none());
        client.remember(store.clone());
        assert!(client.login_error().is_none());
        assert_eq!(store.read().unwrap().as_deref(), Some("initial"));
        drop(client);

        assert!(
            Client::restore_with("t3k_pub_test".into(), store.clone(), |_, _, _| {
                Err("Temporarily unavailable".into())
            })
            .is_err()
        );
        let client = Client::restore_with("t3k_pub_test".into(), store.clone(), |_, key, token| {
            assert_eq!(key, "t3k_pub_test");
            assert_eq!(token, "initial");
            Ok(tokens("rotated"))
        })
        .unwrap()
        .unwrap();
        assert_eq!(store.read().unwrap().as_deref(), Some("initial"));
        client.remember(store.clone());
        forget_expired(&store, "initial").unwrap();
        assert_eq!(store.read().unwrap().as_deref(), Some("rotated"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&store.0).unwrap().permissions().mode() & 0o077,
                0
            );
        }
        client.forget().unwrap();
        client.session.lock().unwrap().save_login();
        assert!(store.read().unwrap().is_none());
        assert!(
            Client::restore_with("t3k_pub_test".into(), store.clone(), |_, _, _| {
                panic!("A signed-out client should have no credentials to refresh")
            })
            .unwrap()
            .is_none()
        );
        fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn restore_does_not_recreate_credentials_after_signout() {
        let directory = std::env::temp_dir().join(format!(
            "toanwood-signout-{:016x}",
            getrandom::u64().unwrap()
        ));
        let store = LoginStore(directory.join("token.json"));
        store.save("original").unwrap();
        let restored = Client::restore_with("test".into(), store.clone(), |_, _, _| {
            store.forget().unwrap();
            Ok(Tokens {
                access_token: "access".into(),
                refresh_token: "rotated".into(),
                expires_in: 120,
            })
        })
        .unwrap();
        assert!(restored.is_some());
        assert!(store.read().unwrap().is_none());
        fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn invalid_grant_is_distinct_from_a_temporary_token_failure() {
        let failure = |status, body: &str| {
            token_response(
                Response::builder()
                    .status(status)
                    .body(Body::builder().data(body))
                    .unwrap(),
            )
            .err()
            .unwrap()
        };
        assert!(failure(400u16, r#"{"error":"invalid_grant"}"#).is::<ExpiredSignIn>());
        assert!(!failure(400, r#"{"error":"invalid_client"}"#).is::<ExpiredSignIn>());
        assert!(!failure(503, "Service unavailable").is::<ExpiredSignIn>());
    }

    #[test]
    fn callback_parses_a_selected_tone_and_rejects_duplicate_state() {
        let callback = Callback::parse(
            "/oauth/callback?state=expected&code=short%2Dcode&tone_id=42",
            "expected",
        )
        .unwrap();
        assert_eq!(callback.code.as_deref(), Some("short-code"));
        assert_eq!(callback.tone, Some(42));
        assert!(Callback::parse("/oauth/callback?state=bad&state=expected", "expected").is_err());
        assert!(Callback::parse("/favicon.ico?state=expected", "expected").is_err());
    }
}
