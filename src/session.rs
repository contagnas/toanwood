//! Desktop control worker. No device I/O or model loading runs on the UI thread.
use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use toanwood::{
    Result,
    audio::{Config, Controls, Meters, Player, device_busy},
    graph::Graph,
    preset::Library,
};

pub fn validate_config(config: &Config) -> Result<()> {
    config.validate()
}

enum Command {
    Start {
        preset: usize,
        scene: usize,
        config: Config,
        library: Arc<Library>,
    },
    ReverbMix {
        mix: f32,
        revision: u64,
    },
    Stop,
    Shutdown,
}
enum Event {
    Started(Active),
    Canceled,
    ReverbMix(u64),
    Stopped(Option<String>),
    Failed {
        error: String,
        active: Option<Active>,
    },
}
#[derive(Clone)]
pub struct Active {
    pub preset: usize,
    pub scene: usize,
    pub config: Config,
    pub revision: u64,
    pub meters: Arc<Meters>,
}
struct RunningRoute {
    player: Player,
    active: Active,
    library: Arc<Library>,
    live_mix: Option<f32>,
}

impl RunningRoute {
    fn reopen_graph(&self) -> Result<Graph> {
        let mut graph = build_graph(&self.library, self.active.preset, self.active.scene)?;
        if let Some(mix) = self.live_mix {
            graph.set_reverb_mix(mix);
        }
        Ok(graph)
    }
}

fn build_graph(library: &Library, preset: usize, scene: usize) -> Result<Graph> {
    Graph::new_mono_input(library.graph(preset, scene)?, library)
}

fn start_route(
    running: &mut Option<RunningRoute>,
    config: &Config,
    graph: Graph,
    rebuild: impl FnOnce() -> Result<Graph>,
    controls: &Arc<Controls>,
    requested: &AtomicBool,
) -> Result<Option<Player>> {
    let open = |config: &Config, graph| {
        Player::start_with_controls(config.clone(), graph, Arc::clone(controls))
    };
    match open(config, graph) {
        Ok(player) => Ok(Some(player)),
        Err(error) if device_busy(error.as_ref()) && running.is_some() => {
            // Prepare both graphs while the occupied route is still audible.
            let graph = rebuild()?;
            let rollback = running.as_ref().unwrap().reopen_graph()?;
            if !requested.load(Ordering::Relaxed) {
                return Ok(None);
            }
            let RunningRoute {
                mut player,
                mut active,
                library,
                live_mix,
            } = running.take().unwrap();
            let _ = player.stop();
            match open(config, graph) {
                Ok(player) => Ok(Some(player)),
                Err(reopen_error) => match open(&active.config, rollback) {
                    Ok(player) => {
                        active.meters = Arc::clone(&player.meters);
                        *running = Some(RunningRoute {
                            player,
                            active,
                            library,
                            live_mix,
                        });
                        Err(format!("{reopen_error}; restored the previous audio route").into())
                    }
                    Err(restore_error) => Err(format!(
                        "{reopen_error}; previous audio route also failed: {restore_error}"
                    )
                    .into()),
                },
            }
        }
        Err(error) => Err(error),
    }
}

#[derive(Clone, Copy)]
enum Pending {
    Start,
    Mix(u64),
    Stop,
}

