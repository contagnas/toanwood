//! Linux JACK playback uses one client so patch bays see both sets of ports.
use super::{Capture, DeviceInfo, DeviceRoute, Meters, Playback};
use crate::{Result, SAMPLE_RATE};
use cpal::{Error, ErrorKind};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

const NAME: &str = "ToanWood";
static PLAYING: AtomicBool = AtomicBool::new(false);

// JACK exposes a server-wide graph, with no physical device handles to list.
// Opening a throwaway client to discover these entries creates visible nodes.
pub(super) fn devices() -> Vec<DeviceInfo> {
    [true, false]
        .into_iter()
        .map(|input| {
            let (id, name, direction) = endpoint(input);
            DeviceInfo {
                id: id.to_string(),
                name: name.into(),
                description: String::new(),
                direction: direction.into(),
                input_channels: if input { (1..=32).collect() } else { vec![] },
            }
        })
        .collect()
}

fn endpoint(input: bool) -> (cpal::DeviceId, &'static str, &'static str) {
    let (id, name, direction) = if input {
        ("input", "JACK Input", "Input")
    } else {
        ("output", "JACK Output", "Output")
    };
    (cpal::DeviceId::new(cpal::HostId::Jack, id), name, direction)
}

fn validate_endpoint(name: &str, input: bool) -> Result<()> {
    let (id, label, direction) = endpoint(input);
    if name == "default"
        || name == id.id()
        || name == label
        || name
            .parse::<cpal::DeviceId>()
            .is_ok_and(|value| value == id)
    {
        return Ok(());
    }
    Err(format!("{direction} device {name:?} not found on JACK; choose {label}").into())
}

struct PlaybackSlot;

impl PlaybackSlot {
    fn acquire() -> Result<Self> {
        PLAYING
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
            .map_err(|_| {
                Error::with_message(ErrorKind::DeviceBusy, "ToanWood is already using JACK")
            })?;
        Ok(Self)
    }
}

impl Drop for PlaybackSlot {
    fn drop(&mut self) {
        PLAYING.store(false, Ordering::Release);
    }
}

pub(super) struct Setup {
    client: jack::Client,
    inputs: Vec<jack::Port<jack::AudioIn>>,
    outputs: Vec<jack::Port<jack::AudioOut>>,
    slot: PlaybackSlot,
}

impl Setup {
    pub(super) fn open(route: &DeviceRoute<'_>) -> Result<Self> {
        validate_endpoint(route.input, true)?;
        validate_endpoint(route.output, false)?;
        // Session closes the previous route and retries a busy device. This
        // lets a route change reuse its client name and port names.
        let slot = PlaybackSlot::acquire()?;
        let (client, _) = jack::Client::new(NAME, jack::ClientOptions::NO_START_SERVER)?;
        let rate = client.sample_rate();
        if rate != SAMPLE_RATE {
            return Err(format!(
                "JACK is running at {rate} Hz. ToanWood requires {SAMPLE_RATE} Hz."
            )
            .into());
        }
        let inputs = (0..route.input_channels)
            .map(|channel| client.register_port(&format!("in_{channel}"), jack::AudioIn::default()))
            .collect::<std::result::Result<_, _>>()?;
        let outputs = (0..route.output_channels)
            .map(|channel| {
                client.register_port(&format!("out_{channel}"), jack::AudioOut::default())
            })
            .collect::<std::result::Result<_, _>>()?;
        Ok(Self {
            client,
            inputs,
            outputs,
            slot,
        })
    }

    pub(super) fn frames(&self) -> u32 {
        self.client.buffer_size()
    }

