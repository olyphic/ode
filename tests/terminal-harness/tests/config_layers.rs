//! Default config discovery through the actual process environment, without `-C`.
#![cfg(any(target_os = "linux", target_os = "macos"))]

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Result;
use ode_terminal_harness::matrix::{MatrixFixture, MatrixOptions};
use ode_terminal_harness::{Fixture, SpawnOptions, Terminal};

#[path = "support/account_flow.rs"]
pub mod account_flow;
use account_flow::{Credentials, sign_in, wait_connected};

fn native_config(fixture: &Fixture) -> PathBuf {
    fixture.root().join("home/Library/Application Support/ode/config.toml")
}

fn spawn_discovered(
    fixture: &Fixture,
    server: &MatrixFixture,
    credentials: &Credentials,
    name: &str,
    arguments: &[&str],
) -> Result<Terminal> {
    let mut terminal =
        Terminal::spawn_with_options(fixture, name, arguments, 120, 40, SpawnOptions {
            discover_config: true,
            ..Default::default()
        })?;
    terminal.set_session_timeout(Duration::from_secs(90));
    credentials.register(&mut terminal, server);
    Ok(terminal)
}

#[test]
#[ignore = "prebuilt ode; isolated XDG discovery and localhost synthetic sign-in"]
fn xdg_discovery_preserves_location_and_restores_saved_session() -> Result<()> {
    let fixture = Fixture::new()?;
    let server = MatrixFixture::start(MatrixOptions::default())?;
    let credentials = Credentials::new("@alice:example.invalid", "alice");
    let source = format!("# shared configuration\n{}", fs::read_to_string(fixture.config())?);
    fs::write(fixture.config(), &source)?;

    let mut terminal =
        spawn_discovered(&fixture, &server, &credentials, "xdg-only-sign-in", &["--login"])?;
    sign_in(&mut terminal, &server, &credentials)?;
    let saved = fs::read_to_string(fixture.config())?;
    terminal.require(
        saved.contains("# shared configuration") && saved.contains(&credentials.user),
        "default discovery did not preserve and update the existing XDG configuration",
    )?;
    terminal.require(
        !native_config(&fixture).exists(),
        "XDG-only sign-in unexpectedly created a native configuration override",
    )?;
    let logins = server.snapshot().logins;
    terminal.require(
        logins.get(&credentials.user) == Some(&1),
        "XDG discovery did not authenticate the synthetic account exactly once",
    )?;
    terminal.quit_cleanly()?;
    drop(terminal);

    let mut terminal = spawn_discovered(&fixture, &server, &credentials, "xdg-only-restart", &[])?;
    wait_connected(&mut terminal, &server, &credentials)?;
    terminal.require(
        server.snapshot().logins == logins,
        "default-discovered account performed another password login after restart",
    )?;
    terminal.require(
        !native_config(&fixture).exists() && fs::read_to_string(fixture.config())? == saved,
        "restoring the XDG account changed its discovered configuration location or metadata",
    )?;
    terminal.require(
        server.snapshot().message_contents.is_empty(),
        "configuration discovery unexpectedly sent a Matrix message",
    )?;
    terminal.quit_cleanly()
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "prebuilt ode on macOS; isolated native/XDG layers and relative include"]
fn native_override_relative_include_preserves_lower_layers_and_restores_session() -> Result<()> {
    let fixture = Fixture::new()?;
    let server = MatrixFixture::start(MatrixOptions::default())?;
    let credentials = Credentials::new("@alice:example.invalid", "alice");
    let source = format!(
        "# shared configuration\n{}\n[profiles.alice]\nuser_id = \"@alice:example.invalid\"\nurl = \"http://127.0.0.1:9\"\n",
        fs::read_to_string(fixture.config())?
    );
    fs::write(fixture.config(), source.as_bytes())?;
    let native = native_config(&fixture);
    fs::create_dir_all(native.parent().expect("native config has a parent"))?;
    fs::write(&native, "# machine-specific settings\ninclude = [\"local.toml\"]\n")?;
    let included = native.with_file_name("local.toml");
    let include_source =
        format!("[profiles.alice]\nurl = {}\n", serde_json::to_string(server.url())?);
    fs::write(&included, include_source.as_bytes())?;

    let mut terminal =
        spawn_discovered(&fixture, &server, &credentials, "native-layer-sign-in", &["--login"])?;
    terminal.wait_text(&credentials.user)?;
    terminal.click(&credentials.user)?;
    terminal.wait_text("Password")?;
    terminal.focus_field("Password")?;
    terminal.paste(&credentials.password)?;
    terminal.assert_masked()?;
    terminal.click("Sign in")?;
    wait_connected(&mut terminal, &server, &credentials)?;
    terminal.require(
        fs::read(fixture.config())? == source.as_bytes() &&
            fs::read(&included)? == include_source.as_bytes(),
        "account save modified a shared configuration or relative include",
    )?;
    let saved_native = fs::read_to_string(&native)?;
    terminal.require(
        saved_native.contains("# machine-specific settings") &&
            saved_native.contains("include = [\"local.toml\"]") &&
            saved_native.contains(&credentials.user),
        "account save did not preserve and update the native configuration override",
    )?;
    let logins = server.snapshot().logins;
    terminal.require(
        logins.get(&credentials.user) == Some(&1),
        "the native relative include did not override the unusable shared homeserver",
    )?;
    terminal.quit_cleanly()?;
    drop(terminal);

    let mut terminal =
        spawn_discovered(&fixture, &server, &credentials, "native-layer-restart", &[])?;
    wait_connected(&mut terminal, &server, &credentials)?;
    terminal.require(
        server.snapshot().logins == logins,
        "the layered account performed another password login after restart",
    )?;
    terminal.require(
        fs::read(fixture.config())? == source.as_bytes() &&
            fs::read(&included)? == include_source.as_bytes() &&
            fs::read_to_string(&native)? == saved_native,
        "restoring the layered account changed configuration files",
    )?;
    terminal.require(
        server.snapshot().message_contents.is_empty(),
        "layered configuration discovery unexpectedly sent a Matrix message",
    )?;
    terminal.quit_cleanly()
}
