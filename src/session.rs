//! Desktop control worker. No device I/O or model loading runs on the UI thread.
use std::{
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
    audio::{Config, Controls, Meters, Player},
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
    ReverbMix(u64),
    Stopped(Option<String>),
    Failed { error: String, stopped: bool },
}
pub struct Active {
    pub preset: usize,
    pub scene: usize,
    pub config: Config,
    pub revision: u64,
    pub meters: Arc<Meters>,
}
pub struct Session {
    pub library: Arc<Library>,
    pub controls: Arc<Controls>,
    pub active: Option<Active>,
    pub busy: bool,
    pub stopping: bool,
    pub error: Option<String>,
    commands: mpsc::Sender<Command>,
    events: mpsc::Receiver<Event>,
    worker: Option<JoinHandle<()>>,
    inflight: usize,
    requested: Arc<AtomicBool>,
    mix_revision: Option<u64>,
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
                    let mut player: Option<Player> = None;
                    let mut active_config = None;
                    while let Ok(command) = requests.recv() {
                        match command {
                            Command::Start {
                                preset,
                                scene,
                                config,
                                library,
                            } => {
                                let result: Result<Option<Active>> = (|| {
                                    validate_config(&config)?;
                                    // A bad preset must not interrupt the current stream.
                                    let graph = Graph::new_mono_input(
                                        library.graph(preset, scene)?,
                                        &library,
                                    )?;
                                    if !requested.load(Ordering::Relaxed) {
                                        return Ok(None);
                                    }
                                    let meters = if let Some(current) = &player
                                        && active_config.as_ref() == Some(&config)
                                    {
                                        current.replace_graph(graph)?;
                                        Arc::clone(&current.meters)
                                    } else {
                                        // Keep the old route available until the replacement opens.
                                        let next = Player::start_with_controls(
                                            config.clone(),
                                            graph,
                                            Arc::clone(&controls),
                                        )?;
                                        let meters = Arc::clone(&next.meters);
                                        player = Some(next);
                                        active_config = Some(config.clone());
                                        meters
                                    };
                                    Ok(Some(Active {
                                        preset,
                                        scene,
                                        config,
                                        revision: library.revision(preset, scene),
                                        meters,
                                    }))
                                })(
                                );
                                let event = match result {
                                    Ok(Some(active)) => Event::Started(active),
                                    Ok(None) => Event::Stopped(None),
                                    Err(error) => Event::Failed {
                                        error: error.to_string(),
                                        stopped: player.is_none(),
                                    },
                                };
                                if responses.send(event).is_err() {
                                    break;
                                }
                            }
                            Command::ReverbMix { mix, revision } => {
                                let result = player
                                    .as_ref()
                                    .ok_or_else(|| "Audio is no longer running".to_owned())
                                    .and_then(|player| {
                                        player
                                            .set_reverb_mix(mix)
                                            .map_err(|error| error.to_string())
                                    });
                                let event = match result {
                                    Ok(()) => Event::ReverbMix(revision),
                                    Err(error) => Event::Failed {
                                        error,
                                        stopped: player.is_none(),
                                    },
                                };
                                if responses.send(event).is_err() {
                                    break;
                                }
                            }
                            Command::Stop => {
                                active_config = None;
                                let error = player
                                    .take()
                                    .and_then(|mut p| p.stop().err())
                                    .map(|e| e.to_string());
                                if responses.send(Event::Stopped(error)).is_err() {
                                    break;
                                }
                            }
                            Command::Shutdown => break,
                        }
                    }
                    // Player::drop stops and joins the audio thread on window close.
                })?
        };
        Ok(Self {
            library,
            controls,
            active: None,
            busy: false,
            stopping: false,
            error: None,
            commands,
            events,
            worker: Some(worker),
            inflight: 0,
            requested,
            mix_revision: None,
        })
    }
    pub fn can_update_mix(
        &self,
        preset: usize,
        scene: usize,
        config: &Config,
        revision: u64,
    ) -> bool {
        !self.stopping
            && self.active.as_ref().is_some_and(|active| {
                (active.preset, active.scene) == (preset, scene)
                    && active.config == *config
                    && if self.busy {
                        self.mix_revision == Some(revision)
                    } else {
                        active.revision == revision
                    }
            })
    }

    pub fn set_reverb_mix(&mut self, mix: f32, revision: u64) {
        self.mix_revision = Some(revision);
        self.send(Command::ReverbMix { mix, revision });
    }
    pub fn start(&mut self, preset: usize, scene: usize, config: Config) {
        if self.busy {
            return;
        }
        let result =
            validate_config(&config).and_then(|_| self.library.graph(preset, scene).map(|_| ()));
        if let Err(error) = result {
            self.error = Some(error.to_string());
            return;
        }
        self.error = None;
        self.stopping = false;
        self.requested.store(true, Ordering::Relaxed);
        self.send(Command::Start {
            preset,
            scene,
            config,
            library: Arc::clone(&self.library),
        });
    }
    pub fn stop(&mut self) {
        if self.stopping {
            return;
        }
        self.stopping = true;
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
        match self.commands.send(command) {
            Ok(()) => {
                self.inflight += 1;
                self.busy = true;
            }
            Err(_) => {
                self.busy = false;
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
                    self.busy = false;
                    self.stopping = false;
                    self.active = None;
                    self.error = Some("audio control worker stopped".into());
                    break;
                }
            };
            self.inflight = self.inflight.saturating_sub(1);
            self.busy = self.inflight != 0;
            if !self.busy {
                self.stopping = false;
                self.mix_revision = None;
            }
            match event {
                Event::Started(active) => self.active = Some(active),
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
                Event::Failed { error, stopped } => {
                    self.error = Some(error);
                    if stopped {
                        self.active = None;
                    }
                }
            }
        }
        if !self.busy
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
            assert!(!s.busy);
            assert!(s.active.is_none());
        }
        for (preset, scene) in [(999, 0), (0, 63)] {
            s.start(preset, scene, Config::default());
            assert!(s.error.is_some());
            assert!(!s.busy);
        }
        assert_eq!(s.library.presets.len(), 4);
    }
    fn wait_idle(s: &mut Session) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while s.busy && std::time::Instant::now() < deadline {
            s.poll();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(!s.busy, "worker did not respond");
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
        assert!(s.busy);
        wait_idle(&mut s);
        assert!(s.error.is_some());
        assert!(s.active.is_none());
        s.stop();
        wait_idle(&mut s);
        assert!(!s.stopping);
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
        assert!(!s.stopping);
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
