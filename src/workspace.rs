use crate::settings::write_private_file;
use directories::BaseDirs;
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::Arc,
    thread::{self, JoinHandle},
};
use toanwood::{Result, preset::Library};

const VERSION: u32 = 2;

#[derive(Deserialize, Serialize)]
pub struct RigState {
    version: u32,
    pub preset: usize,
    pub scene: usize,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Stamp {
    pub revision: u64,
    pub preset: usize,
    pub scene: usize,
}

pub struct Workspace {
    path: Option<PathBuf>,
    attempted: Stamp,
    saved: Stamp,
    pending: Option<(Stamp, JoinHandle<Result<()>>)>,
    pub(super) error: Option<String>,
}

impl Workspace {
    pub fn load() -> (Self, Option<(Library, RigState)>) {
        Self::open(BaseDirs::new().map(|dirs| dirs.data_dir().join("toanwood/rigs.zip")))
    }

    pub(super) fn open(path: Option<PathBuf>) -> (Self, Option<(Library, RigState)>) {
        let (loaded, error) = match path.as_deref() {
            Some(path) => match Self::read(path) {
                Ok(loaded) => (loaded, None),
                Err(error) => (
                    None,
                    Some(format!(
                        "Could not open saved rigs at {}. Automatic saving is paused. {error}",
                        path.display()
                    )),
                ),
            },
            None => (
                None,
                Some("No user data directory is available for saving rigs.".into()),
            ),
        };
        // Preserve an unreadable workspace so it can still be recovered.
        let path = if error.is_some() { None } else { path };
        (
            Self {
                path,
                attempted: Stamp::default(),
                saved: Stamp::default(),
                pending: None,
                error,
            },
            loaded,
        )
    }

    fn read(path: &Path) -> Result<Option<(Library, RigState)>> {
        let file = match File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let (library, state): (Library, RigState) = Library::read_workspace(file)?;
        if state.version != VERSION {
            return Err("Unsupported saved rig version".into());
        }
        library.graph(state.preset, state.scene)?;
        Ok(Some((library, state)))
    }

    pub(super) fn begin(&mut self, stamp: Stamp) {
        self.attempted = stamp;
        self.saved = stamp;
    }

    pub(super) fn available(&self) -> bool {
        self.path.is_some()
    }

    pub(super) fn save_merge(&mut self, stamp: Stamp, library: &Library) -> Result<()> {
        self.join();
        let path = self
            .path
            .as_ref()
            .ok_or("No user data directory is available for saving rigs")?;
        Self::write(path, stamp, library)?;
        self.begin(stamp);
        self.error = None;
        Ok(())
    }

    pub(super) fn update(&mut self, stamp: Stamp, library: &Arc<Library>) {
        if self
            .pending
            .as_ref()
            .is_some_and(|(_, worker)| worker.is_finished())
        {
            self.join();
        }
        if self.pending.is_none()
            && stamp != self.attempted
            && let Some(path) = self.path.clone()
        {
            self.attempted = stamp;
            let library = Arc::clone(library);
            match thread::Builder::new()
                .name("toanwood-rig-save".into())
                .spawn(move || Self::write(&path, stamp, &library))
            {
                Ok(worker) => self.pending = Some((stamp, worker)),
                Err(error) => self.record(stamp, Err(error.into())),
            }
        }
    }

    pub(super) fn finish(&mut self, stamp: Stamp, library: &Library) {
        self.join();
        if self.saved != stamp
            && let Some(path) = &self.path
        {
            let result = Self::write(path, stamp, library);
            self.record(stamp, result);
        }
    }

    fn write(path: &Path, stamp: Stamp, library: &Library) -> Result<()> {
        let state = RigState {
            version: VERSION,
            preset: stamp.preset,
            scene: stamp.scene,
        };
        write_private_file(path, |file| library.write_workspace(file, &state))
    }

    fn join(&mut self) {
        if let Some((stamp, worker)) = self.pending.take() {
            let result = worker
                .join()
                .unwrap_or_else(|_| Err("Rig save worker stopped unexpectedly".into()));
            self.record(stamp, result);
        }
    }

    fn record(&mut self, stamp: Stamp, result: Result<()>) {
        match result {
            Ok(()) => {
                self.saved = stamp;
                self.error = None;
            }
            Err(error) => self.error = Some(format!("Could not save rigs. {error}")),
        }
    }
}
