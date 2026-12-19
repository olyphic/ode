#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod decoder;
mod ring;

use std::io::{self, BufRead, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use decoder::Decoder;
use ring::{RATE, Ring};
use serde::Deserialize;
use serde_json::{Value, json};

const MAX_CONTROL: usize = 16 * 1024;
const CHUNK_FRAMES: usize = 4096;

#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Command {
    Play {},
    Pause {},
    Seek { position_ms: u64 },
    Mute { muted: bool },
    Stop {},
}

fn emit(event: Value) {
    let mut out = io::stdout().lock();
    if serde_json::to_writer(&mut out, &event).is_err() ||
        writeln!(out).is_err() ||
        out.flush().is_err()
    {
        std::process::exit(0);
    }
}

fn read_control(sender: mpsc::SyncSender<Command>) {
    std::thread::spawn(move || {
        let mut input = io::stdin().lock();
        loop {
            let mut line = Vec::with_capacity(256);
            let read = input.by_ref().take((MAX_CONTROL + 1) as u64).read_until(b'\n', &mut line);
            match read {
                Ok(0) | Err(_) => std::process::exit(0),
                Ok(_) if line.len() > MAX_CONTROL || !line.ends_with(b"\n") => {
                    std::process::exit(1);
                },
                _ => {},
            }
            match serde_json::from_slice::<Command>(&line) {
                Ok(command) => {
                    match sender.try_send(command) {
                        Ok(()) => {},
                        Err(mpsc::TrySendError::Disconnected(_)) => return,
                        Err(mpsc::TrySendError::Full(_)) => {
                            std::process::exit(1);
                        },
                    }
                },
                Err(_) => {
                    std::process::exit(1);
                },
            }
        }
    });
}

fn record_output_error(ring: &Ring, error: cpal::Error) {
    // CPAL reports these notices through the error callback although the stream remains usable.
    // This callback may run on the real-time audio thread: use only atomic operations here.
    match error.kind() {
        cpal::ErrorKind::Xrun => {
            ring.output_xruns.fetch_add(1, Ordering::Relaxed);
        },
        cpal::ErrorKind::DeviceChanged | cpal::ErrorKind::RealtimeDenied => {},
        _ => ring.failed.store(true, Ordering::Release),
    }
}

fn output_stream(ring: &Arc<Ring>) -> Result<cpal::Stream, String> {
    let host = cpal::default_host();
    let device = host.default_output_device().ok_or("no audio output device")?;
    let configs = device
        .supported_output_configs()
        .map_err(|_| "audio device configuration failed")?;
    let config = configs
        .filter(|range| {
            range.channels() == 2 &&
                range.min_sample_rate() <= RATE as u32 &&
                range.max_sample_rate() >= RATE as u32
        })
        .find(|range| {
            matches!(
                range.sample_format(),
                cpal::SampleFormat::F32 | cpal::SampleFormat::I16 | cpal::SampleFormat::U16
            )
        })
        .ok_or("output device does not support 48 kHz stereo")?
        .with_sample_rate(RATE as u32);
    let failed = ring.clone();
    let error = move |error| record_output_error(&failed, error);
    let mut consumer = ring.consumer();
    let stream = match config.sample_format() {
        cpal::SampleFormat::F32 => {
            device.build_output_stream(
                config.config(),
                move |data: &mut [f32], _| consumer.render(data, |x| x),
                error,
                Some(Duration::from_secs(10)),
            )
        },
        cpal::SampleFormat::I16 => {
            device.build_output_stream(
                config.config(),
                move |data: &mut [i16], _| {
                    consumer.render(data, |x| (x * i16::MAX as f32).round() as i16)
                },
                error,
                Some(Duration::from_secs(10)),
            )
        },
        cpal::SampleFormat::U16 => {
            device.build_output_stream(
                config.config(),
                move |data: &mut [u16], _| {
                    consumer.render(data, |x| ((x + 1.0) * 0.5 * u16::MAX as f32).round() as u16)
                },
                error,
                Some(Duration::from_secs(10)),
            )
        },
        _ => return Err("unsupported output sample format".into()),
    }
    .map_err(|_| "audio output stream failed")?;
    // The native callback remains running while logical playback is paused so
    // it can acknowledge seek/reset epochs without waiting or taking a lock.
    stream.play().map_err(|_| "audio output device failed to start")?;
    Ok(stream)
}

