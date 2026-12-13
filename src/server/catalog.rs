use super::{Target, json_body};
use crate::tone3000::{
    self, Architecture, BrowserFlow, BrowserPurpose, Client, Feed, LoginStore, User,
};
use axum::http::Method;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
};
use toanwood::{
    Result,
    preset::{CaptureImport, CaptureSource, RigSlot},
};

struct ConnectedAccount {
    client: Client,
    user: User,
}

type Connection = Option<(ConnectedAccount, Option<u64>)>;

struct Pending {
    result: mpsc::Receiver<Result<Connection>>,
    cancel: Arc<AtomicBool>,
}

#[derive(Default)]
struct State {
    account: Option<ConnectedAccount>,
    selected_tone: Option<u64>,
    pending: Option<Pending>,
    error: Option<String>,
}

impl State {
    fn poll(&mut self, store: Option<&LoginStore>) {
        if self.account.as_ref().is_some_and(|account| account.client.expired()) {
            self.account = None;
            self.selected_tone = None;
        }
        let Some(pending) = &self.pending else { return };
        match pending.result.try_recv() {
            Ok(result) => {
                self.pending = None;
                match result {
                    Ok(Some((account, tone))) => {
                        if let Some(previous) = &self.account
                            && let Err(error) = previous.client.forget()
                        {
                            self.error = Some(error.to_string());
                            return;
                        }
                        if let Some(store) = store {
                            account.client.remember(store.clone());
                        }
                        self.account = Some(account);
                        self.selected_tone = tone;
                        self.error = None;
                    }
                    Ok(None) => {}
                    Err(error) => self.error = Some(error.to_string()),
                }
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                self.pending = None;
                self.error = Some("TONE3000 sign-in worker stopped".into());
            }
        }
    }

    fn launch(
        &mut self,
        action: impl FnOnce(&AtomicBool) -> Result<Connection> + Send + 'static,
    ) -> Result<()> {
        self.cancel();
        let (tx, result) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        thread::Builder::new()
            .name("toanwood-catalog".into())
            .spawn(move || {
                let result = action(&worker_cancel);
                let _ = tx.send(result);
            })?;
        self.error = None;
        self.selected_tone = None;
        self.pending = Some(Pending { result, cancel });
        Ok(())
    }

    fn cancel(&mut self) {
        if let Some(pending) = self.pending.take() {
            pending.cancel.store(true, Ordering::Relaxed);
        }
    }
}

pub struct Catalog {
    key: String,
    store: Option<LoginStore>,
    state: Mutex<State>,
}

#[derive(Deserialize)]
struct Authorize {
    slot: Option<usize>,
    architecture: Option<String>,
}

#[derive(Deserialize)]
pub struct Apply {
    #[serde(flatten)]
    pub target: Target,
    pub tone: u64,
    model: u64,
    pub expected_model: Option<u64>,
}

fn architecture(value: &str) -> Result<Architecture> {
    match value {
        "" | "2" => Ok(Architecture::A2),
        "1" => Ok(Architecture::A1),
        _ => Err("Unsupported NAM architecture".into()),
    }
}

fn slot(index: usize) -> Result<RigSlot> {
    super::SLOTS
        .get(index)
        .copied()
        .ok_or_else(|| "Unknown rig slot".into())
}

impl Catalog {
    pub fn new() -> Self {
        let key = std::env::var("TOANWOOD_TONE3000_CLIENT_ID")
            .ok()
            .filter(|key| !key.trim().is_empty())
            .unwrap_or_else(|| tone3000::DEFAULT_CLIENT_ID.into());
        let mut state = State::default();
        let store = LoginStore::find(&key);
        if let Some(store) = store.clone() {
            let key = key.clone();
            let _ = state.launch(move |cancel| {
                let Some(client) = Client::restore(key, store)? else {
                    return Ok(None);
                };
                if cancel.load(Ordering::Relaxed) {
                    return Ok(None);
                }
                let user = client.user()?;
                Ok(Some((ConnectedAccount { client, user }, None)))
            });
        }
        Self {
            key,
            store,
            state: Mutex::new(state),
        }
    }

    fn account_client(&self) -> (Option<Client>, bool) {
        let mut state = self.state.lock().unwrap();
        state.poll(self.store.as_ref());
        (
            state.account.as_ref().map(|account| account.client.clone()),
            state.pending.is_some(),
        )
    }

