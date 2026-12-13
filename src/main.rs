#![cfg_attr(all(windows, toanwood_windows_app), windows_subsystem = "windows")]

#[cfg(target_os = "linux")]
mod launcher;
mod server;
mod session;
mod settings;
mod tone3000;
mod workspace;

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};
use toanwood::{
    BLOCK, Result, SAMPLE_RATE,
    audio::{self, Config},
    effects,
    graph::Graph,
    preset::{IrImport, IrKind, Library, NamImport},
    wav,
};

const START_URI: &str = "toanwood://start";

const HELP: &str = r#"ToanWood — guitar processor

  bazel run //:toanwood                         Start local audio and open the browser UI
  bazel run //:toanwood -- serve                 Run the loopback audio server only
  bazel run //:toanwood -- preview               Serve the browser-audio UI on port 8080
  bazel run //:toanwood -- list                  List presets and scenes
  bazel run //:toanwood -- devices               List audio devices
  bazel run //:toanwood -- backends              List audio backends
  bazel run //:toanwood -- play --preset NAME    Open the browser UI and start audio immediately
  bazel run //:toanwood -- demo --preset NAME --output /tmp/demo.wav
  bazel run //:toanwood -- render --preset NAME --input dry.wav --output wet.wav

Options:
  --preset NAME            Rig name or ID (default: selected or first rig)
  --scene N                One-based scene number (default: 1)
  --archive PATH           Load an .toanwood.presets archive
  --nam PATH               Use a standalone .nam capture (48 kHz)
  --ir PATH                Attach a cabinet impulse response (WAV)
  --reverb-ir PATH         Attach a reverb impulse response (WAV)
  --backend NAME           Audio backend (default: platform default)
  --input-device NAME      Device ID or exact name (default: default)
  --output-device NAME     Device ID or exact name (default: default)
  --channel N              One-based guitar input channel (default: 1)
  --input-channels N       Number of capture channels to open (default: 2)
  --output-channels N      Number of playback channels to open (default: 2)
  --buffer-frames N        Requested device callback frames (default: 128)
  --latency-ms N           Extra output buffering (default: 0 ms, range: 0–100)
  --input-db N             Input gain in dB (default: 0)
  --output-db N            Output gain in dB (default: -12)
  --port N                 Local HTTP port (default: 44100)
  --web-root PATH          Override the bundled React UI directory
  --allow-origin ORIGIN    Additional exact HTTPS or loopback origin
  --tail N                 Render tail in seconds (default: 2, range: 0–30)

The server restores saved rigs and routing. The browser can also use its own
Web Audio engine when the server is unavailable.
Use headphones/speakers connected to your audio interface. Disable its direct
monitoring to hear only the processed signal. Bundled presets and local NAM
models work offline.
"#;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Command {
    Open,
    Play,
    Serve,
    Preview,
    Launch,
    Help,
    #[cfg(target_os = "linux")]
    RegisterLaunch,
    Backends,
    Devices,
    List,
    Render,
    Demo,
}

