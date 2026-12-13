use directories::BaseDirs;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, DirBuilder, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};
use toanwood::{Result, audio::Config};

#[derive(Clone, Deserialize, Serialize)]
pub struct AudioPreferences {
    pub config: Config,
    pub input_db: f32,
    pub output_db: f32,
    pub muted: bool,
}

impl Default for AudioPreferences {
    fn default() -> Self {
        Self {
            config: Config::default(),
            input_db: 0.0,
            output_db: -12.0,
            muted: false,
        }
    }
}

pub struct AudioSettings {
    path: Option<PathBuf>,
    pub saved: AudioPreferences,
    has_saved_routing: bool,
    observed: AudioPreferences,
    dirty: bool,
    pub error: Option<String>,
}

impl AudioSettings {
    pub fn load() -> Self {
        Self::open(BaseDirs::new().map(|dirs| dirs.config_dir().join("toanwood/audio.json")))
    }

    pub(crate) fn open(path: Option<PathBuf>) -> Self {
        let mut error = None;
        let mut saved = AudioPreferences::default();
        let mut has_saved_routing = false;
        if let Some(path) = &path {
            match read(path) {
                Ok(Some(preferences)) => {
                    saved = preferences;
                    has_saved_routing = true;
                }
                Ok(None) => {}
                Err(err) => error = Some(format!("Could not read audio settings: {err}")),
            }
        } else {
            error = Some("No user configuration directory is available.".into());
        }
        if !(-36.0..=24.0).contains(&saved.input_db) {
            saved.input_db = 0.0;
        }
        if !(-60.0..=6.0).contains(&saved.output_db) {
            saved.output_db = -12.0;
        }
        Self {
            path,
            observed: saved.clone(),
            saved,
            has_saved_routing,
            dirty: false,
            error,
        }
    }

    pub fn validate_routing(&mut self) {
        if let Err(err) = self.saved.config.validate() {
            self.saved.config = Config::default();
            self.observed.config.clone_from(&self.saved.config);
            self.has_saved_routing = false;
            self.error = Some(format!(
                "Saved audio routing was invalid. Using defaults. {err}"
            ));
        }
    }

    pub fn has_saved_routing(&self) -> bool {
        self.has_saved_routing
    }

    // Treat launch options as the starting point for detecting edits.
    pub fn begin(&mut self, config: &Config, input_db: f32, output_db: f32) {
        self.observed = AudioPreferences {
            config: config.clone(),
            input_db,
            output_db,
            muted: self.saved.muted,
        };
    }

    pub fn remember(
        &mut self,
        config: &Config,
        input_db: f32,
        output_db: f32,
        muted: bool,
        closing: bool,
    ) {
        let mut changed = false;
        if *config != self.observed.config && config.validate().is_ok() {
            self.observed.config.clone_from(config);
            self.saved.config.clone_from(config);
            changed = true;
        }
        if input_db != self.observed.input_db {
            self.observed.input_db = input_db;
            self.saved.input_db = input_db;
            changed = true;
        }
        if output_db != self.observed.output_db {
            self.observed.output_db = output_db;
            self.saved.output_db = output_db;
            changed = true;
        }
        if muted != self.observed.muted {
            self.observed.muted = muted;
            self.saved.muted = muted;
            changed = true;
        }
        self.dirty |= changed;
        if self.dirty
            && (changed || closing)
            && let Some(path) = &self.path
        {
            match write_private_json(path, &self.saved) {
                Ok(()) => {
                    self.dirty = false;
                    self.has_saved_routing = true;
                    self.error = None;
                }
                Err(err) => self.error = Some(format!("Could not save audio settings: {err}")),
            }
        }
    }
}

fn read(path: &Path) -> Result<Option<AudioPreferences>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
    }
}

pub fn write_private_json(path: &Path, value: &impl Serialize) -> Result<()> {
    write_private_file(path, |file| {
        serde_json::to_writer_pretty(&mut *file, value)?;
        file.write_all(b"\n")?;
        Ok(())
    })
}

pub fn write_private_file(
    path: &Path,
    write: impl FnOnce(&mut fs::File) -> Result<()>,
) -> Result<()> {
    let parent = path.parent().ok_or("Preferences need a directory")?;
    let mut directory = DirBuilder::new();
    directory.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        directory.mode(0o700);
    }
    directory.create(parent)?;

    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let suffix = getrandom::u64().map_err(|_| "Could not create a temporary settings file")?;
    let temporary = parent.join(format!(".toanwood-{suffix:016x}.tmp"));
    let mut file = options.open(&temporary)?;
    let result = (|| -> Result<()> {
        write(&mut file)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_edits_round_trip_without_saving_launch_overrides() {
        let parent = PathBuf::from(
            std::env::var_os("TEST_TMPDIR").unwrap_or_else(|| std::env::temp_dir().into()),
        )
        .join(format!(
            "toanwood-audio-test-{:016x}",
            getrandom::u64().unwrap()
        ));
        let path = parent.join("audio.json");
        let mut settings = AudioSettings::open(Some(path.clone()));
        assert!(!settings.has_saved_routing());
        let base = Config {
            input: "Test audio interface".into(),
            output: "Test audio interface".into(),
            channel: 3,
            input_channels: 4,
            buffer_frames: 256,
            ..Config::default()
        };
        let mut invalid = base.clone();
        invalid.input.clear();
        settings.remember(&invalid, 0.0, -12.0, false, false);
        assert!(!path.exists());
        settings.remember(&base, 0.0, -12.0, false, false);
        let mut reopened = AudioSettings::open(Some(path.clone()));
        assert!(reopened.error.is_none());
        assert!(reopened.has_saved_routing());
        assert!(reopened.saved.config == base);
        let mut overridden = base.clone();
        overridden.channel = 1;
        reopened.begin(&overridden, -2.0, -12.0);
        reopened.remember(&overridden, -2.0, -9.0, true, false);
        let saved = read(&path).unwrap().unwrap();
        assert!(saved.config == base);
        assert_eq!(saved.input_db, 0.0);
        assert_eq!(saved.output_db, -9.0);
        assert!(saved.muted);
        assert_eq!(fs::read_dir(&parent).unwrap().count(), 1);

        fs::write(
            &path,
            br#"{"config": {"input_channels": 0}, "input_db": 0, "output_db": -12}"#,
        )
        .unwrap();
        let mut invalid = AudioSettings::open(Some(path.clone()));
        invalid.validate_routing();
        assert!(invalid.error.is_some());
        assert!(!invalid.has_saved_routing());

        fs::remove_file(path).unwrap();
        fs::remove_dir(parent).unwrap();
    }
}
