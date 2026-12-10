//! Publishes a microphone as `liquid/v1/audio/<microphone>/pcm` MQTT messages: 16-bit mono at
//! 48 kHz in 100 ms blocks by default (CONTRACT.md). The input is the system default device or
//! one named with `--device`, such as a USB microphone.

use std::process::ExitCode;
use std::sync::mpsc;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, SampleFormat, StreamConfig};
use liquidmq::{Publisher, host_now_ns};

const USAGE: &str = "usage: micpub [--list] [--device NAME] [--broker host:port] [--microphone cabin] \
[--rate 48000] [--block-ms 100] [--client-id ID]";

struct Args {
    list: bool,
    device: Option<String>,
    broker: String,
    microphone: String,
    rate: u32,
    block_ms: u32,
    client_id: String,
}

/// One block ready to publish: its samples and the host time of its first sample.
struct Block {
    captured_ns: u64,
    first_frame: u64,
    samples: Vec<i16>,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        list: false,
        device: None,
        broker: "127.0.0.1:1883".into(),
        microphone: "cabin".into(),
        rate: 48_000,
        block_ms: 100,
        client_id: "liquid-micpub".into(),
    };
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        if flag == "--list" {
            args.list = true;
            continue;
        }
        let value = it
            .next()
            .ok_or_else(|| format!("{flag} needs a value\n{USAGE}"))?;
        let number = |v: &str| {
            v.parse::<u32>()
                .map_err(|_| format!("{flag}: {v} is not a whole number"))
        };
        match flag.as_str() {
            "--device" => args.device = Some(value),
            "--broker" => args.broker = value,
            "--microphone" => args.microphone = value,
            "--rate" => args.rate = number(&value)?,
            "--block-ms" => args.block_ms = number(&value)?,
            "--client-id" => args.client_id = value,
            _ => return Err(USAGE.into()),
        }
    }
    if args.rate == 0
        || args.block_ms == 0
        || u64::from(args.rate) * u64::from(args.block_ms) % 1000 != 0
    {
        return Err(
            "--rate times --block-ms must be a whole, non-zero number of frames per block".into(),
        );
    }
    Ok(args)
}

fn device_name(device: &Device) -> String {
    device
        .description()
        .map_or_else(|_| "<unnamed>".into(), |d| d.name().to_owned())
}

