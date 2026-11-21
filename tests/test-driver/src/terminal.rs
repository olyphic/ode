//! Inventory-driven Rust libtest execution. Only validated inventory identifiers and static
//! classifications are serialized; Cargo diagnostics, panics and child output remain private.
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

use crate::process::{self, Capture, Limits, Outcome, Stop};

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Platform {
    All,
    Unix,
    LinuxMacos,
    Macos,
}
impl Platform {
    fn applies(self) -> bool {
        match self {
            Self::All => true,
            Self::Unix => cfg!(unix),
            Self::LinuxMacos => cfg!(any(target_os = "linux", target_os = "macos")),
            Self::Macos => cfg!(target_os = "macos"),
        }
    }
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Case {
    pub target: String,
    pub name: String,
    pub platform: Platform,
}
impl Case {
    pub fn id(&self) -> String {
        format!("{}--{}", self.target, self.name.replace("::", "--"))
    }
}
fn identifier(value: &str) -> bool {
    !value.is_empty() &&
        value.len() <= 200 &&
        value.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}
pub fn load_inventory(path: &Path) -> Result<Vec<Case>> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?.take(256 * 1024 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 256 * 1024, "Inventory exceeds bound");
    let all: Vec<Case> = serde_json::from_slice(&bytes)?;
    ensure!(!all.is_empty() && all.len() <= 512, "Invalid inventory count");
    let mut seen = BTreeSet::new();
    let mut cases = Vec::new();
    for case in all {
        ensure!(
            identifier(&case.target) && case.name.split("::").all(identifier),
            "Invalid inventory identity"
        );
        ensure!(
            seen.insert((case.target.clone(), case.name.clone())),
            "Duplicate inventory identity"
        );
        if case.platform.applies() {
            cases.push(case);
        }
    }
    ensure!(!cases.is_empty(), "No applicable cases");
    Ok(cases)
}
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Failure {
    MissingExecutable,
    RegistrationFailed,
    MissingExpectedTest,
    ProcessFailed,
    TimedOut,
    Interrupted,
    OutputLimit,
    CleanupFailed,
    NoRecognizedPass,
}
#[derive(Serialize)]
pub struct Record {
    pub target: String,
    pub name: String,
    pub passed: bool,
    pub failure: Option<Failure>,
    pub process: Option<Outcome>,
    /// Relative, validated reference only. Harness captures have their own redaction policy.
    pub artifact_directory: String,
}
impl Record {
    pub fn failure(case: &Case, reason: Failure) -> Self {
        Self {
            target: case.target.clone(),
            name: case.name.clone(),
            passed: false,
            failure: Some(reason),
            process: None,
            artifact_directory: format!("captures/{}", case.id()),
        }
    }
}
pub fn registered(capture: &Capture, name: &str) -> bool {
    capture.successful() &&
        String::from_utf8_lossy(capture.output())
            .lines()
            .filter(|line| *line == format!("{name}: test"))
            .count() ==
            1
}
pub fn classify(case: &Case, capture: Capture) -> Record {
    let failure = match capture.outcome.stop {
        Some(Stop::Timeout) => Some(Failure::TimedOut),
        Some(Stop::Interrupted) => Some(Failure::Interrupted),
        Some(Stop::OutputLimit) => Some(Failure::OutputLimit),
        Some(Stop::CleanupError | Stop::PipeHeld) => Some(Failure::CleanupFailed),
        Some(Stop::ProcessError) => Some(Failure::ProcessFailed),
        None if capture.outcome.exit_code != Some(0) => Some(Failure::ProcessFailed),
        None => {
            let text = String::from_utf8_lossy(capture.output());
            let expected = format!("test {} ... ok", case.name);
            let summaries: Vec<_> =
                text.lines().filter(|line| line.starts_with("test result:")).collect();
            let correct = text.lines().filter(|line| *line == expected).count() == 1 &&
                text.lines()
                    .filter(|line| line.starts_with("test ") && line.ends_with(" ... ok"))
                    .count() ==
                    1 &&
                summaries.len() == 1 &&
                summaries[0].starts_with("test result: ok. 1 passed; 0 failed;");
            if correct {
                None
            } else {
                Some(Failure::NoRecognizedPass)
            }
        },
    };
    Record {
        target: case.target.clone(),
        name: case.name.clone(),
        passed: failure.is_none(),
        failure,
        process: Some(capture.outcome.clone()),
        artifact_directory: format!("captures/{}", case.id()),
    }
}

