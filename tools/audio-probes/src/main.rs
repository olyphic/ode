//! Test-only bounded capture of an output endpoint, never the default microphone.
use std::fs::OpenOptions;
use std::io::{BufWriter, Write};
use std::path::PathBuf;

use serde::Serialize;

#[cfg(any(target_os = "macos", target_os = "windows"))]
mod scenario;

const MAX_DURATION_MS: u64 = 120_000;
const MAX_RAW_BYTES: u64 = 128 * 1024 * 1024;
const SIGNAL_THRESHOLD: f64 = 0.0001;

struct Options {
    duration_ms: u64,
    window_ms: u64,
    raw: Option<PathBuf>,
    report: Option<PathBuf>,
    device_id: Option<String>,
    list: bool,
    helper: Option<PathBuf>,
    input: Option<PathBuf>,
}

impl Options {
    fn parse(args: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut result = Self {
            duration_ms: 10_000,
            window_ms: 100,
            raw: None,
            report: None,
            device_id: None,
            list: false,
            helper: None,
            input: None,
        };
        let mut args = args;
        while let Some(arg) = args.next() {
            if arg == "--list" {
                result.list = true;
                continue;
            }
            if arg == "--help" || arg == "-h" {
                return Err("Usage: ode-audio-output-probe [--list] [--duration-ms 10000] [--window-ms 100] [--device-id ID] [--raw capture.f32le] [--report capture.json] [--helper ABS --input ABS --duration-ms 30000]".into());
            }
            let value = args.next().ok_or_else(|| format!("Missing value for {arg}"))?;
            match arg.as_str() {
                "--duration-ms" => {
                    result.duration_ms = value.parse().map_err(|_| "Invalid duration")?
                },
                "--window-ms" => result.window_ms = value.parse().map_err(|_| "Invalid window")?,
                "--raw" => result.raw = Some(value.into()),
                "--report" => result.report = Some(value.into()),
                "--device-id" => result.device_id = Some(value),
                "--helper" => result.helper = Some(value.into()),
                "--input" => result.input = Some(value.into()),
                _ => return Err(format!("Unknown option: {arg}")),
            }
        }
        if !(1..=MAX_DURATION_MS).contains(&result.duration_ms) {
            return Err(format!("Duration must be 1..={MAX_DURATION_MS} ms"));
        }
        if !(20..=1000).contains(&result.window_ms) {
            return Err("Window must be 20..=1000 ms".into());
        }
        if result.raw.is_some() && result.raw == result.report {
            return Err("Raw and report destinations must differ".into());
        }
        if result.helper.is_some() != result.input.is_some() {
            return Err("--helper and --input must be provided together".into());
        }
        if result.helper.is_some() && result.duration_ms < 15_000 {
            return Err(
                "Integrated scenario needs at least 15000 ms; use --duration-ms 30000".into()
            );
        }
        Ok(result)
    }
}

#[derive(Default, Serialize)]
struct Window {
    start_ms: u64,
    end_ms: u64,
    samples: u64,
    nonzero_samples: u64,
    invalid_samples: u64,
    peak: f64,
    rms: Option<f64>,
    /// No callbacks is unobserved, not evidence of sampled silence.
    observed: bool,
    has_signal: bool,
    tone_440_fraction: Option<f64>,
    tone_880_fraction: Option<f64>,
    #[serde(skip)]
    mono_samples: u64,
    #[serde(skip)]
    mono_squared: f64,
    #[serde(skip)]
    tone_sin: [f64; 2],
    #[serde(skip)]
    tone_cos: [f64; 2],
    #[serde(skip)]
    sum_squared: f64,
}

impl Window {
    fn add(&mut self, data: &[f32]) {
        self.samples += data.len() as u64;
        for sample in data {
            let sample = f64::from(*sample);
            if !sample.is_finite() {
                self.invalid_samples += 1;
                continue;
            }
            let absolute = sample.abs();
            self.peak = self.peak.max(absolute);
            self.nonzero_samples += u64::from(absolute > SIGNAL_THRESHOLD);
            self.sum_squared += sample * sample;
        }
    }