struct Args {
    command: Command,
    values: HashMap<String, String>,
}
impl Args {
    fn parse() -> Result<Self> {
        let mut input = std::env::args().skip(1).peekable();
        let command = if input.peek().is_some_and(|value| !value.starts_with('-')) {
            input.next()
        } else {
            None
        };
        let command = match command.as_deref().unwrap_or("open") {
            "open" => Command::Open,
            "play" => Command::Play,
            "serve" => Command::Serve,
            "preview" => Command::Preview,
            START_URI if input.peek().is_none() => Command::Launch,
            "help" => Command::Help,
            #[cfg(target_os = "linux")]
            "register-launch" => Command::RegisterLaunch,
            "backends" => Command::Backends,
            "devices" => Command::Devices,
            "list" => Command::List,
            "render" => Command::Render,
            "demo" => Command::Demo,
            value if value.starts_with("toanwood:") => {
                return Err("Invalid ToanWood launch URL".into());
            }
            value => return Err(format!("unknown command {value}; use --help").into()),
        };
        let mut values = HashMap::new();
        let allowed = [
            "backend",
            "buffer-frames",
            "preset",
            "scene",
            "archive",
            "nam",
            "ir",
            "reverb-ir",
            "input-device",
            "output-device",
            "channel",
            "input-channels",
            "output-channels",
            "latency-ms",
            "input-db",
            "output-db",
            "tail",
            "input",
            "output",
            "port",
            "host",
            "web-root",
            "allow-origin",
        ];
        while let Some(key) = input.next() {
            if key == "--help" || key == "-h" {
                return Ok(Self {
                    command: Command::Help,
                    values,
                });
            }
            let key = key.strip_prefix("--").ok_or("options must start with --")?;
            if !allowed.contains(&key) {
                return Err(format!("unknown option --{key}").into());
            }
            let value = input
                .next()
                .ok_or_else(|| format!("--{key} needs a value"))?;
            values.insert(key.into(), value);
        }
        Ok(Self { command, values })
    }
    fn value<'a>(&'a self, key: &str, default: &'a str) -> &'a str {
        self.values.get(key).map(String::as_str).unwrap_or(default)
    }
    fn number(&self, key: &str, default: f32, min: f32, max: f32) -> Result<f32> {
        let value = match self.values.get(key) {
            Some(v) => v.parse::<f32>()?,
            None => default,
        };
        if !value.is_finite() || value < min || value > max {
            return Err(format!("--{key} must be between {min} and {max}").into());
        }
        Ok(value)
    }
    fn integer(&self, key: &str, default: usize, min: usize, max: usize) -> Result<usize> {
        let value = match self.values.get(key) {
            Some(value) => value
                .parse::<usize>()
                .map_err(|_| format!("--{key} must be an integer"))?,
            None => default,
        };
        if !(min..=max).contains(&value) {
            return Err(format!("--{key} must be between {min} and {max}").into());
        }
        Ok(value)
    }
    fn config(&self, saved: &Config) -> Result<Config> {
        let backend = self.value("backend", &saved.backend);
        let routes = if backend.eq_ignore_ascii_case(&saved.backend) {
            saved
        } else {
            &Config::default()
        };
        let input_channels = self.integer("input-channels", routes.input_channels, 1, 32)?;
        let config = Config {
            backend: backend.into(),
            input: self.value("input-device", &routes.input).into(),
            output: self.value("output-device", &routes.output).into(),
            channel: self.integer("channel", (routes.channel + 1).min(input_channels), 1, 32)? - 1,
            input_channels,
            output_channels: self.integer("output-channels", routes.output_channels, 1, 32)?,
            buffer_frames: self.integer("buffer-frames", saved.buffer_frames as usize, 32, 8192)?
                as u32,
            latency_us: if self.values.contains_key("latency-ms") {
                (self.number("latency-ms", 0.0, 0.0, 100.0)? * 1000.0) as u32
            } else {
                saved.latency_us
            },
        };
        session::validate_config(&config)?;
        Ok(config)
    }
}

fn demo_input() -> Vec<[f32; 2]> {
    let rate = SAMPLE_RATE as f32;
    let notes = [82.41, 110.0, 146.83, 196.0, 146.83, 110.0];
    let frames_per_note = (SAMPLE_RATE / 3) as usize;
    let mut frames = Vec::with_capacity(notes.len() * frames_per_note);
    for note in notes {
        frames.extend((0..frames_per_note).map(|frame| {
            let time = frame as f32 / rate;
            let phase = time * note * std::f32::consts::TAU;
            let envelope = (time * 2400.0).min(1.0) * (-time * 10.0).exp();
            let sample = 0.2
                * envelope
                * (phase.sin() + 0.4 * (2.0 * phase).sin() + 0.2 * (3.0 * phase).sin());
            let release = ((frames_per_note - frame) as f32 / 240.0).min(1.0);
            [sample * release; 2]
        }));
    }
    frames
}