fn pick_device(name: Option<&str>) -> Result<Device, String> {
    let host = cpal::default_host();
    let Some(wanted) = name else {
        let none = "this machine has no microphone: connect one (USB, headset or an iPhone as a Continuity \
                    microphone), or run without micpub (run.sh --no-mic)";
        let any = host
            .input_devices()
            .map_err(|e| format!("cannot list input devices: {e}"))?
            .next()
            .is_some();
        return if any {
            host.default_input_device().ok_or_else(|| none.into())
        } else {
            Err(none.into())
        };
    };
    let wanted = wanted.to_lowercase();
    host.input_devices()
        .map_err(|e| format!("cannot list input devices: {e}"))?
        .find(|d| device_name(d).to_lowercase().contains(&wanted))
        .ok_or_else(|| format!("no input device's name contains \"{wanted}\"; see micpub --list"))
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let args = parse_args()?;
    if args.list {
        let host = cpal::default_host();
        let default = host.default_input_device().map(|d| device_name(&d));
        for device in host.input_devices().map_err(|e| e.to_string())? {
            let name = device_name(&device);
            let config = device.default_input_config().map_or_else(
                |e| format!("unusable: {e}"),
                |c| {
                    format!(
                        "{} Hz, {} channels, {:?}",
                        c.sample_rate(),
                        c.channels(),
                        c.sample_format()
                    )
                },
            );
            let mark = if Some(&name) == default.as_ref() {
                " (default)"
            } else {
                ""
            };
            println!("{name}{mark}: {config}");
        }
        return Ok(());
    }

    let device = pick_device(args.device.as_deref())?;
    let supported = device
        .default_input_config()
        .map_err(|e| format!("{}: {e}", device_name(&device)))?;
    let config: StreamConfig = supported.config();
    eprintln!(
        "recording {} at {} Hz, {} channels, {:?}; publishing {} Hz mono in {} ms blocks",
        device_name(&device),
        config.sample_rate,
        config.channels,
        supported.sample_format(),
        args.rate,
        args.block_ms
    );

    let (tx, rx) = mpsc::sync_channel::<Block>(32);
    let mut blocks = Blocker::new(
        config.sample_rate,
        config.channels,
        args.rate,
        args.block_ms,
        tx,
    );
    let on_error = |e| eprintln!("the microphone failed: {e}");
    let stream = match supported.sample_format() {
        SampleFormat::F32 => device.build_input_stream(
            config,
            move |data: &[f32], _: &_| blocks.push(data.iter().copied(), host_now_ns()),
            on_error,
            None,
        ),
        SampleFormat::I16 => device.build_input_stream(
            config,
            move |data: &[i16], _: &_| {
                blocks.push(data.iter().map(|&s| f32::from(s) / 32768.0), host_now_ns())
            },
            on_error,
            None,
        ),
        other => {
            return Err(format!(
                "the device delivers {other:?} samples; micpub reads f32 or i16"
            ));
        }
    }
    .map_err(|e| format!("cannot open {}: {e}", device_name(&device)))?;
    stream
        .play()
        .map_err(|e| format!("cannot start {}: {e}", device_name(&device)))?;

    let mut publisher = Publisher::connect(&args.broker, &args.client_id)?;
    let topic = format!("liquid/v1/audio/{}/pcm", args.microphone);
    let rate = args.rate.to_string();
    for block in rx {
        let bytes = block.samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        publisher.publish(
            &topic,
            block.captured_ns,
            &[
                ("rate", rate.clone()),
                ("channels", "1".into()),
                ("first_frame", block.first_frame.to_string()),
            ],
            bytes,
        );
    }
    Err("the microphone stream ended".into())
}

/// Downmixes the device's samples to mono, resamples them linearly to the output rate and cuts
/// them into blocks, each stamped with the host time of its first sample.
struct Blocker {
    in_rate: f64,
    channels: usize,
    block_frames: usize,
    step: f64,
    position: f64,
    previous: f32,
    pending: Vec<i16>,
    produced: u64,
    in_frames: u64,
    anchor: Option<(u64, u64)>,
    tx: mpsc::SyncSender<Block>,
    dropped: u64,
}

impl Blocker {
    fn new(
        in_rate: u32,
        channels: u16,
        out_rate: u32,
        block_ms: u32,
        tx: mpsc::SyncSender<Block>,
    ) -> Self {
        let block_frames =
            usize::try_from(u64::from(out_rate) * u64::from(block_ms) / 1000).unwrap_or(4800);
        Self {
            in_rate: f64::from(in_rate),
            channels: usize::from(channels.max(1)),
            block_frames,
            step: f64::from(in_rate) / f64::from(out_rate),
            position: 0.0,
            previous: 0.0,
            pending: Vec::with_capacity(block_frames),
            produced: 0,
            in_frames: 0,
            anchor: None,
            tx,
            dropped: 0,
        }
    }

    /// Takes one callback's interleaved samples, delivered at host time `now_ns`.
    fn push(&mut self, interleaved: impl Iterator<Item = f32>, now_ns: u64) {
        let samples: Vec<f32> = interleaved.collect();
        let mono: Vec<f32> = samples
            .chunks(self.channels)
            .map(|frame| frame.iter().sum::<f32>() / frame.len() as f32)
            .collect();
        self.resync(now_ns, mono.len() as u64);
        while self.position < mono.len() as f64 {
            let i = self.position.floor();
            let frac = (self.position - i) as f32;
            let index = i as usize;
            let a = if index == 0 {
                self.previous
            } else {
                mono[index - 1]
            };
            let b = mono[index];
            let value = a + (b - a) * frac;
            self.pending
                .push((value.clamp(-1.0, 1.0) * 32767.0).round() as i16);
            if self.pending.len() == self.block_frames {
                let block = Block {
                    captured_ns: self.time_of(self.produced),
                    first_frame: self.produced,
                    samples: std::mem::replace(
                        &mut self.pending,
                        Vec::with_capacity(self.block_frames),
                    ),
                };
                self.produced += self.block_frames as u64;
                if self.tx.try_send(block).is_err() {
                    self.dropped += 1;
                    if self.dropped.is_power_of_two() {
                        eprintln!(
                            "dropped {} audio blocks: publishing is too slow",
                            self.dropped
                        );
                    }
                }
            }
            self.position += self.step;
        }
        self.position -= mono.len() as f64;
        self.previous = mono.last().copied().unwrap_or(self.previous);
        self.in_frames += mono.len() as u64;
    }