pub struct Session {
    pub library: Arc<Library>,
    pub controls: Arc<Controls>,
    pub active: Option<Active>,
    pub error: Option<String>,
    commands: mpsc::Sender<Command>,
    events: mpsc::Receiver<Event>,
    worker: Option<JoinHandle<()>>,
    pending: VecDeque<Pending>,
    requested: Arc<AtomicBool>,
}
impl Session {
    pub fn new(library: Library, input_db: f32, output_db: f32) -> Result<Self> {
        let library = Arc::new(library);
        let controls = Arc::new(Controls::default());
        controls.set_input(input_db);
        controls.set_output(output_db);
        let requested = Arc::new(AtomicBool::new(false));
        let (commands, requests) = mpsc::channel();
        let (responses, events) = mpsc::channel();
        let worker = {
            let controls = Arc::clone(&controls);
            let requested = Arc::clone(&requested);
            thread::Builder::new()
                .name("toanwood-control".into())
                .spawn(move || {
                    let mut running: Option<RunningRoute> = None;
                    while let Ok(command) = requests.recv() {
                        let event = match command {
                            Command::Start {
                                preset,
                                scene,
                                config,
                                library,
                            } => {
                                let result: Result<bool> = (|| {
                                    let revision = library.revision(preset, scene);
                                    let prepare = || build_graph(&library, preset, scene);
                                    if let Some(current) = &mut running
                                        && current.active.config.same_route(&config)
                                    {
                                        let active = &mut current.active;
                                        if (active.preset, active.scene, active.revision)
                                            != (preset, scene, revision)
                                        {
                                            let graph = prepare()?;
                                            if !requested.load(Ordering::Relaxed) {
                                                return Ok(false);
                                            }
                                            current.player.replace_graph(graph)?;
                                            current.live_mix = None;
                                        }
                                        if !requested.load(Ordering::Relaxed) {
                                            return Ok(false);
                                        }
                                        current.player.update_monitor(&config)?;
                                        active.preset = preset;
                                        active.scene = scene;
                                        active.revision = revision;
                                        active.config = config;
                                        current.library = library;
                                    } else {
                                        let graph = prepare()?;
                                        if !requested.load(Ordering::Relaxed) {
                                            return Ok(false);
                                        }
                                        let Some(player) = start_route(
                                            &mut running,
                                            &config,
                                            graph,
                                            prepare,
                                            &controls,
                                            &requested,
                                        )?
                                        else {
                                            return Ok(false);
                                        };
                                        let active = Active {
                                            preset,
                                            scene,
                                            config,
                                            revision,
                                            meters: Arc::clone(&player.meters),
                                        };
                                        running = Some(RunningRoute {
                                            player,
                                            active,
                                            library,
                                            live_mix: None,
                                        });
                                    }
                                    Ok(true)
                                })();
                                let active = running.as_ref().map(|route| route.active.clone());
                                match result {
                                    Ok(true) => Event::Started(active.unwrap()),
                                    // A stop is queued behind the canceled request.
                                    Ok(false) => Event::Canceled,
                                    Err(error) => Event::Failed {
                                        error: error.to_string(),
                                        active,
                                    },
                                }
                            }
                            Command::ReverbMix { mix, revision } => {
                                let result: Result<()> = (|| {
                                    let current =
                                        running.as_mut().ok_or("Audio is no longer running")?;
                                    current.player.set_reverb_mix(mix)?;
                                    current.live_mix = Some(mix);
                                    current.active.revision = revision;
                                    Ok(())
                                })();
                                match result {
                                    Ok(()) => Event::ReverbMix(revision),
                                    Err(error) => Event::Failed {
                                        error: format!("{error}"),
                                        active: running.as_ref().map(|route| route.active.clone()),
                                    },
                                }
                            }
                            Command::Stop => {
                                let error = running
                                    .take()
                                    .and_then(|mut route| route.player.stop().err())
                                    .map(|error| error.to_string());
                                Event::Stopped(error)
                            }
                            Command::Shutdown => break,
                        };
                        if responses.send(event).is_err() {
                            break;
                        }
                    }
                    // Player::drop stops and joins the audio thread on window close.
                })?
        };
        Ok(Self {
            library,
            controls,
            active: None,
            error: None,
            commands,
            events,
            worker: Some(worker),
            pending: VecDeque::new(),
            requested,
        })
    }
    pub fn busy(&self) -> bool {
        !self.pending.is_empty()
    }
    fn stopping(&self) -> bool {
        matches!(self.pending.back(), Some(Pending::Stop))
    }
    pub fn can_update_mix(
        &self,
        preset: usize,
        scene: usize,
        config: &Config,
        revision: u64,
    ) -> bool {
        !self.stopping()
            && self.active.as_ref().is_some_and(|active| {
                (active.preset, active.scene) == (preset, scene)
                    && active.config == *config
                    && match self.pending.back() {
                        Some(Pending::Mix(pending)) => *pending == revision,
                        None => active.revision == revision,
                        _ => false,
                    }
            })
    }