    fn add_capture(&mut self, data: &[f32], channels: usize, first_channel: usize, rate: u32) {
        self.add(data);
        for (index, sample) in data.iter().enumerate() {
            if !(index + first_channel).is_multiple_of(channels) {
                continue;
            }
            let sample = f64::from(*sample);
            if sample.is_finite() {
                self.mono_squared += sample * sample;
                for (tone, frequency) in [440.0, 880.0].iter().enumerate() {
                    let angle = std::f64::consts::TAU * frequency * self.mono_samples as f64 /
                        f64::from(rate);
                    self.tone_sin[tone] += sample * angle.sin();
                    self.tone_cos[tone] += sample * angle.cos();
                }
            }
            self.mono_samples += 1;
        }
    }

    fn finish(&mut self) {
        self.observed = self.samples != 0;
        let valid = self.samples - self.invalid_samples;
        self.rms = (valid != 0).then(|| (self.sum_squared / valid as f64).sqrt());
        self.has_signal = self.rms.is_some_and(|rms| rms > SIGNAL_THRESHOLD);
        let fraction = |tone: usize| {
            (self.mono_samples > 0 && self.mono_squared > 0.0).then(|| {
                2.0 * (self.tone_sin[tone].powi(2) + self.tone_cos[tone].powi(2)) /
                    (self.mono_samples as f64 * self.mono_squared)
            })
        };
        self.tone_440_fraction = fraction(0);
        self.tone_880_fraction = fraction(1);
    }
}

#[derive(Clone, Serialize)]
struct StreamErrorRecord {
    source: &'static str,
    kind: String,
    message: String,
    /// None means the native stream failed before the measurement clock armed.
    elapsed_ms: Option<u64>,
    setup_elapsed_ms: u64,
    before_first_packet: bool,
}

fn accepts_first_packet_xrun(errors: &[StreamErrorRecord]) -> bool {
    matches!(errors, [error] if error.source == "capture" &&
        error.kind == "Xrun" && error.elapsed_ms.is_none() && error.before_first_packet)
}

#[derive(Serialize)]
struct Report {
    schema: u32,
    kind: &'static str,
    backend: &'static str,
    cpal_version: &'static str,
    device: String,
    device_id: String,
    sample_rate: u32,
    channels: u16,
    input_sample_format: String,
    requested_capture_buffer_frames: Option<u32>,
    requested_capture_buffer_ms: Option<f64>,
    capture_buffer_purpose: Option<&'static str>,
    /// An owned zero-valued native output stream keeps WASAPI's endpoint active.
    /// The captured samples still come from the actual output mixer.
    keepalive_output: bool,
    keepalive_output_purpose: Option<&'static str>,
    raw_format: &'static str,
    requested_duration_ms: u64,
    actual_duration_ms: u64,
    window_ms: u64,
    samples: u64,
    raw_samples: u64,
    dropped_packets: u64,
    dropped_samples: u64,
    stream_errors: Vec<String>,
    stream_error_records: Vec<StreamErrorRecord>,
    startup_errors: Vec<StreamErrorRecord>,
    startup_warmup_ms: u64,
    startup_warmup_actual_ms: u64,
    startup_packet_received: bool,
    startup_xrun_accepted: bool,
    startup_error_policy: &'static str,
    windows: Vec<Window>,
    total: Window,
    complete: bool,
    /// A known positive-control tone is still required; this does not assert a test pass.
    positive_signal_observed: bool,
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    scenario: Option<scenario::Result>,
}

fn emit(value: &impl Serialize) -> Result<(), String> {
    let stdout = std::io::stdout();
    let mut stdout = stdout.lock();
    serde_json::to_writer(&mut stdout, value).map_err(|error| error.to_string())?;
    writeln!(stdout)
        .and_then(|_| stdout.flush())
        .map_err(|error| error.to_string())
}

fn new_writer(path: &PathBuf) -> Result<BufWriter<std::fs::File>, String> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map(BufWriter::new)
        .map_err(|error| format!("Cannot create {}: {error}", path.display()))
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
mod native {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::mpsc::{self, SyncSender};
    use std::sync::{Arc, OnceLock};
    use std::time::{Duration, Instant};

    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::{Device, FromSample, Sample, SampleFormat, SizedSample, Stream, StreamConfig};

    use super::*;

    const PACKET_SAMPLES: usize = 4096;
    // Constant upper bound, roughly 2 MiB even if the report/raw writer stalls.
    const QUEUE_PACKETS: usize = 128;