    /// Keeps the host time of input frame 0 from the sample count, and moves it only when the
    /// host clock says a callback of `frames` frames, ending `now_ns`, began more than 20 ms from
    /// where the sample count puts it: at the start, and after a gap in the device's delivery.
    fn resync(&mut self, now_ns: u64, frames: u64) {
        let began_ns = now_ns.saturating_sub(self.frames_ns(frames));
        let expected = self
            .anchor
            .map(|(ns, at)| ns + self.frames_ns(self.in_frames - at));
        if expected.is_none_or(|e| e.abs_diff(began_ns) > 20_000_000) {
            if expected.is_some() {
                eprintln!("the microphone's timing jumped; re-synchronising to the host clock");
            }
            self.anchor = Some((began_ns, self.in_frames));
        }
    }

    /// Returns the host time of output frame `frame`.
    fn time_of(&self, frame: u64) -> u64 {
        let (ns, at) = self.anchor.unwrap_or((0, 0));
        #[allow(
            clippy::cast_precision_loss,
            reason = "hours of frames are far below 2^52"
        )]
        let in_frame = frame as f64 * self.step;
        #[allow(
            clippy::cast_precision_loss,
            reason = "hours of frames are far below 2^52"
        )]
        let offset = (in_frame - at as f64) / self.in_rate * 1e9;
        (ns as f64 + offset).max(0.0) as u64
    }

    fn frames_ns(&self, frames: u64) -> u64 {
        #[allow(
            clippy::cast_precision_loss,
            reason = "hours of frames are far below 2^52"
        )]
        let ns = frames as f64 / self.in_rate * 1e9;
        ns as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stereo_at_44100_becomes_mono_blocks_at_48000() {
        let (tx, rx) = mpsc::sync_channel(64);
        let mut blocker = Blocker::new(44_100, 2, 48_000, 100, tx);
        let tone: Vec<f32> = (0..44_100)
            .flat_map(|i| {
                let s =
                    (f64::from(i) * 440.0 * std::f64::consts::TAU / 44_100.0).sin() as f32 * 0.5;
                [s, s]
            })
            .collect();
        let start_ns = 5_000_000_000u64;
        for (i, chunk) in tone.chunks(512 * 2).enumerate() {
            let delivered_ns = start_ns
                + (i as u64 + 1) * 512 * 1_000_000_000 / 44_100
                + (i as u64 % 3) * 2_000_000;
            blocker.push(chunk.iter().copied(), delivered_ns);
        }
        let blocks: Vec<Block> = rx.try_iter().collect();
        assert_eq!(blocks.len(), 10);
        assert!(blocks.iter().all(|b| b.samples.len() == 4800));
        assert_eq!(
            blocks.iter().map(|b| b.first_frame).collect::<Vec<_>>(),
            (0..10).map(|i| i * 4800).collect::<Vec<_>>()
        );
        let peak = blocks[5]
            .samples
            .iter()
            .map(|s| s.unsigned_abs())
            .max()
            .unwrap_or(0);
        assert!((16_000..=16_400).contains(&peak), "peak {peak}");
        let gaps: Vec<u64> = blocks
            .windows(2)
            .map(|w| w[1].captured_ns - w[0].captured_ns)
            .collect();
        assert!(
            gaps.iter().all(|&g| g.abs_diff(100_000_000) < 1_000),
            "gaps {gaps:?}"
        );
        assert!(
            blocks[0].captured_ns.abs_diff(start_ns) < 1_000_000,
            "first block at {}",
            blocks[0].captured_ns
        );
    }
}
