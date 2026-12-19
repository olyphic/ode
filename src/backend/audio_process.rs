//! Killable native audio ownership. No SDK, account keys or renderer lives in a child.
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, watch};

use super::audio::{
    self,
    AudioAttachment,
    AudioControl,
    AudioFile,
    AudioUpdate,
    PlaybackState,
    Target,
    Validator,
};
use super::publish::Publisher;

const STARTUP: Duration = Duration::from_secs(10);
const RETIRE: Duration = Duration::from_secs(2);
const MAX_FRAME: u64 = 16 * 1024;
static CHILDREN: AtomicUsize = AtomicUsize::new(0);
static DEVICE: OnceLock<Arc<Semaphore>> = OnceLock::new();

pub(crate) fn device_busy() -> bool {
    CHILDREN.load(Ordering::Acquire) != 0
}

/// Native video and child audio share this exact admission primitive. A silent
/// poster has no permit; an audible viewer releases only after native close.
pub(crate) struct VideoDevicePermit {
    _permit: OwnedSemaphorePermit,
    _owner: DeviceOwner,
}

pub(crate) fn claim_video_device() -> Result<VideoDevicePermit, String> {
    let permit = DEVICE
        .get_or_init(|| Arc::new(Semaphore::new(1)))
        .clone()
        .try_acquire_owned()
        .map_err(|_| "Another player is still stopping. Try again.".to_owned())?;
    Ok(VideoDevicePermit { _permit: permit, _owner: DeviceOwner::new() })
}

struct DeviceOwner;
impl DeviceOwner {
    fn new() -> Self {
        CHILDREN.fetch_add(1, Ordering::AcqRel);
        Self
    }
}
impl Drop for DeviceOwner {
    fn drop(&mut self) {
        CHILDREN.fetch_sub(1, Ordering::AcqRel);
    }
}