    struct CaptureClock {
        armed: OnceLock<Instant>,
        setup_start: Instant,
        first_packet_seen: AtomicBool,
    }

    struct Packet {
        elapsed_ms: u64,
        used: usize,
        first_channel: usize,
        values: [f32; PACKET_SAMPLES],
    }

    fn capture_stream<T: SizedSample + Copy>(
        device: &Device,
        config: StreamConfig,
        tx: SyncSender<Packet>,
        error_tx: SyncSender<StreamErrorRecord>,
        clock: Arc<CaptureClock>,
        dropped_packets: Arc<AtomicU64>,
        dropped_samples: Arc<AtomicU64>,
    ) -> Result<Stream, String>
    where
        f32: FromSample<T>,
    {
        let channels = usize::from(config.channels);
        let error_clock = clock.clone();
        device
            .build_input_stream::<T, _, _>(
                config,
                move |data, _| {
                    // The native error callback precedes this callback for the
                    // first GetBuffer packet. Preserve that exact boundary.
                    if !data.is_empty() {
                        clock.first_packet_seen.store(true, Ordering::Release);
                    }
                    let Some(start) = clock.armed.get() else {
                        return;
                    };
                    for (chunk_index, chunk) in data.chunks(PACKET_SAMPLES).enumerate() {
                        let mut packet = Packet {
                            elapsed_ms: start.elapsed().as_millis() as u64,
                            used: chunk.len(),
                            first_channel: (chunk_index * PACKET_SAMPLES) % channels,
                            values: [0.0; PACKET_SAMPLES],
                        };
                        for (destination, source) in packet.values.iter_mut().zip(chunk) {
                            *destination = f32::from_sample(*source);
                        }
                        if tx.try_send(packet).is_err() {
                            dropped_packets.fetch_add(1, Ordering::Relaxed);
                            dropped_samples.fetch_add(chunk.len() as u64, Ordering::Relaxed);
                        }
                    }
                },
                move |error| {
                    let _ = error_tx.try_send(StreamErrorRecord {
                        source: "capture",
                        kind: format!("{:?}", error.kind()),
                        message: error.to_string(),
                        elapsed_ms: error_clock
                            .armed
                            .get()
                            .map(|start| start.elapsed().as_millis() as u64),
                        setup_elapsed_ms: error_clock.setup_start.elapsed().as_millis() as u64,
                        before_first_packet: !error_clock.first_packet_seen.load(Ordering::Acquire),
                    });
                },
                Some(Duration::from_secs(5)),
            )
            .map_err(|error| format!("Output loopback could not start: {error}"))
    }

    #[cfg(target_os = "windows")]
    fn keepalive_stream<T: SizedSample>(
        device: &Device,
        config: StreamConfig,
        error_tx: SyncSender<StreamErrorRecord>,
        clock: Arc<CaptureClock>,
    ) -> Result<Stream, String> {
        device
            .build_output_stream::<T, _, _>(
                config,
                |data, _| data.fill(T::EQUILIBRIUM),
                move |error| {
                    let _ = error_tx.try_send(StreamErrorRecord {
                        source: "keepalive_output",
                        kind: format!("{:?}", error.kind()),
                        message: error.to_string(),
                        elapsed_ms: clock
                            .armed
                            .get()
                            .map(|start| start.elapsed().as_millis() as u64),
                        setup_elapsed_ms: clock.setup_start.elapsed().as_millis() as u64,
                        before_first_packet: !clock.first_packet_seen.load(Ordering::Acquire),
                    });
                },
                Some(Duration::from_secs(5)),
            )
            .map_err(|error| format!("Silent output keepalive could not start: {error}"))
    }

