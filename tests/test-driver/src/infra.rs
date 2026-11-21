//! Shared discovery, exact libtest validation and opt-in sanitized fixture diagnostics.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{Result, ensure};

use crate::process::{self, Limits};
use crate::terminal::{self, Case, Platform, Record};

pub fn base_command(executable: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut command = Command::new(executable);
    command.env_clear();
    for key in [
        "PATH",
        "SystemRoot",
        "WINDIR",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
    ] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    command.env("RUST_BACKTRACE", "0");
    command
}

pub fn build(
    workspace: &Path,
    package: &str,
    target: Option<&str>,
    offline: bool,
) -> Result<BTreeMap<String, PathBuf>> {
    ensure!(
        !package.is_empty() &&
            package
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
        "Invalid package identity"
    );
    let cargo =
        std::env::var_os("CARGO").unwrap_or_else(|| option_env!("CARGO").unwrap_or("cargo").into());
    let mut command = Command::new(cargo);
    command.current_dir(workspace).args([
        "test",
        "-p",
        package,
        "--no-run",
        "--locked",
        "--message-format=json",
    ]);
    if let Some(target) = target {
        command.args(["--test", target]);
    }
    if offline {
        command.arg("--offline");
    }
    let capture = process::run(&mut command, &Limits {
        timeout: Duration::from_secs(900),
        ..Default::default()
    })?;
    ensure!(capture.successful(), "Fixture compilation failed");
    let mut binaries = BTreeMap::new();
    for line in capture.output().split(|b| *b == b'\n') {
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(line) else {
            continue;
        };
        if value["reason"] != "compiler-artifact" || value["profile"]["test"] != true {
            continue;
        }
        let kind = value["target"]["kind"]
            .as_array()
            .is_some_and(|kinds| kinds.iter().any(|kind| kind == "test" || kind == "lib"));
        if !kind {
            continue;
        }
        if let (Some(name), Some(path)) =
            (value["target"]["name"].as_str(), value["executable"].as_str())
        {
            let path = PathBuf::from(path);
            ensure!(path.is_absolute() && path.is_file(), "Missing fixture executable");
            ensure!(
                binaries.insert(name.to_owned(), path).is_none(),
                "Duplicate fixture executable"
            );
        }
    }
    ensure!(!binaries.is_empty(), "No fixture executables");
    Ok(binaries)
}

pub fn require_tests(command: &mut Command, names: &[&str], limits: &Limits) -> Result<()> {
    ensure!(!names.is_empty(), "Expected test names must not be empty");
    command.args([
        "--ignored",
        "--list",
        "--format",
        "terse",
        "--color",
        "never",
    ]);
    let capture = process::run(command, limits)?;
    ensure!(capture.successful(), "Fixture registration failed");
    ensure!(
        names.iter().all(|name| terminal::registered(&capture, name)),
        "Expected fixture test is missing"
    );
    Ok(())
}

pub fn run_exact(
    command: &mut Command,
    target: &str,
    name: &str,
    limits: &Limits,
) -> Result<Record> {
    command.args([
        name,
        "--ignored",
        "--exact",
        "--test-threads=1",
        "--color",
        "never",
        "--format",
        "pretty",
    ]);
    Ok(terminal::classify(
        &Case {
            target: target.into(),
            name: name.into(),
            platform: Platform::All,
        },
        process::run(command, limits)?,
    ))
}

/// Call only for fixture logs whose explicitly supplied secrets are known. Raw child output
/// remains private by default; this is not a replacement for the driver's static summaries.
pub fn sanitized_log(bytes: &[u8], secrets: &[&str]) -> Result<String> {
    ensure!(bytes.len() <= 4 * 1024 * 1024, "Fixture log exceeds bound");
    let plain = strip_ansi_escapes::strip(bytes);
    let mut text = String::from_utf8_lossy(&plain).into_owned();
    for secret in secrets.iter().filter(|secret| !secret.is_empty()) {
        text = text.replace(secret, "[REDACTED]");
    }
    let bearer = regex::Regex::new(r#"(?i)(Bearer\s+)[^\s"'<>]+"#)?;
    text = bearer.replace_all(&text, "${1}[REDACTED]").into_owned();
    let fields = regex::Regex::new(
        r#"(?i)("(?:access_token|refresh_token|password|token)"\s*:\s*)"(?:\\.|[^"\\])*""#,
    )?;
    Ok(fields.replace_all(&text, "${1}\"[REDACTED]\"").into_owned())
}

#[cfg(test)]
mod tests {
    #[test]
    fn fixture_log_redaction_removes_split_ansi_secrets_and_unknown_token_fields() {
        let input = b"prefix syn\x1b[31mthetic-secret\x1b[0m Bearer unknown-token {\"access_token\":\"other-token\",\"password\":\"escaped\\\"secret\"} suffix";
        let result = super::sanitized_log(input, &["synthetic-secret", ""]).unwrap();
        for secret in [
            "synthetic-secret",
            "unknown-token",
            "other-token",
            "escaped",
        ] {
            assert!(!result.contains(secret));
        }
        assert!(result.contains("prefix") && result.contains("suffix"));
        assert!(super::sanitized_log(&vec![0; 4 * 1024 * 1024 + 1], &[]).is_err());
    }
}
