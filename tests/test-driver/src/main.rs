use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use ode_test_driver::{process, terminal};

fn main() -> std::process::ExitCode {
    match entry() {
        Ok(true) => std::process::ExitCode::SUCCESS,
        Ok(false) => std::process::ExitCode::FAILURE,
        Err(_) => {
            eprintln!(
                "FAIL: test driver could not complete; child diagnostics are intentionally private"
            );
            std::process::ExitCode::FAILURE
        },
    }
}
fn entry() -> Result<bool> {
    let mut arguments = std::env::args_os().skip(1);
    let command = arguments.next();
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|path| path.parent())
        .context("No workspace")?
        .to_path_buf();
    if command.as_deref().and_then(|value| value.to_str()) == Some("verify-package") {
        return ode_test_driver::package::entry(arguments.collect(), &workspace);
    }
    process::install_interrupt_handlers();
    match command.as_deref().and_then(|value| value.to_str()) {
        Some("tuwunel") => return ode_test_driver::tuwunel::entry(arguments.collect(), &workspace),
        Some("linux-credentials") => {
            return ode_test_driver::linux_credentials::entry(
                false,
                arguments.collect(),
                &workspace,
            );
        },
        Some("__linux-credentials-session") => {
            return ode_test_driver::linux_credentials::entry(
                true,
                arguments.collect(),
                &workspace,
            );
        },
        Some("--help" | "-h") => {
            println!(
                "ode-test-driver terminal --binary ABS --artifacts ABS [--cases FILE] [--timeout SECONDS] [--offline]\node-test-driver tuwunel [--artifacts ABS] [--test-binary ABS] [-- COMMAND...]\node-test-driver linux-credentials [--artifacts ABS] [--test-binary ABS]\node-test-driver verify-package --target TRIPLE --profile release|release-lto"
            );
            return Ok(true);
        },
        Some("terminal") => {},
        _ => bail!("Expected terminal command"),
    }
    let mut binary = None;
    let mut artifacts = None;
    let mut inventory = workspace.join("tests/terminal-harness/cases.json");
    let mut timeout = Duration::from_secs(240);
    let mut offline = false;
    while let Some(argument) = arguments.next() {
        match argument.to_str() {
            Some("--binary") => {
                binary = Some(PathBuf::from(arguments.next().context("Missing binary")?))
            },
            Some("--artifacts") => {
                artifacts = Some(PathBuf::from(arguments.next().context("Missing artifacts")?))
            },
            Some("--cases") => {
                inventory = PathBuf::from(arguments.next().context("Missing inventory")?)
            },
            Some("--timeout") => {
                let seconds = arguments
                    .next()
                    .context("Missing timeout")?
                    .to_str()
                    .context("Invalid timeout")?
                    .parse::<u64>()?;
                timeout = Duration::from_secs(seconds);
            },
            Some("--offline") => offline = true,
            _ => bail!("Unknown argument"),
        }
    }
    terminal::run(&terminal::Options {
        workspace,
        binary: binary.context("Missing binary")?,
        artifacts: artifacts.context("Missing artifacts")?,
        inventory,
        timeout,
        offline,
    })
}