fn render(library: &Library, preset: usize, scene: usize, args: &Args) -> Result<()> {
    let mut graph = Graph::new(library.graph(preset, scene)?, library)?;
    let mut source = if args.command == Command::Demo {
        demo_input()
    } else {
        let bytes = std::fs::read(
            args.values
                .get("input")
                .ok_or("render requires --input dry.wav")?,
        )?;
        let (rate, frames) = wav::decode(&bytes)?;
        wav::resample(&frames, rate, SAMPLE_RATE)
    };
    let output = Path::new(
        args.values
            .get("output")
            .ok_or("render/demo requires --output wet.wav")?,
    );
    let tail = args.number("tail", 2.0, 0.0, 30.0)?;
    source.resize(
        source.len() + (tail * SAMPLE_RATE as f32) as usize,
        [0.0; 2],
    );
    let input_gain = effects::db(args.number("input-db", 0.0, -36.0, 24.0)?);
    let output_gain = effects::db(args.number("output-db", -12.0, -60.0, 6.0)?);
    let mut result = Vec::with_capacity(source.len());
    let mut clipped = 0u64;
    let started = std::time::Instant::now();
    for chunk in source.chunks(BLOCK) {
        let mut input = [[0.0; 2]; BLOCK];
        for (frame, source) in input.iter_mut().zip(chunk) {
            *frame = source.map(|s| s * input_gain);
        }
        let mut output = [[0.0; 2]; BLOCK];
        graph.process(&input, &mut output);
        for frame in output.iter().take(chunk.len()) {
            result.push(frame.map(|x| {
                let x = x * output_gain;
                if x.abs() > 0.98 {
                    clipped += 1;
                }
                if x.is_finite() {
                    x.clamp(-0.98, 0.98)
                } else {
                    0.0
                }
            }));
        }
    }
    wav::write(output, &result)?;
    println!(
        "Rendered {} / scene {} to {}: {:.2}s audio in {:.2}s, {clipped} limited samples",
        library.presets[preset].name,
        scene + 1,
        output.display(),
        result.len() as f32 / SAMPLE_RATE as f32,
        started.elapsed().as_secs_f32()
    );
    Ok(())
}
fn run() -> Result<()> {
    if let Some(directory) = std::env::var_os("TOANWOOD_WORKING_DIRECTORY")
        .or_else(|| std::env::var_os("BUILD_WORKING_DIRECTORY"))
    {
        std::env::set_current_dir(directory)?;
    }
    let args = Args::parse()?;
    if args.command == Command::Help {
        print!("{HELP}");
        return Ok(());
    }
    if args.command == Command::Preview {
        return server::preview(
            args.value("host", "127.0.0.1").parse()?,
            args.integer("port", 8080, 0, 65535)? as u16,
            args.values.get("web-root").map(PathBuf::from),
        );
    }
    #[cfg(target_os = "linux")]
    if args.command == Command::RegisterLaunch {
        return launcher::register();
    }
    if args.command == Command::Backends {
        println!("default\n{}", audio::backends().join("\n"));
        return Ok(());
    }
    if args.command == Command::Devices {
        for d in audio::devices(args.value("backend", "default"))? {
            println!(
                "{} [{}]\n  {}\n  {}",
                d.id,
                if d.direction.is_empty() {
                    "Input/Output"
                } else {
                    &d.direction
                },
                d.name,
                d.description
            );
        }
        return Ok(());
    }
    let named_model = args.values.get("nam");
    if named_model.is_some() && args.values.contains_key("preset") {
        return Err("Choose either --nam or --preset".into());
    }
    let local_audio = matches!(
        args.command,
        Command::Open | Command::Play | Command::Serve | Command::Launch
    );
    let mut audio_settings = local_audio.then(settings::AudioSettings::load);
    if let Some(settings) = &mut audio_settings {
        #[cfg(all(target_os = "linux", not(target_env = "musl")))]
        if std::env::var_os("PIPEWIRE_LATENCY").is_none_or(|value| value.is_empty()) {
            let saved = settings.saved.config.buffer_frames as usize;
            let default = if (32..=8192).contains(&saved) {
                saved
            } else {
                BLOCK
            };
            let frames = args.integer("buffer-frames", default, 32, 8192)?;
            // SAFETY: Startup is single-threaded here. Config validation can probe
            // audio backends, so set the per-client hint before validating routing.
            unsafe { std::env::set_var("PIPEWIRE_LATENCY", format!("{frames}/{SAMPLE_RATE}")) };
        }
        settings.validate_routing();
    }
    let use_workspace = local_audio
        && !["archive", "nam", "ir", "reverb-ir"]
            .iter()
            .any(|flag| args.values.contains_key(*flag));
    let (workspace, saved) = if use_workspace {
        let (workspace, saved) = workspace::Workspace::load();
        (Some(workspace), saved)
    } else {
        (None, None)
    };
    let (mut library, saved_state) = match saved {
        Some((library, state)) => (library, Some(state)),
        None => (
            match args.values.get("archive") {
                Some(p) => Library::open(Path::new(p))?,
                None => match named_model {
                    Some(path) => Library::from_nam(NamImport::open(Path::new(path))?)?,
                    None => Library::starter_workspace()?,
                },
            },
            None,
        ),
    };
    let imported = named_model
        .filter(|_| args.values.contains_key("archive"))
        .map(|path| library.add_nam(NamImport::open(Path::new(path))?))
        .transpose()?;
    if args.command == Command::List {
        for p in &library.presets {
            println!("{}", p.name);
            for (i, s) in p.scenes.iter().enumerate() {
                println!("  {}: {}", i + 1, s.title);
            }
        }
        return Ok(());
    }
    let selected = if let Some(imported) = imported {
        imported
    } else if let Some(preset) = args.values.get("preset") {
        library.find(preset)?
    } else if let Some(state) = &saved_state {
        state.preset
    } else {
        0
    };
    let scene = if args.values.contains_key("scene") {
        args.integer("scene", 1, 1, 64)? - 1
    } else if !args.values.contains_key("preset") {
        saved_state.as_ref().map_or(0, |state| state.scene)
    } else {
        0
    };
    library.graph(selected, scene)?;
    for (flag, kind) in [("ir", IrKind::Cabinet), ("reverb-ir", IrKind::Reverb)] {
        if let Some(path) = args.values.get(flag) {
            library.append_ir(selected, scene, IrImport::open(Path::new(path), kind)?)?;
        }
    }
    match args.command {
        Command::Open | Command::Play | Command::Serve | Command::Launch => {
            let mut settings = audio_settings.expect("local audio settings were loaded");
            let start = args.command == Command::Play || settings.has_saved_routing();
            let config = args.config(&settings.saved.config)?;
            let input_db = args.number("input-db", settings.saved.input_db, -36.0, 24.0)?;
            let output_db = args.number("output-db", settings.saved.output_db, -60.0, 6.0)?;
            settings.begin(&config, input_db, output_db);
            let session = session::Session::new(library, input_db, output_db)?;
            session
                .controls
                .mute
                .store(settings.saved.muted, std::sync::atomic::Ordering::Relaxed);
            let port = args.integer("port", 44100, 1, 65535)? as u16;
            let options = server::Options {
                port,
                open_browser: matches!(args.command, Command::Open | Command::Play),
                reuse_existing: args.command == Command::Launch
                    || args.command == Command::Open && args.values.is_empty(),
                start_audio: start,
                web_root: args.values.get("web-root").map(PathBuf::from),
                allow_origin: args.values.get("allow-origin").cloned(),
            };
            server::run(
                server::Setup {
                    session,
                    settings,
                    workspace,
                    config,
                    preset: selected,
                    scene,
                    input_db,
                    output_db,
                },
                options,
            )
        }
        Command::Render | Command::Demo => render(&library, selected, scene, &args),
        _ => unreachable!("these commands return before loading a rig"),
    }
}
fn main() {
    if let Err(error) = run() {
        let message = format!("ToanWood could not start. {error}");
        #[cfg(any(target_os = "macos", all(windows, toanwood_windows_app)))]
        let message = startup_diagnostics(message);
        eprintln!("{message}");
        #[cfg(all(windows, toanwood_windows_app))]
        show_startup_error(&message);
        std::process::exit(1);
    }
}