    pub fn set_reverb_mix(&mut self, mix: f32, revision: u64) {
        self.send(Command::ReverbMix { mix, revision });
    }
    pub fn start(&mut self, preset: usize, scene: usize, config: Config) {
        if self.busy() {
            return;
        }
        let result =
            validate_config(&config).and_then(|_| self.library.graph(preset, scene).map(|_| ()));
        if let Err(error) = result {
            self.error = Some(error.to_string());
            return;
        }
        self.error = None;
        self.requested.store(true, Ordering::Relaxed);
        self.send(Command::Start {
            preset,
            scene,
            config,
            library: Arc::clone(&self.library),
        });
    }
    pub fn stop(&mut self) {
        if self.stopping() {
            return;
        }
        self.requested.store(false, Ordering::Relaxed);
        // Also queues a stop after any in-flight start.
        self.send(Command::Stop);
    }
    pub fn shutdown(&mut self) -> bool {
        let Some(worker) = self.worker.take() else {
            return true;
        };
        self.requested.store(false, Ordering::Relaxed);
        self.controls.mute.store(true, Ordering::Relaxed);
        let _ = self.commands.send(Command::Shutdown);

        // Native backends can block while closing a device. Give the worker
        // time to release it normally, then let process exit release it.
        let deadline = Instant::now() + Duration::from_secs(1);
        while !worker.is_finished() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        if worker.is_finished() {
            let _ = worker.join();
            true
        } else {
            false
        }
    }
    fn send(&mut self, command: Command) {
        let pending = match command {
            Command::Start { .. } => Pending::Start,
            Command::ReverbMix { revision, .. } => Pending::Mix(revision),
            Command::Stop => Pending::Stop,
            Command::Shutdown => unreachable!("shutdown is handled separately"),
        };
        match self.commands.send(command) {
            Ok(()) => self.pending.push_back(pending),
            Err(_) => {
                self.pending.clear();
                self.error = Some("audio control worker stopped".into());
            }
        }
    }
    pub fn poll(&mut self) {
        loop {
            let event = match self.events.try_recv() {
                Ok(event) => event,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.pending.clear();
                    self.active = None;
                    self.error = Some("audio control worker stopped".into());
                    break;
                }
            };
            self.pending.pop_front();
            match event {
                Event::Started(active) => self.active = Some(active),
                Event::Canceled => {}
                Event::ReverbMix(revision) => {
                    if let Some(active) = &mut self.active {
                        active.revision = revision;
                    }
                }
                Event::Stopped(error) => {
                    self.active = None;
                    if error.is_some() {
                        self.error = error;
                    }
                }
                Event::Failed { error, active } => {
                    self.error = Some(error);
                    self.active = active;
                }
            }
        }
        if !self.busy()
            && self
                .active
                .as_ref()
                .is_some_and(|a| a.meters.snapshot().stopped)
        {
            self.stop(); // Join the failed audio thread and surface its actual error.
        }
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_settings_never_reach_audio() {
        let mut s = Session::new(Library::factory().unwrap(), 0.0, -12.0).unwrap();
        for config in [
            Config {
                channel: 2,
                ..Config::default()
            },
            Config {
                input_channels: 0,
                ..Config::default()
            },
            Config {
                output_channels: 33,
                ..Config::default()
            },
            Config {
                latency_us: 100001,
                ..Config::default()
            },
            Config {
                input: "".into(),
                ..Config::default()
            },
        ] {
            s.start(0, 0, config);
            assert!(s.error.is_some());
            assert!(!s.busy());
            assert!(s.active.is_none());
        }
        for (preset, scene) in [(999, 0), (0, 63)] {
            s.start(preset, scene, Config::default());
            assert!(s.error.is_some());
            assert!(!s.busy());
        }
        assert_eq!(s.library.presets.len(), 4);
    }
    fn wait_idle(s: &mut Session) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while s.busy() && std::time::Instant::now() < deadline {
            s.poll();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(!s.busy(), "worker did not respond");
    }
    #[test]
    fn device_failure_is_reported_and_stop_remains_usable() {
        let mut s = Session::new(Library::factory().unwrap(), 0.0, -12.0).unwrap();
        s.start(
            0,
            0,
            Config {
                input: "toanwood-test-missing-device".into(),
                ..Config::default()
            },
        );
        assert!(s.busy());
        wait_idle(&mut s);
        assert!(s.error.is_some());
        assert!(s.active.is_none());
        s.stop();
        wait_idle(&mut s);
        assert!(!s.stopping());
    }
    #[test]
    fn stop_drains_an_inflight_start() {
        let mut s = Session::new(Library::factory().unwrap(), 0.0, -12.0).unwrap();
        s.start(
            2,
            0,
            Config {
                input: "toanwood-test-missing-device".into(),
                ..Config::default()
            },
        );
        s.stop();
        wait_idle(&mut s);
        assert!(s.active.is_none());
        assert!(!s.stopping());
    }

    #[test]
    fn shutdown_does_not_wait_indefinitely_for_the_audio_backend() {
        let mut session = Session::new(Library::factory().unwrap(), 0.0, -12.0).unwrap();
        assert!(session.shutdown());

        let (release, blocked_driver) = mpsc::channel();
        session.worker = Some(thread::spawn(move || {
            let _ = blocked_driver.recv_timeout(Duration::from_secs(3));
        }));
        assert!(!session.shutdown());

        release
            .send(())
            .expect("shutdown waited for the blocked driver");
        assert!(session.controls.mute.load(Ordering::Relaxed));
    }
}