    fn client(&self) -> Result<Client> {
        self.account_client()
            .0
            .ok_or_else(|| "Sign in to TONE3000 first.".into())
    }

    pub fn cancel(&self) {
        self.state.lock().unwrap().cancel();
    }

    pub fn download(&self, apply: &Apply) -> Result<(CaptureImport, CaptureSource)> {
        let client = self.client()?;
        let tone = client.tone(apply.tone)?;
        let model = client.model(apply.model)?;
        if model.tone_id != tone.id || !tone.fits(apply.target.slot()?) {
            return Err("That TONE3000 model does not fit the selected tone and slot.".into());
        }
        let source = tone.capture_source(&model);
        Ok((client.download(&tone, &model)?, source))
    }

    pub fn api(
        &self,
        method: Method,
        path: &str,
        params: &HashMap<String, String>,
        data: &[u8],
    ) -> Result<Value> {
        let param = |name: &str| params.get(name).map(String::as_str).unwrap_or_default();
        let page = || param("page").parse::<usize>().unwrap_or(1).clamp(1, 10000);
        match (method, path) {
            (Method::GET, "/catalog/session") => {
                let mut state = self.state.lock().unwrap();
                state.poll(self.store.as_ref());
                Ok(json!({
                    "busy": state.pending.is_some(), "user": state.account.as_ref().map(|account| &account.user),
                    "tone_id": state.selected_tone,
                    "error": state.error.as_ref().cloned().or_else(|| state.account.as_ref()?.client.login_error()),
                }))
            }
            (Method::POST, "/catalog/authorize") => {
                let auth: Authorize = json_body(data)?;
                let purpose = match (auth.slot, auth.architecture.as_deref()) {
                    (None, None) => BrowserPurpose::SignIn,
                    (index, version) => BrowserPurpose::SelectTone(
                        index.map(slot).transpose()?,
                        architecture(version.unwrap_or_default())?,
                    ),
                };
                let flow = BrowserFlow::begin(&self.key, purpose)?;
                let url = flow.url.clone();
                self.state.lock().unwrap().launch(move |cancel| {
                    let Some((client, tone)) = flow.finish(cancel)? else {
                        return Ok(None);
                    };
                    let user = client.user()?;
                    if cancel.load(Ordering::Relaxed) {
                        return Ok(None);
                    }
                    Ok(Some((ConnectedAccount { client, user }, tone)))
                })?;
                Ok(json!({"url": url}))
            }
            (Method::POST, "/catalog/cancel") => {
                self.cancel();
                Ok(json!({}))
            }
            (Method::POST, "/catalog/signout") => {
                let mut state = self.state.lock().unwrap();
                state.cancel();
                if let Some(account) = &state.account {
                    account.client.forget()?;
                }
                if let Some(store) = &self.store {
                    store.forget()?;
                }
                *state = State::default();
                Ok(json!({}))
            }
            (Method::GET, "/catalog/trending") => {
                let (client, busy) = self.account_client();
                match client {
                    Some(client) => Ok(serde_json::to_value(
                        client.trending(params.get("gear").map(String::as_str))?,
                    )?),
                    None => Ok(json!({"data": [], "busy": busy})),
                }
            }
            (Method::GET, "/catalog/feed") => {
                let feed = match param("feed") {
                    "trending" => Feed::Trending,
                    "latest" => Feed::Latest,
                    "favorited" => Feed::Favorites,
                    "created" => Feed::Created,
                    "downloaded" => Feed::Downloaded,
                    _ => return Err("Unknown catalog feed".into()),
                };
                let scope = params
                    .get("slot")
                    .map(|value| slot(value.parse()?))
                    .transpose()?;
                Ok(serde_json::to_value(self.client()?.feed(
                    feed,
                    page(),
                    scope,
                )?)?)
            }
            (Method::GET, "/catalog/tone") => Ok(serde_json::to_value(
                self.client()?.tone(param("id").parse()?)?,
            )?),
            (Method::GET, "/catalog/models") => {
                let client = self.client()?;
                let tone = client.tone(param("tone").parse()?)?;
                Ok(serde_json::to_value(client.models(
                    &tone,
                    architecture(param("architecture"))?,
                    page(),
                )?)?)
            }
            _ => Err("Unknown catalog method or path".into()),
        }
    }
}