pub struct Options {
    pub workspace: PathBuf,
    pub binary: PathBuf,
    pub artifacts: PathBuf,
    pub inventory: PathBuf,
    pub timeout: Duration,
    pub offline: bool,
}
/// Cargo is invoked once to compile/discover all integration binaries, never the application.
fn discover(options: &Options) -> Result<BTreeMap<String, PathBuf>> {
    let cargo = std::env::var_os("CARGO")
        .unwrap_or_else(|| std::ffi::OsString::from(option_env!("CARGO").unwrap_or("cargo")));
    let mut command = Command::new(cargo);
    command.current_dir(&options.workspace).args([
        "test",
        "-p",
        "ode-terminal-harness",
        "--tests",
        "--no-run",
        "--locked",
        "--message-format=json",
    ]);
    if options.offline {
        command.arg("--offline");
    }
    let limits = Limits {
        timeout: Duration::from_secs(900),
        ..Default::default()
    };
    let capture = process::run(&mut command, &limits)?;
    ensure!(capture.successful(), "Harness compilation failed");
    let mut binaries = BTreeMap::new();
    for line in capture.output().split(|byte| *byte == b'\n') {
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(line) else {
            continue;
        };
        if value["reason"] != "compiler-artifact" || value["profile"]["test"] != true {
            continue;
        }
        let integration = value["target"]["kind"]
            .as_array()
            .is_some_and(|kinds| kinds.iter().any(|kind| kind == "test"));
        if !integration {
            continue;
        }
        if let (Some(name), Some(path)) =
            (value["target"]["name"].as_str(), value["executable"].as_str())
        {
            ensure!(identifier(name), "Unexpected Cargo target identity");
            let path = PathBuf::from(path);
            ensure!(path.is_absolute() && path.is_file(), "Missing Cargo executable");
            ensure!(binaries.insert(name.to_owned(), path).is_none(), "Duplicate Cargo executable");
        }
    }
    ensure!(!binaries.is_empty(), "No integration executables discovered");
    Ok(binaries)
}
fn command(executable: &Path, fixture: &Path, binary: &Path, artifacts: &Path) -> Result<Command> {
    let mut command = Command::new(executable);
    command.env_clear();
    for name in ["PATH", "SystemRoot", "WINDIR"] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    for (key, name) in [
        ("HOME", "home"),
        ("USERPROFILE", "home"),
        ("APPDATA", "appdata"),
        ("LOCALAPPDATA", "localappdata"),
        ("XDG_CONFIG_HOME", "config"),
        ("XDG_DATA_HOME", "data"),
        ("XDG_CACHE_HOME", "cache"),
        ("XDG_STATE_HOME", "state"),
        ("TMPDIR", "tmp"),
        ("TMP", "tmp"),
        ("TEMP", "tmp"),
    ] {
        let path = fixture.join(name);
        std::fs::create_dir_all(&path)?;
        command.env(key, path);
    }
    command
        .current_dir(fixture)
        .env("ODE_TEST_BINARY", binary)
        .env("ODE_TEST_ARTIFACTS", artifacts)
        .env("RUST_BACKTRACE", "0");
    Ok(command)
}
pub fn execute_case(
    executable: &Path,
    case: &Case,
    binary: &Path,
    artifacts: &Path,
    limits: &Limits,
) -> Result<Record> {
    let fixture = tempfile::Builder::new().prefix("ode-driver-case-").tempdir()?;
    let captures = artifacts.join("captures").join(case.id());
    let mut listing = command(executable, fixture.path(), binary, &captures)?;
    listing.args([
        "--ignored",
        "--list",
        "--format",
        "terse",
        "--color",
        "never",
    ]);
    let listed = process::run(&mut listing, limits)?;
    if !listed.successful() {
        let mut record = classify(case, listed);
        if record.failure == Some(Failure::ProcessFailed) {
            record.failure = Some(Failure::RegistrationFailed);
        }
        return Ok(record);
    }
    if !registered(&listed, &case.name) {
        return Ok(Record::failure(case, Failure::MissingExpectedTest));
    }
    let mut test = command(executable, fixture.path(), binary, &captures)?;
    test.args([
        &case.name,
        "--ignored",
        "--exact",
        "--test-threads=1",
        "--format",
        "pretty",
        "--color",
        "never",
    ]);
    Ok(classify(case, process::run(&mut test, limits)?))
}
pub fn run(options: &Options) -> Result<bool> {
    ensure!(
        options.binary.is_absolute() && options.binary.is_file(),
        "Expected prebuilt application file"
    );
    ensure!(options.artifacts.is_absolute(), "Expected absolute artifacts directory");
    ensure!(
        !options.timeout.is_zero() && options.timeout <= Duration::from_secs(900),
        "Invalid timeout"
    );
    let cases = load_inventory(&options.inventory)?;
    let executables = discover(options)?;
    std::fs::create_dir_all(&options.artifacts)?;
    let mut all_passed = true;
    for case in cases {
        let record = match executables.get(&case.target) {
            Some(executable) => {
                execute_case(executable, &case, &options.binary, &options.artifacts, &Limits {
                    timeout: options.timeout,
                    ..Default::default()
                })?
            },
            None => Record::failure(&case, Failure::MissingExecutable),
        };
        std::fs::write(
            options.artifacts.join(format!("{}.json", case.id())),
            serde_json::to_vec_pretty(&record)?,
        )?;
        println!("{}: {}/{}", if record.passed { "PASS" } else { "FAIL" }, case.target, case.name);
        all_passed &= record.passed;
        if record.failure == Some(Failure::Interrupted) {
            break;
        }
    }
    Ok(all_passed)
}
