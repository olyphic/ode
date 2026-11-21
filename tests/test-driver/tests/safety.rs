//! Actual Rust child processes exercise every legacy runner safety contract.
#![cfg(any(target_os = "linux", target_os = "macos"))]
use std::path::Path;
use std::process::Command;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use ode_test_driver::process::{self, Limits, Stop};
use ode_test_driver::terminal::{self, Case, Failure, Platform};

fn limits() -> Limits {
    Limits {
        timeout: Duration::from_secs(2),
        interrupt_grace: Duration::from_millis(150),
        kill_grace: Duration::from_secs(1),
        output_bytes: 64 * 1024,
        ..Default::default()
    }
}
fn case() -> Case {
    Case {
        target: "fixture".into(),
        name: "fixture_case".into(),
        platform: Platform::All,
    }
}
fn capture(mode: &str, marker: Option<&Path>, limits: &Limits) -> process::Capture {
    let mut command = Command::new(env!("CARGO_BIN_EXE_driver-fixture"));
    command.arg(mode);
    if let Some(marker) = marker {
        command.arg(marker);
    }
    process::run(&mut command, limits).expect("bounded synthetic child execution")
}
fn stopped(pid: u32) -> bool {
    let until = Instant::now() + Duration::from_secs(2);
    while Instant::now() < until {
        if !process::process_running(pid) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

#[test]
fn cleanup_ignores_cancellation_but_still_obeys_its_deadline() {
    let mut cleanup = limits();
    cleanup.cancel.store(true, Ordering::Relaxed);
    cleanup.cleanup = true;
    assert!(capture("pass", None, &cleanup).successful());
    cleanup.timeout = Duration::from_millis(150);
    let directory = tempfile::tempdir().unwrap();
    let marker = directory.path().join("cleaned");
    let result = capture("graceful", Some(&marker), &cleanup);
    assert_eq!(result.outcome.stop, Some(Stop::Timeout));
    assert!(marker.is_file());
}

#[test]
fn stderr_capture_is_explicit_bounded_and_can_be_sanitized_before_persistence() {
    let default = capture("secret-failure", None, &limits());
    assert!(!String::from_utf8_lossy(default.output()).contains("private-password"));
    let mut merged = limits();
    merged.capture_stderr = true;
    let output = capture("secret-failure", None, &merged);
    assert!(String::from_utf8_lossy(output.output()).contains("private-password"));
    let safe = ode_test_driver::infra::sanitized_log(output.output(), &[
        "synthetic-access-token-private",
        "Synthetic-local-vault-private-password",
    ])
    .unwrap();
    assert!(!safe.contains("private-password") && !safe.contains("synthetic-access-token-private"));
}
#[test]
fn artifacts_never_contain_raw_output_tokens_or_unknown_failure_text() {
    let record = terminal::classify(&case(), capture("secret-failure", None, &limits()));
    assert!(!record.passed);
    assert_eq!(record.failure, Some(Failure::ProcessFailed));
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("result.json");
    std::fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
    let saved = std::fs::read_to_string(path).unwrap();
    for canary in [
        "synthetic-access-token-private",
        "private-password",
        "fixture failed validation",
    ] {
        assert!(!saved.contains(canary));
    }
}
#[test]
fn empty_and_zero_test_success_are_rejected() {
    for mode in ["empty", "zero"] {
        let record = terminal::classify(&case(), capture(mode, None, &limits()));
        assert_eq!(record.failure, Some(Failure::NoRecognizedPass));
    }
}
#[test]
fn empty_cli_inventory_cannot_report_success_or_trigger_a_build() {
    let directory = tempfile::tempdir().unwrap();
    let inventory = directory.path().join("cases.json");
    std::fs::write(&inventory, "[]").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_ode-test-driver"))
        .args([
            "terminal",
            "--binary",
            env!("CARGO_BIN_EXE_driver-fixture"),
            "--artifacts",
        ])
        .arg(directory.path().join("artifacts"))
        .arg("--cases")
        .arg(inventory)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(!directory.path().join("artifacts").exists());
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        "FAIL: test driver could not complete; child diagnostics are intentionally private\n"
    );
}
#[test]
fn timeout_interrupts_the_child_and_allows_its_cleanup() {
    let directory = tempfile::tempdir().unwrap();
    let marker = directory.path().join("cleaned");
    let mut limits = limits();
    limits.timeout = Duration::from_millis(450);
    let result = capture("graceful", Some(&marker), &limits);
    assert_eq!(result.outcome.stop, Some(Stop::Timeout));
    assert_eq!(std::fs::read_to_string(marker).unwrap(), "closed");
}
#[test]
fn hard_timeout_kills_detached_pipe_owner_without_hanging_reader_join() {
    let directory = tempfile::tempdir().unwrap();
    let marker = directory.path().join("child.pid");
    let mut limits = limits();
    limits.timeout = Duration::from_millis(550);
    let started = Instant::now();
    let result = capture("detached", Some(&marker), &limits);
    let pid = std::fs::read_to_string(marker).unwrap().parse().unwrap();
    assert_eq!(result.outcome.stop, Some(Stop::Timeout));
    assert!(result.outcome.owned_descendants_cleaned >= 1);
    assert!(stopped(pid));
    assert!(started.elapsed() < Duration::from_secs(4));
}
#[test]
fn normal_parent_exit_also_cleans_previously_observed_detached_children() {
    let directory = tempfile::tempdir().unwrap();
    let marker = directory.path().join("child.pid");
    let result = capture("early-parent", Some(&marker), &limits());
    let pid = std::fs::read_to_string(marker).unwrap().parse().unwrap();
    assert!(result.successful());
    assert!(result.outcome.owned_descendants_cleaned >= 1);
    assert!(stopped(pid));
}
#[test]
fn oversized_output_fails_even_after_a_recognized_pass() {
    let result = capture("oversized", None, &limits());
    assert_eq!(result.outcome.stop, Some(Stop::OutputLimit));
    assert_eq!(terminal::classify(&case(), result).failure, Some(Failure::OutputLimit));
}
#[test]
fn nonzero_exit_cannot_be_overridden_by_a_valid_pass_line() {
    assert_eq!(
        terminal::classify(&case(), capture("secret-failure", None, &limits())).failure,
        Some(Failure::ProcessFailed)
    );
}
#[test]
fn neither_a_different_pass_nor_a_missing_registration_can_match_the_expected_test() {
    assert_eq!(
        terminal::classify(&case(), capture("wrong-name", None, &limits())).failure,
        Some(Failure::NoRecognizedPass)
    );
    assert!(!terminal::registered(&capture("list-wrong", None, &limits()), "fixture_case"));
    assert!(terminal::classify(&case(), capture("pass", None, &limits())).passed);
}
#[test]
fn cancellation_uses_the_same_graceful_cleanup_path_as_timeout() {
    let directory = tempfile::tempdir().unwrap();
    let marker = directory.path().join("cleaned");
    let limits = limits();
    let cancel = limits.cancel.clone();
    let thread = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(400));
        cancel.store(true, Ordering::Relaxed);
    });
    let result = capture("graceful", Some(&marker), &limits);
    thread.join().unwrap();
    assert_eq!(result.outcome.stop, Some(Stop::Interrupted));
    assert_eq!(std::fs::read_to_string(marker).unwrap(), "closed");
}
#[test]
fn duplicate_inventory_and_invalid_names_are_rejected() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("cases.json");
    for input in [
        r#"[{"target":"fixture","name":"x","platform":"all"},{"target":"fixture","name":"x","platform":"all"}]"#,
        r#"[{"target":"../escape","name":"x","platform":"all"}]"#,
    ] {
        std::fs::write(&path, input).unwrap();
        assert!(terminal::load_inventory(&path).is_err());
    }
}

#[test]
fn interrupt_during_ignored_listing_retains_interruption_and_prevents_test_execution() {
    let directory = tempfile::tempdir().unwrap();
    let limits = limits();
    let cancel = limits.cancel.clone();
    let thread = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(400));
        cancel.store(true, Ordering::Relaxed);
    });
    let executable = Path::new(env!("CARGO_BIN_EXE_driver-fixture"));
    let record =
        terminal::execute_case(executable, &case(), executable, directory.path(), &limits).unwrap();
    thread.join().unwrap();
    assert_eq!(record.failure, Some(Failure::Interrupted));
    assert_eq!(record.process.unwrap().stop, Some(Stop::Interrupted));
}