#[cfg(any(target_os = "macos", all(windows, toanwood_windows_app)))]
fn startup_diagnostics(message: String) -> String {
    use std::io::Write;

    let Some(dirs) = directories::BaseDirs::new() else {
        return message;
    };
    let log = dirs
        .state_dir()
        .unwrap_or_else(|| dirs.data_local_dir())
        .join("toanwood/startup-error.log");
    match settings::write_private_file(&log, |file| Ok(writeln!(file, "{message}")?)) {
        Ok(()) => format!("{message}\n\nDiagnostic log: {}", log.display()),
        Err(error) => format!("{message}\n\nCould not write the diagnostic log: {error}"),
    }
}

#[cfg(all(windows, toanwood_windows_app))]
fn show_startup_error(message: &str) {
    use std::ffi::c_void;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(
            owner: *mut c_void,
            text: *const u16,
            caption: *const u16,
            flags: u32,
        ) -> i32;
    }
    let text: Vec<_> = message.encode_utf16().chain([0]).collect();
    let caption: Vec<_> = "ToanWood Local".encode_utf16().chain([0]).collect();
    // The strings remain NUL-terminated and live for the duration of the dialog.
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), caption.as_ptr(), 0x10) };
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn integer_cli_settings_do_not_silently_truncate() {
        let args = Args {
            command: Command::Open,
            values: HashMap::from([("channel".into(), "1.5".into())]),
        };
        assert!(args.config(&Config::default()).is_err());
    }
}