fn helper_command(executable: &Path, file: &AudioFile, generation: u64) -> Command {
    let mut command = Command::new(executable);
    command
        .arg("--input")
        .arg(file.path())
        .arg("--lease")
        .arg(file.lease_path())
        .arg("--generation")
        .arg(generation.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .env_clear();
    // Only native audio-session/runtime paths, not the parent's credential/config environment.
    for key in [
        "SystemRoot",
        "WINDIR",
        "HOME",
        "XDG_RUNTIME_DIR",
        "PULSE_SERVER",
        "PIPEWIRE_REMOTE",
        "ALSA_CONFIG_PATH",
        "TMPDIR",
        "TEMP",
        "TMP",
        "LANG",
        "LC_ALL",
    ] {
        if let Some(value) = std::env::var_os(key) &&
            value.len() <= 8192
        {
            command.env(key, value);
        }
    }
    #[cfg(windows)]
    {
        command.creation_flags(0x0800_0000);
    }
    command
}

async fn write(
    stdin: &mut ChildStdin,
    command: Value,
    epoch: &mut watch::Receiver<u64>,
    sequence: u64,
) -> Result<(), String> {
    if sequence != *epoch.borrow() {
        return Err("Audio controls canceled.".into());
    }
    let mut bytes = serde_json::to_vec(&command).expect("fixed audio command");
    bytes.push(b'\n');
    tokio::select! {
        biased;
        _ = epoch.changed() => Err("Audio controls canceled.".into()),
        result = tokio::time::timeout(Duration::from_millis(500), stdin.write_all(&bytes)) => result
            .map_err(|_| "Audio controls stopped responding.".to_owned())?
            .map_err(|_| "Audio helper disconnected.".to_owned()),
    }
}

async fn valid(
    validate: &Validator,
    target: &Target,
    audio: &AudioAttachment,
    epoch: &mut watch::Receiver<u64>,
    sequence: u64,
) -> bool {
    if *epoch.borrow() != sequence {
        return false;
    }
    tokio::select! {
        biased;
        _ = epoch.changed() => false,
        result = tokio::time::timeout(Duration::from_millis(500), validate(target.clone(), audio.clone())) => result.unwrap_or(false),
    }
}

fn milliseconds(value: &Value, key: &str) -> Option<u64> {
    value.get(key)?.as_u64().filter(|value| *value <= audio::MAX_POSITION_MS)
}

fn initial_commands(
    start_position_ms: u64,
    duration_ms: Option<u64>,
    muted: bool,
    play: bool,
) -> Vec<Value> {
    let position = start_position_ms.min(audio::MAX_POSITION_MS);
    let position = if duration_ms.is_some_and(|duration| position >= duration) {
        0
    } else {
        position
    };
    let mut commands = vec![json!({"op":"mute","muted":muted})];
    if position != 0 {
        commands.push(json!({"op":"seek","position_ms":position}));
    }
    if play {
        commands.push(json!({"op":"play"}));
    }
    commands
}

/// Returns false only when an older process may still own the output device.
/// A detached fault reaper retains every file/lease and the global admission permit.
pub(super) async fn play(
    file: Arc<AudioFile>,
    request: audio::Request,
    publisher: Publisher,
    validate: Validator,
    commands: &mut mpsc::Receiver<audio::Command>,
    epoch: &mut watch::Receiver<u64>,
) -> (bool, Option<audio::Command>, Option<String>) {
    let audio::Request { target, audio, sequence, start_position_ms } = request;
    let semaphore = DEVICE.get_or_init(|| Arc::new(Semaphore::new(1))).clone();
    let permit = tokio::select! {
        biased;
        _ = epoch.changed() => return (true, None, None),
        result = tokio::time::timeout(STARTUP, semaphore.acquire_owned()) => match result {
            Ok(Ok(permit)) => permit,
            _ => {
                return (true, None, Some("Previous audio has not stopped. Close Ode before trying again.".into()));
            }
        }
    };
    if sequence != *epoch.borrow() || !valid(&validate, &target, &audio, epoch, sequence).await {
        return (true, None, None);
    }
    let extraction = tokio::select! {
        biased;
        _ = epoch.changed() => return (true, None, None),
        result = audio::preparation_gate().acquire_owned() => match result {
            Ok(permit) => permit,
            Err(_) => return (true, None, Some("Could not prepare the private audio helper.".into())),
        },
    };
    let private = file.clone();
    let work = tokio::task::spawn_blocking(move || {
        let _extraction = extraction;
        private.executable()
    });
    let result = tokio::select! {
        biased;
        _ = epoch.changed() => return (true, None, None),
        result = work => result,
    };
    let executable = match result {
        Ok(Ok(executable)) => executable,
        _ => {
            return (true, None, Some("Could not prepare the private audio helper.".into()));
        },
    };
    if sequence != *epoch.borrow() || !valid(&validate, &target, &audio, epoch, sequence).await {
        return (true, None, None);
    }
    let mut nonce = [0u8; 8];
    if getrandom::fill(&mut nonce).is_err() {
        return (true, None, Some("Could not create an audio session.".into()));
    }
    let generation = u64::from_ne_bytes(nonce);
    let mut child = match helper_command(&executable, &file, generation).spawn() {
        Ok(child) => child,
        Err(_) => {
            return (true, None, Some("Cannot start the audio helper. Check temporary storage or save the attachment.".into()));
        },
    };
    let owner = DeviceOwner::new();
    let mut stdin = child.stdin.take().expect("piped input");
    let stdout = child.stdout.take().expect("piped output");
    let (frames, mut received) = mpsc::channel::<Result<Value, String>>(8);
    let reader = tokio::spawn(async move {
        let mut stdout = BufReader::new(stdout);
        loop {
            let mut line = Vec::with_capacity(256);
            let read = (&mut stdout).take(MAX_FRAME + 1).read_until(b'\n', &mut line).await;
            let event = match read {
                Ok(0) => break,
                Ok(_) if line.len() as u64 <= MAX_FRAME && line.ends_with(b"\n") => {
                    serde_json::from_slice(&line)
                        .map_err(|_| "Invalid audio helper response.".to_owned())
                },
                _ => Err("Invalid or oversized audio helper response.".into()),
            };
            let failed = event.is_err();
            if frames.send(event).await.is_err() || failed {
                break;
            }
        }
    });
    let mut queued = None;
    let mut duration = None;
    let mut position = 0;
    let mut state = PlaybackState::Ready;
    let mut muted = false;
    let mut ready = false;
    let mut desired_play = true;
    let startup = tokio::time::sleep(STARTUP);
    tokio::pin!(startup);
    let mut tick = tokio::time::interval(Duration::from_millis(250));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let outcome: Result<(), String> = async {
        'playback: loop {
            if sequence != *epoch.borrow() { break; }
            tokio::select! {
                biased;
                _ = epoch.changed() => break,
                _ = &mut startup, if !ready => return Err("Audio device startup timed out.".into()),
                _ = tick.tick() => {
                    if !valid(&validate, &target, &audio, epoch, sequence).await { break; }
                    if child.try_wait().map_err(|_| "Could not inspect the audio helper.".to_owned())?.is_some() {
                        return Err("Audio helper disconnected.".into());
                    }
                }
                command = commands.recv() => {
                    let Some(command) = command else { break; };
                    if matches!(command, audio::Command::Request(_)) { queued = Some(command); break; }
                    let Some(control) = audio::command_for_process(command, &target) else { continue; };
                    if matches!(control, AudioControl::Play | AudioControl::Seek { .. }) && !valid(&validate, &target, &audio, epoch, sequence).await { break; }
                    match control {
                        AudioControl::Stop => break,
                        AudioControl::Play => { desired_play = true; if ready { write(&mut stdin, json!({"op":"play"}), epoch, sequence).await?; } },
                        AudioControl::Pause => { desired_play = false; if ready { write(&mut stdin, json!({"op":"pause"}), epoch, sequence).await?; } },
                        AudioControl::Seek { position_ms } => {
                            if position_ms > audio::MAX_POSITION_MS { return Err("Audio seek exceeds the track limit.".into()); }
                            if ready {
                                audio::event(&publisher,&target,&audio,AudioUpdate::State{state:PlaybackState::Seeking,position_ms:position,duration_ms:duration,muted});
                                write(&mut stdin,json!({"op":"seek","position_ms":position_ms}), epoch, sequence).await?;
                            }
                        },
                        AudioControl::Mute { muted: value } => {
                            muted = value;
                            if ready { write(&mut stdin,json!({"op":"mute","muted":muted}), epoch, sequence).await?; }
                            audio::event(&publisher,&target,&audio,AudioUpdate::State{state,position_ms:position,duration_ms:duration,muted});
                        },
                    }
                }
                response = received.recv() => {
                    let value = response.ok_or_else(|| "Audio helper disconnected.".to_owned())??;
                    if value.get("generation").and_then(Value::as_u64) != Some(generation) { return Err("Audio helper session mismatch.".into()); }
                    match value.get("event").and_then(Value::as_str) {
                        Some("ready") if !ready => {
                            if value["sample_rate"] != 48000 || value["channels"] != 2 { return Err("Unsupported audio helper output format.".into()); }
                            duration = milliseconds(&value,"duration_ms");
                            if !valid(&validate,&target,&audio,epoch,sequence).await || sequence != *epoch.borrow() { break; }
                            ready = true;
                            audio::event(&publisher,&target,&audio,AudioUpdate::Ready{duration_ms:duration});
                            for command in initial_commands(start_position_ms,duration,muted,desired_play) {
                                if matches!(command["op"].as_str(),Some("seek"|"play")) && !valid(&validate,&target,&audio,epoch,sequence).await { break 'playback; }
                                write(&mut stdin,command, epoch, sequence).await?;
                            }
                        },
                        Some("progress") if ready => {
                            position = milliseconds(&value,"position_ms").ok_or("Invalid audio position.")?;
                            let consumed = value["consumed_frames"].as_u64().ok_or("Invalid audio counters.")?;
                            let buffered = value["buffered_frames"].as_u64().filter(|n| *n <= 96_000).ok_or("Invalid audio buffer count.")?;
                            let underflows = value["underflows"].as_u64().ok_or("Invalid audio counters.")?;
                            if matches!(state,PlaybackState::Playing|PlaybackState::Buffering) {
                                state = if buffered == 0 { PlaybackState::Buffering } else { PlaybackState::Playing };
                            }
                            audio::event(&publisher,&target,&audio,AudioUpdate::State{state,position_ms:position,duration_ms:duration,muted});
                            audio::event(&publisher,&target,&audio,AudioUpdate::Progress{position_ms:position,consumed_frames:consumed,buffered_frames:buffered,underflows});
                        },
                        Some("state") if ready => {
                            position = milliseconds(&value,"position_ms").ok_or("Invalid audio position.")?;
                            state = match value["state"].as_str() {
                                Some("playing")=>PlaybackState::Playing,Some("paused")=>PlaybackState::Paused,
                                Some("ended")=>{ duration=milliseconds(&value,"duration_ms").or(Some(position)); PlaybackState::Ended },
                                Some("stopped")=>break,
                                _=>return Err("Invalid audio playback state.".into()),
                            };
                            audio::event(&publisher,&target,&audio,AudioUpdate::State{state,position_ms:position,duration_ms:duration,muted});
                        },
                        Some("error") => {
                            let message: String = value["message"].as_str().unwrap_or("unsupported audio or output device")
                                .chars().filter(|c| !c.is_control()).take(256).collect();
                            return Err(format!("Audio playback failed: {message}. Save it or open it externally."));
                        },
                        _ => return Err("Invalid audio helper response.".into()),
                    }
                }
            }
        }
        Ok(())
    }.await;
    let failure = if sequence == *epoch.borrow() {
        outcome.err()
    } else {
        None
    };
    audio::event(&publisher, &target, &audio, AudioUpdate::State {
        state: PlaybackState::Stopping,
        position_ms: position,
        duration_ms: duration,
        muted,
    });
    // Closing stdin independently wakes the helper EOF watchdog even when native
    // decoder/device code is blocked. Do not wait for stdout/UI to drain first.
    drop(stdin);
    reader.abort();
    let _ = reader.await;
    let stopped = retire(&mut child).await;
    if stopped {
        audio::event(&publisher, &target, &audio, AudioUpdate::State {
            state: PlaybackState::Stopped,
            position_ms: position,
            duration_ms: duration,
            muted,
        });
        drop(owner);
        drop(permit);
        drop(executable);
        drop(file);
        (true, queued, failure)
    } else {
        audio::event(
            &publisher,
            &target,
            &audio,
            AudioUpdate::Failed(
                "Audio did not stop. No other playback can start until its process exits.".into(),
            ),
        );
        // Retain every lease and exact creation handle after the bounded fault.
        // The global permit cannot be reused while the old process could sound.
        tokio::spawn(async move {
            let _file = file;
            let _executable = executable;
            let _owner = owner;
            let _permit = permit;
            loop {
                if matches!(child.try_wait(), Ok(Some(_))) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        });
        (
            false,
            None,
            Some("Audio did not stop. No other playback can start until its process exits.".into()),
        )
    }
}

async fn retire(child: &mut Child) -> bool {
    // Most EOF retirement is immediate. If it does not complete, terminate the
    // exact std::process creation handle and poll within the same two seconds.
    let until = tokio::time::Instant::now() + RETIRE;
    let cooperative = tokio::time::Instant::now() + Duration::from_millis(200);
    loop {
        if matches!(child.try_wait(), Ok(Some(_))) {
            return true;
        }
        if tokio::time::Instant::now() >= cooperative {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let _ = child.start_kill();
    loop {
        if matches!(child.try_wait(), Ok(Some(_))) {
            return true;
        }
        if tokio::time::Instant::now() >= until {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_resume_commands_seek_before_play_and_use_authoritative_bounds() {
        assert_eq!(initial_commands(7500, Some(10_000), false, true), vec![
            json!({"op":"mute","muted":false}),
            json!({"op":"seek","position_ms":7500}),
            json!({"op":"play"})
        ]);
        for position in [10_000, 10_001, u64::MAX] {
            assert_eq!(initial_commands(position, Some(10_000), true, true), vec![
                json!({"op":"mute","muted":true}),
                json!({"op":"play"})
            ]);
        }
        assert_eq!(initial_commands(u64::MAX, None, false, false), vec![
            json!({"op":"mute","muted":false}),
            json!({"op":"seek","position_ms":audio::MAX_POSITION_MS})
        ]);
        assert_eq!(initial_commands(0, None, false, true), vec![
            json!({"op":"mute","muted":false}),
            json!({"op":"play"})
        ]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn resume_protocol_is_written_as_seek_then_play_without_opening_an_audio_device() {
        let mut child = Command::new("/bin/cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let (_epoch, mut changed) = watch::channel(7);
        for command in initial_commands(2500, Some(10_000), false, true) {
            write(&mut input, command, &mut changed, 7).await.unwrap();
        }
        drop(input);
        let mut output = String::new();
        child.stdout.take().unwrap().read_to_string(&mut output).await.unwrap();
        assert!(child.wait().await.unwrap().success());
        let frames: Vec<Value> =
            output.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        assert_eq!(frames, initial_commands(2500, Some(10_000), false, true));
        assert_eq!(frames[1]["op"], "seek");
        assert_eq!(frames[2]["op"], "play");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn retirement_kills_and_reaps_the_exact_owned_process_within_deadline() {
        let mut child = Command::new("/bin/sh")
            .args(["-c", "exec sleep 30"])
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let started = tokio::time::Instant::now();
        assert!(retire(&mut child).await);
        assert!(started.elapsed() < RETIRE);
        assert!(child.try_wait().unwrap().is_some());
    }
}
