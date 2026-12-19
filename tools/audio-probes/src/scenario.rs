//! Native-child control checks, intentionally independent of CPAL's sample capture.
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Value, json};

const GENERATION: u64 = 42;
const MAX_EVENT_BYTES: usize = 16 * 1024;
const MAX_EVENTS: usize = 2048;

#[derive(Serialize)]
pub(super) struct Check {
    pub name: &'static str,
    pub passed: bool,
    pub detail: Value,
}

#[derive(Serialize)]
pub(super) struct Phase {
    pub name: &'static str,
    pub start_ms: u64,
    pub end_ms: u64,
    pub expected_signal: bool,
    pub expected_tone_hz: Option<u32>,
    pub tone_energy_fraction: Option<f64>,
    pub observed_samples: u64,
    pub signal_windows: usize,
    pub observed_windows: usize,
    pub rms: Option<f64>,
    pub passed: bool,
}

#[derive(Serialize)]
pub(super) struct Event {
    pub elapsed_ms: u64,
    pub data: Value,
}

#[derive(Default, Serialize)]
pub(super) struct Result {
    pub checks: Vec<Check>,
    pub phases: Vec<Phase>,
    pub events: Vec<Event>,
    pub control_passed: bool,
    pub capture_passed: bool,
    pub failure: Option<String>,
    pub cleanup_errors: Vec<String>,
}

impl Result {
    pub fn check(&mut self, name: &'static str, passed: bool, detail: Value) {
        self.checks.push(Check { name, passed, detail });
    }

    pub fn evaluate_capture(&mut self, windows: &[super::Window]) {
        for phase in &mut self.phases {
            let mut samples = 0;
            let mut squared = 0.0;
            let mut tone_energy = 0.0;
            for window in windows.iter().filter(|window| {
                window.start_ms >= phase.start_ms + 250 &&
                    window.end_ms <= phase.end_ms.saturating_sub(100)
            }) {
                phase.observed_windows += usize::from(window.observed);
                phase.signal_windows += usize::from(window.has_signal);
                samples += window.samples - window.invalid_samples;
                squared += window.sum_squared;
                let fraction = match phase.expected_tone_hz {
                    Some(440) => window.tone_440_fraction,
                    Some(880) => window.tone_880_fraction,
                    _ => None,
                };
                tone_energy += fraction.unwrap_or(0.0) * window.sum_squared;
            }
            phase.observed_samples = samples;
            phase.tone_energy_fraction =
                (squared > 0.0 && phase.expected_tone_hz.is_some()).then(|| tone_energy / squared);
            phase.rms = (samples != 0).then(|| (squared / samples as f64).sqrt());
            // No callbacks cannot count as a sampled silence proof.
            phase.passed = phase.observed_windows >= 2 &&
                phase.rms.is_some_and(|rms| {
                    if phase.expected_signal {
                        rms > super::SIGNAL_THRESHOLD &&
                            phase.tone_energy_fraction.is_some_and(|fraction| fraction >= 0.60)
                    } else {
                        rms <= super::SIGNAL_THRESHOLD
                    }
                });
        }
        self.capture_passed =
            !self.phases.is_empty() && self.phases.iter().all(|phase| phase.passed);
    }
}

struct Helper {
    child: Child,
    input: Option<ChildStdin>,
    events: Receiver<Value>,
    cleanup_faults: SyncSender<String>,
}