    pub(super) fn start(
        self,
        capture: Capture,
        playback: Playback,
        meters: &Arc<Meters>,
        errors: impl Fn(Error) + Send + Sync + 'static,
    ) -> Result<Stream> {
        let Self {
            client,
            inputs,
            outputs,
            slot,
        } = self;
        let in_names = inputs
            .iter()
            .map(jack::Port::name)
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let out_names = outputs
            .iter()
            .map(jack::Port::name)
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let frames = client.buffer_size() as usize;
        let process = Process {
            input_buffer: vec![0.0; frames * inputs.len()],
            output_buffer: vec![0.0; frames * outputs.len()],
            inputs,
            outputs,
            capture,
            playback,
        };
        let client = client.activate_async(
            Notifications {
                meters: Arc::clone(meters),
                errors: Box::new(errors),
            },
            process,
        )?;
        let jack = client.as_client();
        let system_inputs = jack.ports(Some("system:capture_.*"), None, jack::PortFlags::empty());
        let system_outputs = jack.ports(Some("system:playback_.*"), None, jack::PortFlags::empty());
        for (from, to) in system_inputs
            .iter()
            .zip(&in_names)
            .chain(out_names.iter().zip(&system_outputs))
        {
            jack.connect_ports_by_name(from, to)
                .map_err(|error| format!("JACK could not connect {from} to {to}: {error}"))?;
        }
        Ok(Stream {
            _client: client,
            _slot: slot,
        })
    }
}

pub(super) struct Stream {
    _client: jack::AsyncClient<Notifications, Process>,
    _slot: PlaybackSlot,
}

struct Process {
    inputs: Vec<jack::Port<jack::AudioIn>>,
    outputs: Vec<jack::Port<jack::AudioOut>>,
    input_buffer: Vec<f32>,
    output_buffer: Vec<f32>,
    capture: Capture,
    playback: Playback,
}

impl jack::ProcessHandler for Process {
    fn buffer_size(&mut self, _: &jack::Client, frames: jack::Frames) -> jack::Control {
        // JACK suspends process callbacks while changing the period.
        self.input_buffer
            .resize(frames as usize * self.inputs.len(), 0.0);
        self.output_buffer
            .resize(frames as usize * self.outputs.len(), 0.0);
        jack::Control::Continue
    }

    fn process(&mut self, _: &jack::Client, scope: &jack::ProcessScope) -> jack::Control {
        let frames = scope.n_frames() as usize;
        let inputs = self.inputs.len();
        let outputs = self.outputs.len();
        let (Some(input), Some(output)) = (
            self.input_buffer.get_mut(..frames * inputs),
            self.output_buffer.get_mut(..frames * outputs),
        ) else {
            self.playback
                .meters
                .backend_xruns
                .fetch_add(1, Ordering::Relaxed);
            self.playback.meters.xruns.fetch_add(1, Ordering::Relaxed);
            for port in &mut self.outputs {
                port.as_mut_slice(scope).fill(0.0);
            }
            return jack::Control::Continue;
        };
        for (channel, port) in self.inputs.iter().enumerate() {
            for (frame, sample) in input.chunks_exact_mut(inputs).zip(port.as_slice(scope)) {
                frame[channel] = *sample;
            }
        }
        self.capture.write(input);
        self.playback.read(output, outputs);
        for (channel, port) in self.outputs.iter_mut().enumerate() {
            for (sample, frame) in port
                .as_mut_slice(scope)
                .iter_mut()
                .zip(output.chunks_exact(outputs))
            {
                *sample = frame[channel];
            }
        }
        jack::Control::Continue
    }
}

struct Notifications {
    meters: Arc<Meters>,
    errors: Box<dyn Fn(Error) + Send + Sync>,
}

impl jack::NotificationHandler for Notifications {
    unsafe fn shutdown(&mut self, _: jack::ClientStatus, _: &str) {
        self.meters.jack_shutdown.store(true, Ordering::Relaxed);
        self.meters.stopped.store(true, Ordering::Relaxed);
    }

    fn sample_rate(&mut self, _: &jack::Client, rate: jack::Frames) -> jack::Control {
        if rate == SAMPLE_RATE {
            return jack::Control::Continue;
        }
        (self.errors)(Error::with_message(
            ErrorKind::StreamInvalidated,
            format!("JACK sample rate changed to {rate} Hz"),
        ));
        jack::Control::Quit
    }

    fn xrun(&mut self, _: &jack::Client) -> jack::Control {
        (self.errors)(ErrorKind::Xrun.into());
        jack::Control::Continue
    }
}
