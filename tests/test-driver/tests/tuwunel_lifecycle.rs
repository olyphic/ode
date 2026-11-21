//! Native Docker lifecycle checks. No real accounts, external servers or user profiles.
#![cfg(any(target_os = "linux", target_os = "macos"))]
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use ode_test_driver::process::{self, Limits};

struct ContainerCleanup(String);
impl Drop for ContainerCleanup {
    fn drop(&mut self) {
        let _ = process::run(Command::new("docker").args(["rm", "--force", &self.0]), &Limits {
            cleanup: true,
            timeout: Duration::from_secs(15),
            ..Default::default()
        });
    }
}

fn require_removed(artifacts: &Path, marker: &Path) -> Result<()> {
    let name = fs::read_to_string(artifacts.join("container-name.txt"))?.trim().to_owned();
    ensure!(
        name.starts_with("ode-tuwunel-") &&
            name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'),
        "Invalid owned container name"
    );
    let _cleanup = ContainerCleanup(name.clone());
    let capture = process::run(
        Command::new("docker").args([
            "container",
            "ls",
            "--all",
            "--filter",
            &format!("name=^/{name}$"),
            "--format",
            "{{.Names}}",
        ]),
        &Limits {
            cleanup: true,
            timeout: Duration::from_secs(15),
            ..Default::default()
        },
    )?;
    ensure!(
        capture.successful() && capture.output().trim_ascii().is_empty(),
        "Driver left its Docker container behind"
    );
    let marker: serde_json::Value = serde_json::from_slice(&fs::read(marker)?)?;
    let profile = PathBuf::from(marker["profile"].as_str().context("No private profile marker")?);
    ensure!(
        profile.is_absolute() &&
            profile
                .parent()
                .and_then(Path::file_name)
                .is_some_and(|name| name.to_string_lossy().starts_with("ode-tuwunel-")),
        "Invalid owned profile path"
    );
    ensure!(
        !profile.exists() && !profile.parent().unwrap().exists(),
        "Driver left its temporary profiles/configuration behind"
    );
    Ok(())
}

fn run_custom(interrupt: bool) -> Result<()> {
    let temporary = tempfile::tempdir()?;
    let artifacts = temporary.path().join("artifacts");
    let marker = temporary.path().join("private-probe-marker.json");
    let mut command = Command::new(env!("CARGO_BIN_EXE_ode-test-driver"));
    command
        .args(["tuwunel", "--artifacts"])
        .arg(&artifacts)
        .arg("--")
        .arg(env!("CARGO_BIN_EXE_ode-tuwunel-probe"))
        .arg(if interrupt { "hold" } else { "failure" })
        .arg(&marker);
    let limits = Limits {
        timeout: Duration::from_secs(120),
        interrupt_grace: Duration::from_secs(20),
        capture_stderr: true,
        ..Default::default()
    };
    let observer = interrupt.then(|| {
        let marker = marker.clone();
        let cancel = limits.cancel.clone();
        std::thread::spawn(move || {
            let until = Instant::now() + Duration::from_secs(100);
            while Instant::now() < until && !marker.is_file() {
                std::thread::sleep(Duration::from_millis(20));
            }
            if marker.is_file() {
                cancel.store(true, Ordering::Relaxed);
                true
            } else {
                false
            }
        })
    });
    let capture = process::run(&mut command, &limits)?;
    if let Some(observer) = observer {
        ensure!(
            observer.join().unwrap_or(false),
            "Custom fixture never reached interruptable state"
        );
    }
    ensure!(!capture.successful(), "Nonzero/interrupted custom command reported success");
    require_removed(&artifacts, &marker)?;
    ensure!(
        !artifacts.join("tests.json").exists() && !artifacts.join("test-list.txt").exists(),
        "Custom command claimed SDK-test execution"
    );
    let result: serde_json::Value =
        serde_json::from_slice(&fs::read(artifacts.join("custom-result.json"))?)?;
    if interrupt {
        ensure!(result["stop"] == "interrupted", "Driver did not observe its real interrupt");
    } else {
        ensure!(
            result["exit_code"] == 23 && result["stop"].is_null(),
            "Custom nonzero exit was lost"
        );
    }
    let log = fs::read_to_string(artifacts.join("tests.log"))?;
    ensure!(
        log.contains("synthetic custom probe stdout") && log.contains("[REDACTED]"),
        "Sanitized custom output was not saved"
    );
    for secret in [
        "synthetic-tuwunel-probe-access-token",
        "synthetic-tuwunel-probe-json-token",
        "disposable-local-test-password-never-a-real-account",
    ] {
        ensure!(!log.contains(secret), "Fixture diagnostics leaked a synthetic secret");
    }
    ensure!(
        !regex::Regex::new("[a-f0-9]{48}")?.is_match(&log),
        "Fixture diagnostics leaked registration token"
    );
    ensure!(artifacts.join("server.log").is_file(), "Server stderr diagnostics were not archived");
    Ok(())
}

#[test]
#[ignore = "requires Docker; pinned disposable localhost Tuwunel, no real accounts"]
fn custom_nonzero_command_is_redacted_and_removes_its_owned_container_and_profiles() -> Result<()> {
    run_custom(false)
}

#[test]
#[ignore = "requires Docker; actual driver SIGINT with bounded owned-container teardown"]
fn custom_interruption_still_runs_docker_cleanup_and_removes_profiles() -> Result<()> {
    run_custom(true)
}