impl Helper {
    fn start(
        executable: &Path,
        input: &Path,
        cleanup_faults: SyncSender<String>,
    ) -> std::result::Result<Self, String> {
        if !executable.is_absolute() || !input.is_absolute() {
            return Err("Helper and input paths must be absolute".into());
        }
        let mut command = Command::new(executable);
        command
            .arg("--input")
            .arg(input)
            .arg("--generation")
            .arg(GENERATION.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW, pipes remain attached.
        }
        let mut child = command.spawn().map_err(|e| format!("Cannot start helper: {e}"))?;
        let input = child.stdin.take();
        let output = child.stdout.take().ok_or("Helper stdout unavailable")?;
        let (tx, events) = mpsc::sync_channel(128);
        std::thread::spawn(move || {
            let mut reader = BufReader::new(output);
            loop {
                let mut line = Vec::with_capacity(256);
                match reader
                    .by_ref()
                    .take((MAX_EVENT_BYTES + 1) as u64)
                    .read_until(b'\n', &mut line)
                {
                    Ok(0) | Err(_) => break,
                    Ok(_) if line.len() > MAX_EVENT_BYTES || !line.ends_with(b"\n") => {
                        let _ = tx.try_send(json!({"event":"reader_error", "message":"Oversize or unterminated helper event"}));
                        break;
                    },
                    _ => {},
                }
                match serde_json::from_slice::<Value>(&line) {
                    Ok(event) => {
                        if tx.try_send(event).is_err() {
                            break;
                        }
                    },
                    Err(_) => {
                        let _ = tx.try_send(
                            json!({"event":"reader_error", "message":"Invalid helper JSON"}),
                        );
                        break;
                    },
                }
            }
        });
        Ok(Self { child, input, events, cleanup_faults })
    }

    fn send(&mut self, command: Value) -> std::result::Result<(), String> {
        let input = self.input.as_mut().ok_or("Helper stdin closed")?;
        serde_json::to_writer(&mut *input, &command).map_err(|e| e.to_string())?;
        writeln!(input).and_then(|_| input.flush()).map_err(|e| e.to_string())
    }

