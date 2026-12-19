//! Native process proofs independent of an available output device. A real FIFO
//! blocks inside the decoder's fopen, rather than using a fake decoder thread.
#![cfg(unix)]

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn directory() -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "ode-audio-process-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&path).unwrap();
    path
}

fn wait(child: &mut std::process::Child, deadline: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < deadline {
        if child.try_wait().unwrap().is_some() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

#[test]
fn ipc_eof_terminates_process_blocked_in_native_input_open() {
    let directory = directory();
    let fifo = directory.join("blocked.wav");
    assert!(Command::new("mkfifo").arg(&fifo).status().unwrap().success());
    let mut child = Command::new(env!("CARGO_BIN_EXE_ode-audio"))
        .args(["--input", fifo.to_str().unwrap(), "--generation", "41"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert!(child.try_wait().unwrap().is_none());
    drop(child.stdin.take());
    let exited = wait(&mut child, Duration::from_secs(2));
    if !exited {
        child.kill().unwrap();
    }
    let _ = child.wait();
    fs::remove_dir_all(directory).unwrap();
    assert!(exited, "native-blocked helper did not terminate on IPC EOF");
}

#[test]
fn invalid_or_overloaded_control_terminates_native_blocked_process() {
    for payload in [
        b"{invalid}\n".to_vec(),
        b"{\"op\":\"play\"}\n".repeat(20),
        vec![b'x'; 16385],
    ] {
        let directory = directory();
        let fifo = directory.join("blocked.wav");
        assert!(Command::new("mkfifo").arg(&fifo).status().unwrap().success());
        let mut child = Command::new(env!("CARGO_BIN_EXE_ode-audio"))
            .args(["--input", fifo.to_str().unwrap(), "--generation", "45"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert!(child.try_wait().unwrap().is_none());
        child.stdin.as_mut().unwrap().write_all(&payload).unwrap();
        // Keep stdin open: failure itself must terminate, even if native open
        // is blocked and the supervisor has not yet observed process failure.
        let exited = wait(&mut child, Duration::from_secs(2));
        if !exited {
            child.kill().unwrap();
        }
        let status = child.wait().unwrap();
        fs::remove_dir_all(directory).unwrap();
        assert!(exited, "malformed/full control disabled blocked-process retirement");
        assert!(!status.success());
    }
}

#[test]
fn exact_child_kill_reaps_blocked_native_input_without_eof() {
    let directory = directory();
    let fifo = directory.join("blocked.wav");
    assert!(Command::new("mkfifo").arg(&fifo).status().unwrap().success());
    let mut child = Command::new(env!("CARGO_BIN_EXE_ode-audio"))
        .args(["--input", fifo.to_str().unwrap(), "--generation", "42"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert!(child.try_wait().unwrap().is_none());
    let start = Instant::now();
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(start.elapsed() < Duration::from_secs(2));
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn independent_child_lease_protects_workspace_after_parent_lease_is_released() {
    let directory = directory();
    let fifo = directory.join("blocked.wav");
    assert!(Command::new("mkfifo").arg(&fifo).status().unwrap().success());
    let lease_path = directory.join(".lease");
    let parent_lease = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&lease_path)
        .unwrap();
    parent_lease.try_lock_shared().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_ode-audio"))
        .args([
            "--input",
            fifo.to_str().unwrap(),
            "--lease",
            lease_path.to_str().unwrap(),
            "--generation",
            "44",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // Wait for startup to hold its independently opened lease. The FIFO keeps
    // native initialization blocked after lease admission.
    std::thread::sleep(Duration::from_millis(200));
    assert!(child.try_wait().unwrap().is_none());
    drop(parent_lease);
    let janitor = OpenOptions::new().read(true).write(true).open(&lease_path).unwrap();
    let protected = janitor.try_lock().is_err();
    drop(child.stdin.take());
    let exited = wait(&mut child, Duration::from_secs(2));
    if !exited {
        child.kill().unwrap();
    }
    child.wait().unwrap();
    let reclaimed = janitor.try_lock().is_ok();
    drop(janitor);
    fs::remove_dir_all(directory).unwrap();
    assert!(protected, "janitor acquired a lease still held by the helper");
    assert!(exited, "helper did not terminate on parent IPC closure");
    assert!(reclaimed, "lease stayed locked after child reap");
}

fn wav(samples: usize) -> Vec<u8> {
    let length = samples as u32 * 2;
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + length).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&48000u32.to_le_bytes());
    bytes.extend_from_slice(&96000u32.to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&length.to_le_bytes());
    for n in 0..samples {
        bytes.extend_from_slice(&((n % 500) as i16 * 20).to_le_bytes());
    }
    bytes
}

#[test]
fn utf8_input_decodes_and_hostile_inputs_fail_without_output_device() {
    let directory = directory();
    let valid = directory.join("音声 café.wav");
    fs::write(&valid, wav(4800)).unwrap();
    let probe = Command::new(env!("CARGO_BIN_EXE_ode-audio"))
        .args([
            "--input",
            valid.to_str().unwrap(),
            "--generation",
            "43",
            "--probe",
        ])
        .output()
        .unwrap();
    assert!(probe.status.success(), "{}", String::from_utf8_lossy(&probe.stdout));
    let event: serde_json::Value = serde_json::from_slice(&probe.stdout).unwrap();
    assert_eq!(event["decoded_frames"], 4800);
    assert!(event["nonzero_samples"].as_u64().unwrap() > 0);
    for (name, data) in [
        ("corrupt.wav", b"not audio".to_vec()),
        ("external.m3u", b"#EXTM3U\nhttp://127.0.0.1:9/secret\n".to_vec()),
        ("huge-channels.wav", {
            let mut data = wav(100);
            data[22..24].copy_from_slice(&65535u16.to_le_bytes());
            data
        }),
    ] {
        let path = directory.join(name);
        fs::write(&path, data).unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_ode-audio"))
            .args(["--input", path.to_str().unwrap(), "--probe"])
            .output()
            .unwrap();
        assert!(!result.status.success(), "accepted {name}");
        assert!(String::from_utf8_lossy(&result.stdout).contains("\"event\":\"error\""));
    }
    let large = directory.join("oversize.wav");
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&large)
        .unwrap();
    file.write_all(&wav(100)).unwrap();
    file.set_len(32 * 1024 * 1024 + 1).unwrap();
    drop(file);
    assert!(
        !Command::new(env!("CARGO_BIN_EXE_ode-audio"))
            .args(["--input", large.to_str().unwrap(), "--probe"])
            .output()
            .unwrap()
            .status
            .success()
    );
    fs::remove_dir_all(directory).unwrap();
}