    pub(super) fn run(options: Options) -> Result<(), String> {
        let host = cpal::default_host();
        if options.list {
            let devices: Vec<_> = host
                .output_devices()
                .map_err(|e| e.to_string())?
                .map(|device| {
                    serde_json::json!({
                        "device": device.to_string(),
                        "id": device.id().map(|id| id.to_string()).ok(),
                        "duplex": device.supports_input(),
                    })
                })
                .collect();
            return emit(&serde_json::json!({"kind":"output_devices", "devices": devices}));
        }
        let device = if let Some(id) = options.device_id.as_ref() {
            // Enumerate output endpoints only. Never fall back to an input endpoint.
            host.output_devices()
                .map_err(|e| e.to_string())?
                .find(|device| device.id().is_ok_and(|actual| actual.to_string() == *id))
        } else {
            host.default_output_device()
        }
        .ok_or("No matching output device")?;
        #[cfg(target_os = "macos")]
        if device.supports_input() {
            return Err("The output device is duplex: CPAL would capture its input instead of creating a process tap. Refusing possible microphone capture; use an output-only endpoint or a separately reviewed native process-tap probe.".into());
        }
        let supported = device.default_output_config().map_err(|error| error.to_string())?;
        let config = supported.config();
        if config.channels == 0 || config.channels > 8 || config.sample_rate > 192_000 {
            return Err("Output config exceeds probe bounds (1..8 channels, <=192 kHz)".into());
        }
        // Keep the rendering clock unchanged. WASAPI's default capture ring
        // can be its minimum size; a test VM needs room for scheduler jitter.
        // This requests storage/latency, not a different callback period.
        let requested_capture_buffer_frames =
            cfg!(target_os = "windows").then_some((config.sample_rate / 10).max(1));
        let requested_capture_buffer_ms = requested_capture_buffer_frames
            .map(|frames| f64::from(frames) * 1000.0 / f64::from(config.sample_rate));
        let mut capture_config = config;
        if let Some(frames) = requested_capture_buffer_frames {
            capture_config.buffer_size = cpal::BufferSize::Fixed(frames);
        }
        let maximum_raw = u64::from(config.sample_rate) *
            u64::from(config.channels) *
            (options.duration_ms + 1000) *
            4 /
            1000;
        if options.raw.is_some() && maximum_raw > MAX_RAW_BYTES {
            return Err("Requested raw capture exceeds 128 MiB budget; shorten duration".into());
        }
        let mut raw = options.raw.as_ref().map(new_writer).transpose()?;
        let mut report_file = options.report.as_ref().map(new_writer).transpose()?;
        let (tx, rx) = mpsc::sync_channel(QUEUE_PACKETS);
        let (error_tx, error_rx) = mpsc::sync_channel(16);
        let dropped_packets = Arc::new(AtomicU64::new(0));
        let dropped_samples = Arc::new(AtomicU64::new(0));
        let clock = Arc::new(CaptureClock {
            armed: OnceLock::new(),
            setup_start: Instant::now(),
            first_packet_seen: AtomicBool::new(false),
        });
        emit(
            &serde_json::json!({"kind":"starting", "capture":"output_loopback", "microphone":false}),
        )?;
        // WASAPI loopback can stop delivering packets when the last rendering
        // stream exits. Keep this same endpoint clocked with actual zero-valued
        // output before arming capture and through the post-stop phase. Mixing
        // zeros cannot hide a sounding helper. Never manufacture capture data.
        #[cfg(target_os = "windows")]
        let keepalive = {
            macro_rules! output {
                ($sample:ty) => {
                    keepalive_stream::<$sample>(
                        &device,
                        config.clone(),
                        error_tx.clone(),
                        clock.clone(),
                    )?
                };
            }
            let output = match supported.sample_format() {
                SampleFormat::F32 => output!(f32),
                SampleFormat::F64 => output!(f64),
                SampleFormat::I8 => output!(i8),
                SampleFormat::I16 => output!(i16),
                SampleFormat::I32 => output!(i32),
                SampleFormat::I64 => output!(i64),
                SampleFormat::U8 => output!(u8),
                SampleFormat::U16 => output!(u16),
                SampleFormat::U32 => output!(u32),
                SampleFormat::U64 => output!(u64),
                other => {
                    return Err(format!("Unsupported keepalive output sample format {other:?}"));
                },
            };
            output
                .play()
                .map_err(|error| format!("Silent output keepalive failed: {error}"))?;
            output
        };
        macro_rules! stream {
            ($sample:ty) => {
                capture_stream::<$sample>(
                    &device,
                    capture_config.clone(),
                    tx,
                    error_tx,
                    clock.clone(),
                    dropped_packets.clone(),
                    dropped_samples.clone(),
                )?
            };
        }
        let stream = match supported.sample_format() {
            SampleFormat::F32 => stream!(f32),
            SampleFormat::F64 => stream!(f64),
            SampleFormat::I8 => stream!(i8),
            SampleFormat::I16 => stream!(i16),
            SampleFormat::I32 => stream!(i32),
            SampleFormat::I64 => stream!(i64),
            SampleFormat::U8 => stream!(u8),
            SampleFormat::U16 => stream!(u16),
            SampleFormat::U32 => stream!(u32),
            SampleFormat::U64 => stream!(u64),
            other => return Err(format!("Unsupported output sample format {other:?}")),
        };
        stream.play().map_err(|e| e.to_string())?;
        let warmup_started = Instant::now();
        let startup_warmup_ms = if cfg!(target_os = "windows") { 1000 } else { 0 };
        if startup_warmup_ms != 0 {
            // Keep native capture and the silent render clock active, but do
            // not retain PCM or start the helper until measurement is armed.
            std::thread::sleep(Duration::from_millis(startup_warmup_ms));
        }
        let startup_packet_received = clock.first_packet_seen.load(Ordering::Acquire);
        let startup_warmup_actual_ms = warmup_started.elapsed().as_millis() as u64;
        let capture_ready = !cfg!(target_os = "windows") || startup_packet_received;
        let start = Instant::now();
        let _ = clock.armed.set(start);
        emit(&serde_json::json!({
            "kind":"ready", "capture":"output_loopback", "microphone":false,
            "device":device.to_string(), "sample_rate":config.sample_rate,
            "channels":config.channels, "elapsed_ms":start.elapsed().as_millis(),
            "keepalive_output":cfg!(target_os = "windows"),
            "startup_warmup_ms":startup_warmup_ms,
            "startup_warmup_actual_ms":startup_warmup_actual_ms,
            "startup_packet_received":startup_packet_received,
            "capture_ready":capture_ready,
            "requested_capture_buffer_frames":requested_capture_buffer_frames,
            "requested_capture_buffer_ms":requested_capture_buffer_ms,
        }))?;
        let deadline = start +
            Duration::from_millis(if capture_ready {
                options.duration_ms
            } else {
                0
            });
        let count = options.duration_ms.div_ceil(options.window_ms) as usize;
        let mut report = Report {
            schema: 1,
            kind: "output_loopback_report",
            backend: if cfg!(target_os = "macos") {
                "coreaudio_process_tap"
            } else {
                "wasapi_loopback"
            },
            cpal_version: "0.18.2",
            device: device.to_string(),
            device_id: device.id().map_err(|e| e.to_string())?.to_string(),
            sample_rate: config.sample_rate,
            channels: config.channels,
            input_sample_format: format!("{:?}", supported.sample_format()),
            requested_capture_buffer_frames,
            requested_capture_buffer_ms,
            capture_buffer_purpose: cfg!(target_os = "windows").then_some(
                "Test-only approximately 100 ms WASAPI capture ring tolerates VM scheduling jitter; callback period and playback helper configuration are unchanged; armed XRUNs remain failures",
            ),
            keepalive_output: cfg!(target_os = "windows"),
            keepalive_output_purpose: cfg!(target_os = "windows").then_some(
                "Owned zero-valued output keeps the WASAPI mixer producing observable packets after the helper exits; capture contains received mixer samples only",
            ),
            raw_format: "interleaved float32 little-endian; received packets only; no invented silence",
            requested_duration_ms: options.duration_ms,
            actual_duration_ms: 0,
            window_ms: options.window_ms,
            samples: 0,
            raw_samples: 0,
            dropped_packets: 0,
            dropped_samples: 0,
            stream_errors: Vec::new(),
            stream_error_records: Vec::new(),
            startup_errors: Vec::new(),
            startup_warmup_ms,
            startup_warmup_actual_ms,
            startup_packet_received,
            startup_xrun_accepted: false,
            startup_error_policy: "Windows only: at most one prearm capture Xrun reported before the first actual input callback may be the undefined first-GetBuffer discontinuity flag; all other startup faults and every armed fault fail",
            windows: (0..count)
                .map(|index| {
                    Window {
                        start_ms: index as u64 * options.window_ms,
                        end_ms: ((index as u64 + 1) * options.window_ms).min(options.duration_ms),
                        ..Window::default()
                    }
                })
                .collect(),
            total: Window::default(),
            complete: false,
            positive_signal_observed: false,
            scenario: None,
        };
        let consume = |packet: Packet,
                       report: &mut Report,
                       raw: &mut Option<BufWriter<std::fs::File>>|
         -> Result<(), String> {
            let data = &packet.values[..packet.used];
            report.total.add_capture(
                data,
                config.channels as usize,
                packet.first_channel,
                config.sample_rate,
            );
            report.samples += data.len() as u64;
            if let Some(window) =
                report.windows.get_mut((packet.elapsed_ms / options.window_ms) as usize)
            {
                window.add_capture(
                    data,
                    config.channels as usize,
                    packet.first_channel,
                    config.sample_rate,
                );
            }
            if let Some(raw) = raw {
                if (report.raw_samples + data.len() as u64) * 4 > MAX_RAW_BYTES {
                    return Err("Raw capture reached 128 MiB ceiling".into());
                }
                for sample in data {
                    raw.write_all(&sample.to_le_bytes()).map_err(|e| e.to_string())?;
                }
                report.raw_samples += data.len() as u64;
            }
            Ok(())
        };
        let cancel_scenario = Arc::new(AtomicBool::new(false));
        let (scenario_tx, scenario_rx) = mpsc::sync_channel(1);
        let scenario_expected = options.helper.is_some();
        if capture_ready && let (Some(helper), Some(input)) = (options.helper, options.input) {
            let cancel = cancel_scenario.clone();
            std::thread::spawn(move || {
                let result = scenario::run(helper, input, start, cancel);
                let _ = scenario_tx.try_send(result);
            }); // Detached: completion is observed only through the bounded channel below.
        }
        while Instant::now() < deadline {
            if scenario_expected && let Ok(result) = scenario_rx.try_recv() {
                report.scenario = Some(result);
                break;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            match rx.recv_timeout(remaining.min(Duration::from_millis(100))) {
                Ok(packet) => consume(packet, &mut report, &mut raw)?,
                Err(mpsc::RecvTimeoutError::Timeout) => {},
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        cancel_scenario.store(true, Ordering::Release);
        if capture_ready && scenario_expected && report.scenario.is_none() {
            // A wedged native child/control thread must not wedge probe completion.
            // Failure to return bounded cleanup evidence stays a failed report.
            report.scenario = scenario_rx.recv_timeout(Duration::from_secs(5)).ok();
        }
        drop(stream); // Also destroys CPAL's private macOS aggregate/tap.
        #[cfg(target_os = "windows")]
        drop(keepalive);
        for packet in rx.try_iter() {
            consume(packet, &mut report, &mut raw)?;
        }
        if let Some(raw) = raw.as_mut() {
            raw.flush().map_err(|e| e.to_string())?;
        }
        report.actual_duration_ms = start.elapsed().as_millis() as u64;
        report.dropped_packets = dropped_packets.load(Ordering::Relaxed);
        report.dropped_samples = dropped_samples.load(Ordering::Relaxed);
        (report.startup_errors, report.stream_error_records) =
            error_rx.try_iter().take(16).partition(|error| error.elapsed_ms.is_none());
        report.startup_xrun_accepted = cfg!(target_os = "windows") &&
            startup_packet_received &&
            accepts_first_packet_xrun(&report.startup_errors);
        report.stream_errors = report
            .stream_error_records
            .iter()
            .map(|error| format!("{} ({}): {}", error.source, error.kind, error.message))
            .collect();
        if !report.startup_xrun_accepted {
            report.stream_errors.extend(report.startup_errors.iter().map(|error| {
                format!("Startup {} ({}): {}", error.source, error.kind, error.message)
            }));
        }
        if !capture_ready {
            report.stream_errors.push("Native capture received no packet during the bounded Windows warmup; helper was not started".into());
        }
        for window in &mut report.windows {
            window.finish();
        }
        report.total.end_ms = report.actual_duration_ms;
        report.total.finish();
        report.positive_signal_observed = report.total.has_signal;
        report.complete = report.dropped_packets == 0 &&
            report.stream_errors.is_empty() &&
            report.total.invalid_samples == 0 &&
            report.total.observed;
        if scenario_expected && report.scenario.is_none() {
            report.complete = false;
            report
                .stream_errors
                .push("Scenario controller did not return evidence".into());
        }
        if let Some(scenario) = report.scenario.as_mut() {
            scenario.evaluate_capture(&report.windows);
            report.complete &= scenario.control_passed && scenario.capture_passed;
        }
        if let Some(writer) = report_file.as_mut() {
            serde_json::to_writer_pretty(&mut *writer, &report).map_err(|e| e.to_string())?;
            writer.flush().map_err(|e| e.to_string())?;
        }
        emit(&report)?;
        if !report.complete {
            return Err("Capture incomplete; inspect output report".into());
        }
        Ok(())
    }
}

fn main() {
    let result = Options::parse(std::env::args().skip(1)).and_then(|options| {
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        { native::run(options) }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        { let _ = options; Err("Use an explicit PipeWire/PulseAudio monitor on Linux; this probe never opens a default input device".into()) }
    });
    if let Err(error) = result {
        let _ = emit(&serde_json::json!({"kind":"error", "error":error}));
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_xrun_policy_cannot_exempt_fixture_or_other_stream_faults() {
        let first = StreamErrorRecord {
            source: "capture",
            kind: "Xrun".into(),
            message: "fixture".into(),
            elapsed_ms: None,
            setup_elapsed_ms: 33,
            before_first_packet: true,
        };
        assert!(accepts_first_packet_xrun(std::slice::from_ref(&first)));
        assert!(!accepts_first_packet_xrun(&[]));
        assert!(!accepts_first_packet_xrun(&[first.clone(), first.clone()]));
        for disallowed in [
            StreamErrorRecord { elapsed_ms: Some(0), ..first.clone() },
            StreamErrorRecord { before_first_packet: false, ..first.clone() },
            StreamErrorRecord { source: "keepalive_output", ..first.clone() },
            StreamErrorRecord { kind: "DeviceNotAvailable".into(), ..first },
        ] {
            assert!(!accepts_first_packet_xrun(&[disallowed]));
        }
    }

    #[test]
    fn absent_callbacks_are_unobserved_not_silence() {
        let mut window = Window::default();
        window.finish();
        assert!(!window.observed);
        assert_eq!(window.rms, None);
        assert!(!window.has_signal);
    }

    #[test]
    fn measured_silence_signal_and_invalid_are_distinct() {
        let mut silence = Window::default();
        silence.add(&[0.0; 100]);
        silence.finish();
        assert!(silence.observed);
        assert_eq!(silence.rms, Some(0.0));
        assert!(!silence.has_signal);
        let mut signal = Window::default();
        signal.add(&[-0.5, 0.5, f32::NAN]);
        signal.finish();
        assert_eq!(signal.invalid_samples, 1);
        assert_eq!(signal.rms, Some(0.5));
        assert!(signal.has_signal);
    }

    #[test]
    fn spectral_evidence_distinguishes_seek_fixture_tones() {
        for (frequency, expected_index) in [(440.0, 0), (880.0, 1)] {
            let data: Vec<_> = (0..4800)
                .flat_map(|frame| {
                    let sample = (std::f64::consts::TAU * frequency * f64::from(frame) / 48000.0)
                        .sin() as f32 *
                        0.25;
                    [sample, sample]
                })
                .collect();
            let mut window = Window::default();
            window.add_capture(&data, 2, 0, 48000);
            window.finish();
            let measured = [
                window.tone_440_fraction.unwrap(),
                window.tone_880_fraction.unwrap(),
            ];
            assert!(measured[expected_index] > 0.99);
            assert!(measured[1 - expected_index] < 0.01);
        }
    }

    #[test]
    fn duration_and_window_budgets_cannot_be_disabled() {
        for args in [
            vec!["--duration-ms", "0"],
            vec!["--duration-ms", "120001"],
            vec!["--window-ms", "0"],
            vec!["--duration-ms", "nan"],
        ] {
            assert!(Options::parse(args.into_iter().map(String::from)).is_err());
        }
        assert!(
            Options::parse(
                ["--duration-ms", "5000", "--raw", "tone.f32le"]
                    .into_iter()
                    .map(String::from)
            )
            .is_ok()
        );
    }
}