    fn next(
        &self,
        start: Instant,
        report: &mut Result,
        timeout: Duration,
    ) -> std::result::Result<Option<Value>, String> {
        match self.events.recv_timeout(timeout) {
            Ok(event) => {
                if report.events.len() >= MAX_EVENTS {
                    return Err("Helper event budget exhausted".into());
                }
                report.events.push(Event {
                    elapsed_ms: start.elapsed().as_millis() as u64,
                    data: event.clone(),
                });
                if event["event"] == "error" || event["event"] == "reader_error" {
                    return Err(format!("Helper failed: {event}"));
                }
                if event["generation"].as_u64() != Some(GENERATION) {
                    return Err("Wrong helper generation".into());
                }
                Ok(Some(event))
            },
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(None),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                Err("Helper output ended unexpectedly".into())
            },
        }
    }

    fn wait(
        &self,
        start: Instant,
        report: &mut Result,
        cancel: &AtomicBool,
        predicate: impl Fn(&Value) -> bool,
        timeout: Duration,
    ) -> std::result::Result<Value, String> {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if cancel.load(Ordering::Acquire) {
                return Err("Capture cancelled".into());
            }
            if let Some(event) = self.next(start, report, Duration::from_millis(50))? &&
                predicate(&event)
            {
                return Ok(event);
            }
        }
        Err("Helper event timed out".into())
    }

    fn phase(
        &self,
        start: Instant,
        report: &mut Result,
        cancel: &AtomicBool,
        name: &'static str,
        signal: bool,
        milliseconds: u64,
    ) -> std::result::Result<(), String> {
        let began = start.elapsed().as_millis() as u64;
        let deadline = Instant::now() + Duration::from_millis(milliseconds);
        while Instant::now() < deadline {
            if cancel.load(Ordering::Acquire) {
                return Err("Capture cancelled".into());
            }
            self.next(start, report, Duration::from_millis(50))?;
        }
        report.phases.push(Phase {
            name,
            start_ms: began,
            end_ms: start.elapsed().as_millis() as u64,
            expected_signal: signal,
            expected_tone_hz: if !signal {
                None
            } else if name == "play" || name == "restart" {
                Some(440)
            } else {
                Some(880)
            },
            tone_energy_fraction: None,
            observed_samples: 0,
            signal_windows: 0,
            observed_windows: 0,
            rms: None,
            passed: false,
        });
        Ok(())
    }

    fn exit_within(&mut self, milliseconds: u64) -> std::result::Result<bool, String> {
        let deadline = Instant::now() + Duration::from_millis(milliseconds);
        while Instant::now() < deadline {
            if let Some(status) = self.child.try_wait().map_err(|e| e.to_string())? {
                return Ok(status.success());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(false)
    }
}

trait OwnedProcess {
    fn reaped(&mut self) -> std::io::Result<bool>;
    fn terminate(&mut self) -> std::io::Result<()>;
}

impl OwnedProcess for Child {
    fn reaped(&mut self) -> std::io::Result<bool> {
        self.try_wait().map(|status| status.is_some())
    }
    fn terminate(&mut self) -> std::io::Result<()> {
        self.kill()
    }
}

/// Poll only the exact owned child. Neither kill failure nor an unreapable child
/// may turn cleanup into an unbounded wait or a successful evidence record.
fn retire(process: &mut impl OwnedProcess, budget: Duration) -> std::result::Result<(), String> {
    let deadline = Instant::now() + budget;
    let mut faults = Vec::new();
    match process.reaped() {
        Ok(true) => return Ok(()),
        Ok(false) => {},
        Err(error) => faults.push(format!("initial child status failed: {error}")),
    }
    if let Err(error) = process.terminate() {
        faults.push(format!("owned child kill failed: {error}"));
    }
    loop {
        match process.reaped() {
            Ok(true) => {
                return if faults.is_empty() {
                    Ok(())
                } else {
                    Err(faults.join("; "))
                };
            },
            Ok(false) => {},
            Err(error) => {
                faults.push(format!("owned child reap failed: {error}"));
                return Err(faults.join("; "));
            },
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            faults.push("owned child not reaped within cleanup deadline".into());
            return Err(faults.join("; "));
        }
        std::thread::sleep(remaining.min(Duration::from_millis(10)));
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        self.input.take();
        if let Err(error) = retire(&mut self.child, Duration::from_secs(2)) {
            let _ = self.cleanup_faults.try_send(format!("child {}: {error}", self.child.id()));
        }
    }
}

fn last_position(report: &Result) -> Option<u64> {
    report
        .events
        .iter()
        .rev()
        .find_map(|event| event.data["position_ms"].as_u64())
}

pub(super) fn run(
    executable: PathBuf,
    input: PathBuf,
    start: Instant,
    cancel: Arc<AtomicBool>,
) -> Result {
    let mut report = Result::default();
    let (cleanup_tx, cleanup_rx) = mpsc::sync_channel(4);
    let outcome = (|| -> std::result::Result<(), String> {
        let mut helper = Helper::start(&executable, &input, cleanup_tx.clone())?;
        let ready = helper.wait(
            start,
            &mut report,
            &cancel,
            |e| e["event"] == "ready",
            Duration::from_secs(10),
        )?;
        let duration = ready["duration_ms"].as_u64();
        if duration.is_some_and(|duration| !(19_500..=21_000).contains(&duration)) {
            return Err(
                "Integrated scenario requires the 20-second generated two-tone fixture".into()
            );
        }
        report.check("ready", ready["sample_rate"] == 48_000 && ready["channels"] == 2, ready);
        helper.phase(start, &mut report, &cancel, "initial_paused", false, 900)?;
        report.check(
            "initial_position_zero",
            last_position(&report) == Some(0),
            json!({"position_ms":last_position(&report)}),
        );
        helper.send(json!({"op":"play"}))?;
        helper.wait(
            start,
            &mut report,
            &cancel,
            |e| e["event"] == "state" && e["state"] == "playing",
            Duration::from_secs(2),
        )?;
        helper.phase(start, &mut report, &cancel, "play", true, 1300)?;
        report.check(
            "play_advances",
            last_position(&report).is_some_and(|p| p >= 500),
            json!({"position_ms":last_position(&report)}),
        );
        helper.send(json!({"op":"pause"}))?;
        let paused = helper.wait(
            start,
            &mut report,
            &cancel,
            |e| e["event"] == "state" && e["state"] == "paused",
            Duration::from_secs(2),
        )?;
        let position = paused["position_ms"].as_u64();
        helper.phase(start, &mut report, &cancel, "pause", false, 1300)?;
        report.check(
            "pause_holds_position",
            position
                .zip(last_position(&report))
                .is_some_and(|(a, b)| b.abs_diff(a) <= 25),
            json!({"paused_ms":position,"later_ms":last_position(&report)}),
        );
        helper.send(json!({"op":"seek", "position_ms":8000}))?;
        let sought = helper.wait(
            start,
            &mut report,
            &cancel,
            |e| e["event"] == "state" && e["state"] == "paused",
            Duration::from_secs(2),
        )?;
        report.check(
            "seek_position",
            sought["position_ms"].as_u64().is_some_and(|p| (8000..=8025).contains(&p)),
            sought,
        );
        helper.send(json!({"op":"play"}))?;
        helper.wait(
            start,
            &mut report,
            &cancel,
            |e| e["event"] == "state" && e["state"] == "playing",
            Duration::from_secs(2),
        )?;
        helper.phase(start, &mut report, &cancel, "play_after_seek", true, 1300)?;
        helper.send(json!({"op":"mute", "muted":true}))?;
        let position = last_position(&report);
        helper.phase(start, &mut report, &cancel, "mute", false, 1300)?;
        report.check(
            "mute_keeps_position_advancing",
            position.zip(last_position(&report)).is_some_and(|(a, b)| b >= a + 500),
            json!({"before_ms":position,"after_ms":last_position(&report)}),
        );
        helper.send(json!({"op":"mute", "muted":false}))?;
        helper.phase(start, &mut report, &cancel, "unmute", true, 1300)?;
        helper.send(json!({"op":"seek", "position_ms":19000}))?;
        helper.wait(
            start,
            &mut report,
            &cancel,
            |e| e["event"] == "state" && e["state"] == "playing",
            Duration::from_secs(2),
        )?;
        let ended = helper.wait(
            start,
            &mut report,
            &cancel,
            |e| e["event"] == "state" && e["state"] == "ended",
            Duration::from_secs(4),
        )?;
        report.check(
            "ended_at_track_end",
            ended["position_ms"]
                .as_u64()
                .is_some_and(|p| (19_500..=21_000).contains(&p)),
            ended,
        );
        helper.phase(start, &mut report, &cancel, "ended", false, 900)?;
        helper.send(json!({"op":"play"}))?;
        let restarted = helper.wait(
            start,
            &mut report,
            &cancel,
            |e| e["event"] == "state" && e["state"] == "playing",
            Duration::from_secs(2),
        )?;
        report.check(
            "restart_position_reset",
            restarted["position_ms"].as_u64().is_some_and(|p| p <= 25),
            restarted,
        );
        helper.phase(start, &mut report, &cancel, "restart", true, 1300)?;
        report.check(
            "restart_advances_from_zero",
            last_position(&report).is_some_and(|p| (500..=2500).contains(&p)),
            json!({"position_ms":last_position(&report)}),
        );
        let stopped_at = Instant::now();
        helper.send(json!({"op":"stop"}))?;
        helper.wait(
            start,
            &mut report,
            &cancel,
            |e| e["event"] == "state" && e["state"] == "stopped",
            Duration::from_secs(2),
        )?;
        let remaining = 2000_u64.saturating_sub(stopped_at.elapsed().as_millis() as u64);
        let stopped = helper.exit_within(remaining)?;
        report.check(
            "stop_exit_within_2s",
            stopped,
            json!({"elapsed_ms":stopped_at.elapsed().as_millis()}),
        );
        let began = start.elapsed().as_millis() as u64;
        std::thread::sleep(Duration::from_millis(1000));
        report.phases.push(Phase {
            name: "after_stop",
            start_ms: began,
            end_ms: start.elapsed().as_millis() as u64,
            expected_signal: false,
            expected_tone_hz: None,
            tone_energy_fraction: None,
            observed_samples: 0,
            signal_windows: 0,
            observed_windows: 0,
            rms: None,
            passed: false,
        });
        drop(helper);
        let mut eof_helper = Helper::start(&executable, &input, cleanup_tx.clone())?;
        eof_helper.wait(
            start,
            &mut report,
            &cancel,
            |e| e["event"] == "ready",
            Duration::from_secs(10),
        )?;
        let closed_at = Instant::now();
        eof_helper.input.take();
        let closed = eof_helper.exit_within(2000)?;
        report.check(
            "stdin_eof_exit_within_2s",
            closed,
            json!({"elapsed_ms":closed_at.elapsed().as_millis()}),
        );
        Ok(())
    })();
    if let Err(error) = outcome {
        report.failure = Some(error);
    }
    report.cleanup_errors = cleanup_rx.try_iter().collect();
    report.control_passed = report.failure.is_none() &&
        report.cleanup_errors.is_empty() &&
        report.checks.iter().all(|check| check.passed);
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    fn phase() -> Phase {
        Phase {
            name: "fixture",
            start_ms: 0,
            end_ms: 1000,
            expected_signal: true,
            expected_tone_hz: Some(880),
            tone_energy_fraction: None,
            observed_samples: 0,
            signal_windows: 0,
            observed_windows: 0,
            rms: None,
            passed: false,
        }
    }

    struct Unkillable;
    impl OwnedProcess for Unkillable {
        fn reaped(&mut self) -> std::io::Result<bool> {
            Ok(false)
        }
        fn terminate(&mut self) -> std::io::Result<()> {
            Err(std::io::Error::other("injected kill failure"))
        }
    }

    #[test]
    fn failed_kill_and_unreaped_child_have_bounded_fault_result() {
        let start = Instant::now();
        let error = retire(&mut Unkillable, Duration::from_millis(20)).unwrap_err();
        assert!(start.elapsed() < Duration::from_millis(500));
        assert!(error.contains("kill failed"));
        assert!(error.contains("not reaped"));
    }

    #[cfg(unix)]
    #[test]
    fn cleanup_reaps_the_exact_owned_sleeping_child() {
        let mut child = Command::new("/bin/sh")
            .args(["-c", "exec sleep 30"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        retire(&mut child, Duration::from_secs(2)).unwrap();
        assert!(child.try_wait().unwrap().is_some());
    }

    #[cfg(windows)]
    #[test]
    fn cleanup_reaps_the_exact_owned_windows_sleeping_child() {
        use std::os::windows::process::CommandExt;
        let mut child = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Start-Sleep -Seconds 60",
            ])
            .creation_flags(0x0800_0000)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert!(
            child.try_wait().unwrap().is_none(),
            "Fixture must still be running before cancellation"
        );
        let start = Instant::now();
        retire(&mut child, Duration::from_secs(2)).unwrap();
        assert!(start.elapsed() < Duration::from_secs(2));
        assert!(child.try_wait().unwrap().is_some());
    }

    #[test]
    fn wrong_content_and_missing_silence_cannot_pass_by_position_claim() {
        let mut windows: Vec<_> = (0..10)
            .map(|index| {
                super::super::Window {
                    start_ms: index * 100,
                    end_ms: (index + 1) * 100,
                    ..Default::default()
                }
            })
            .collect();
        for window in &mut windows {
            let data: Vec<_> = (0..4800)
                .map(|frame| {
                    (std::f64::consts::TAU * 440.0 * f64::from(frame) / 48000.0).sin() as f32 * 0.25
                })
                .collect();
            window.add_capture(&data, 1, 0, 48000);
            window.finish();
        }
        let mut report = Result { phases: vec![phase()], ..Default::default() };
        report.evaluate_capture(&windows);
        assert!(!report.capture_passed, "440 Hz must not prove post-seek 880 Hz");
        let mut missing = Result {
            phases: vec![Phase {
                expected_signal: false,
                expected_tone_hz: None,
                ..phase()
            }],
            ..Default::default()
        };
        missing.evaluate_capture(&[]);
        assert!(!missing.capture_passed, "no callbacks must not prove silence");
    }
}