fn state(generation: u64, name: &str, ring: &Ring) {
    emit(
        json!({"event":"state", "generation":generation, "state":name, "position_ms":ring.progress().0}),
    );
}

fn run(path: PathBuf, generation: u64, probe: bool, lease: Option<PathBuf>) -> Result<(), String> {
    let (sender, commands) = mpsc::sync_channel(8);
    if !probe {
        read_control(sender);
    }
    // App integration uses a shared parent+child lease; the janitor requires an
    // exclusive lock. Retain this independently opened handle for the full
    // decoder/device lifetime, including after the parent dies.
    let _lease = lease
        .map(|path| {
            let file =
                std::fs::File::open(path).map_err(|_| "audio workspace lease unavailable")?;
            file.try_lock_shared().map_err(|_| "audio workspace lease unavailable")?;
            Ok::<_, String>(file)
        })
        .transpose()?;
    let mut decoder = Decoder::open(&path)?;
    let duration = decoder.duration_ms();
    let mut buffer = vec![0.0; CHUNK_FRAMES * 2];
    if probe {
        let mut frames: u64 = 0;
        let mut nonzero: u64 = 0;
        let mut peak: f32 = 0.0;
        loop {
            let read = decoder.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            frames += read as u64;
            for sample in &buffer[..read * 2] {
                if !sample.is_finite() {
                    return Err("nonfinite decoded sample".into());
                }
                if sample.abs() > 0.00001 {
                    nonzero += 1;
                }
                peak = peak.max(sample.abs());
            }
        }
        emit(
            json!({"event":"probe", "generation":generation,"duration_ms":duration,"decoded_frames":frames,"nonzero_samples":nonzero,"peak":peak}),
        );
        return Ok(());
    }
    let ring = Arc::new(Ring::new());
    let _stream = output_stream(&ring)?;
    emit(
        json!({"event":"ready", "generation":generation,"duration_ms":duration,"sample_rate":RATE,"channels":2}),
    );
    let mut ended = false;
    let mut announced_end = false;
    let mut last_progress = Instant::now();
    loop {
        if ring.failed.load(Ordering::Acquire) {
            return Err("audio output device failed".into());
        }
        while let Ok(command) = commands.try_recv() {
            match command {
                Command::Play {} => {
                    if ended && ring.buffered() == 0 {
                        ring.playing.store(false, Ordering::Release);
                        decoder.seek(0)?;
                        ring.reset(0);
                        ended = false;
                        announced_end = false;
                    }
                    ring.playing.store(true, Ordering::Release);
                    state(generation, "playing", &ring);
                },
                Command::Pause {} => {
                    ring.playing.store(false, Ordering::Release);
                    state(generation, "paused", &ring);
                },
                Command::Seek { position_ms } => {
                    let was_playing = ring.playing.swap(false, Ordering::AcqRel);
                    let actual = decoder.seek(position_ms)?;
                    ring.reset(actual);
                    ended = false;
                    announced_end = false;
                    ring.playing.store(was_playing, Ordering::Release);
                    state(generation, if was_playing { "playing" } else { "paused" }, &ring);
                },
                Command::Mute { muted } => {
                    ring.muted.store(muted, Ordering::Release);
                },
                Command::Stop {} => {
                    ring.playing.store(false, Ordering::Release);
                    state(generation, "stopped", &ring);
                    return Ok(());
                },
            }
        }
        if !ended && ring.free() >= CHUNK_FRAMES {
            let read = decoder.read(&mut buffer)?;
            if read == 0 {
                ended = true;
            } else {
                ring.push(&buffer[..read * 2]);
            }
        }
        if ended && ring.buffered() == 0 && !announced_end {
            ring.playing.store(false, Ordering::Release);
            announced_end = true;
            let observed_duration = ring.progress().0;
            emit(
                json!({"event":"state", "generation":generation,"state":"ended","position_ms":observed_duration,"duration_ms":observed_duration}),
            );
        }
        if last_progress.elapsed() >= Duration::from_millis(250) {
            let (position, consumed) = ring.progress();
            emit(
                json!({"event":"progress", "generation":generation,"position_ms":position,"consumed_frames":consumed,"buffered_frames":ring.buffered(),"underflows":ring.underflows.load(Ordering::Relaxed),"output_xruns":ring.output_xruns.load(Ordering::Relaxed)}),
            );
            last_progress = Instant::now();
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn main() {
    let mut args = std::env::args_os().skip(1);
    let mut path = None;
    let mut generation = 0;
    let mut probe = false;
    let mut lease = None;
    while let Some(arg) = args.next() {
        if arg == "--version" {
            println!(
                "ode-audio {} (FFmpeg audio; ogg/opus,wav/pcm,mp3; CPAL 0.18.2; protocol 1)",
                env!("CARGO_PKG_VERSION")
            );
            return;
        } else if arg == "--input" {
            path = args.next().map(PathBuf::from);
        } else if arg == "--lease" {
            lease = args.next().map(PathBuf::from);
        } else if arg == "--generation" {
            generation = args
                .next()
                .and_then(|s| s.to_str().and_then(|s| s.parse().ok()))
                .unwrap_or(0);
        } else if arg == "--probe" {
            probe = true;
        } else {
            eprintln!("usage: ode-audio --input PRIVATE_FILE --generation NUMBER [--probe]");
            std::process::exit(2);
        }
    }
    let result = path
        .ok_or_else(|| "audio input missing".into())
        .and_then(|path| run(path, generation, probe, lease));
    if let Err(error) = result {
        emit(json!({"event":"error", "generation":generation,"message":error}));
        // The supervisor retains the parent file lease through exact-process
        // reap and imposes the native-stop deadline if a destructor blocks.
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn output_callback_notices_are_nonfatal_and_device_faults_stay_fatal() {
        let ring = Ring::new();
        for kind in [
            cpal::ErrorKind::Xrun,
            cpal::ErrorKind::DeviceChanged,
            cpal::ErrorKind::RealtimeDenied,
        ] {
            record_output_error(&ring, cpal::Error::new(kind));
            assert!(!ring.failed.load(Ordering::Acquire));
        }
        assert_eq!(ring.output_xruns.load(Ordering::Relaxed), 1);
        for kind in [
            cpal::ErrorKind::DeviceBusy,
            cpal::ErrorKind::DeviceNotAvailable,
            cpal::ErrorKind::HostUnavailable,
            cpal::ErrorKind::InvalidInput,
            cpal::ErrorKind::PermissionDenied,
            cpal::ErrorKind::ResourceExhausted,
            cpal::ErrorKind::StreamInvalidated,
            cpal::ErrorKind::UnsupportedConfig,
            cpal::ErrorKind::UnsupportedOperation,
            cpal::ErrorKind::BackendError,
            cpal::ErrorKind::Other,
        ] {
            let ring = Ring::new();
            record_output_error(&ring, cpal::Error::new(kind));
            assert!(ring.failed.load(Ordering::Acquire), "{kind:?} must remain fatal");
            record_output_error(&ring, cpal::Error::new(cpal::ErrorKind::Xrun));
            assert!(ring.failed.load(Ordering::Acquire), "a notice cannot clear a fault");
            assert_eq!(ring.output_xruns.load(Ordering::Relaxed), 1);
        }
    }

    #[test]
    fn protocol_rejects_extra_fields_and_invalid_positions() {
        assert!(serde_json::from_str::<Command>(r#"{"op":"play","path":"other"}"#).is_err());
        assert!(serde_json::from_str::<Command>(r#"{"op":"seek","position_ms":-1}"#).is_err());
        assert!(serde_json::from_str::<Command>(r#"{"op":"seek","position_ms":null}"#).is_err());
        assert!(serde_json::from_str::<Command>(r#"{"op":"seek","position_ms":42}"#).is_ok());
    }
}
