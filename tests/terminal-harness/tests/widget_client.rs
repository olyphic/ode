//! Initial migrations from the Python smoke suite. Run explicitly against a built binary.
use std::fs;
use std::time::Duration;

use anyhow::Result;
use ode_terminal_harness::{Fixture, Terminal};
use zeroize::Zeroizing;

fn row_text(screen: &vt100::Screen, row: u16, left: u16, right: u16) -> String {
    (left..right)
        .filter_map(|column| screen.cell(row, column))
        .map(|cell| cell.contents())
        .collect()
}

fn sidebar_text(screen: &vt100::Screen) -> String {
    let (rows, _) = screen.size();
    (0..rows.get())
        .map(|row| row_text(screen, row, 0, 29))
        .collect::<Vec<_>>()
        .join("\n")
}

fn composer(screen: &vt100::Screen) -> Option<String> {
    let (rows, columns) = screen.size();
    for top in (0..rows.get()).rev() {
        let row = row_text(screen, top, 0, columns.get());
        if !row.contains("Message") {
            continue;
        }
        let left = (0..columns.get())
            .find(|column| screen.cell(top, *column).is_some_and(|cell| cell.contents() == "╭"));
        let right = (0..columns.get())
            .rev()
            .find(|column| screen.cell(top, *column).is_some_and(|cell| cell.contents() == "╮"));
        let (Some(left), Some(right)) = (left, right) else {
            continue;
        };
        for bottom in top + 1..rows.get() {
            if screen.cell(bottom, left).is_some_and(|cell| cell.contents() == "╰") &&
                screen.cell(bottom, right).is_some_and(|cell| cell.contents() == "╯")
            {
                return Some(
                    (top + 1..bottom)
                        .map(|row| row_text(screen, row, left + 1, right))
                        .collect::<Vec<_>>()
                        .join("\n"),
                );
            }
        }
    }
    None
}

fn wait_draft(terminal: &mut Terminal, draft: &str) -> Result<()> {
    terminal.wait("the unsent draft remains inside the composer", |screen| {
        composer(screen).is_some_and(|value| value.contains(draft))
    })
}

#[test]
#[ignore = "requires ODE_TEST_BINARY pointing to a prebuilt ode; no account or network"]
fn demo_shortcuts_palette_focus_and_resize_preserve_an_unsent_draft() -> Result<()> {
    let fixture = Fixture::new()?;
    let mut terminal = Terminal::spawn(&fixture, "demo-shortcuts", &["--demo"], 120, 40)?;
    terminal.wait_text("OFFLINE DEMO")?;
    terminal.wait_text("Nothing leaves your machine.")?;
    terminal.send(b"\x0a")?; // Ctrl+J: composer.
    terminal.paste("Rust PTY unsent canary")?;
    wait_draft(&mut terminal, "Rust PTY unsent canary")?;

    terminal.send(b"\x00/")?; // Ctrl+Space, then room-filter shortcut.
    terminal.paste("Maya")?;
    terminal.wait("room filter is focused and filters the sidebar", |screen| {
        let sidebar = sidebar_text(screen);
        sidebar.contains("Maya Chen") && !sidebar.contains("Design & ideas")
    })?;
    wait_draft(&mut terminal, "Rust PTY unsent canary")?;
    terminal.send(b"\x1b")?;
    terminal.wait("Escape restores unfiltered rooms in the sidebar", |screen| {
        sidebar_text(screen).contains("Design & ideas")
    })?;
    terminal.send(b"\x00!")?; // Rooms -> composer, then literal text.
    wait_draft(&mut terminal, "Rust PTY unsent canary!")?;

    terminal.send(b"\x10")?; // Ctrl+P.
    terminal.wait_text("Command palette")?;
    terminal.paste("Appearance: Light")?;
    terminal.send(b"\r")?;
    terminal.wait("the palette applies an appearance action and closes", |screen| {
        let text = screen.contents();
        text.contains("Appearance: Light") && !text.contains("Command palette")
    })?;
    wait_draft(&mut terminal, "Rust PTY unsent canary!")?;

    terminal.send(b"\x0b")?; // Ctrl+K: messages.
    terminal.wait_text("r reply")?;
    terminal.send(b"\r")?;
    terminal.wait_text("Message actions")?;
    terminal.send(b"\x1b")?;
    terminal
        .wait("message actions close", |screen| !screen.contents().contains("Message actions"))?;
    terminal.send(b"\x1b")?;
    terminal.wait("Escape returns keyboard focus to the composer", |screen| {
        let (rows, columns) = screen.size();
        row_text(screen, rows.get() - 1, 0, columns.get()).contains("Messages stay on this device")
    })?;
    terminal.send(b"?")?;
    wait_draft(&mut terminal, "Rust PTY unsent canary!?")?;
    terminal.resize(82, 28)?;
    wait_draft(&mut terminal, "Rust PTY unsent canary!?")?;
    terminal.resize(120, 40)?;
    wait_draft(&mut terminal, "Rust PTY unsent canary!?")?;
    terminal.require(
        !terminal.text().contains("Message queued"),
        "a navigation shortcut unexpectedly submitted the draft",
    )?;
    terminal.quit_cleanly()
}

#[test]
#[ignore = "requires ODE_TEST_BINARY; isolated form-only test, no authentication or OS keychain"]
fn login_validation_masks_pasted_password_and_saves_no_credentials() -> Result<()> {
    let fixture = Fixture::new()?;
    let original_config = fs::read(fixture.config())?;
    let mut terminal = Terminal::spawn(&fixture, "login-masking", &["--login"], 120, 40)?;
    terminal.wait_text("Matrix ID")?;
    terminal.paste("local-username")?;
    terminal.send(b"\r")?;
    terminal.wait_text("Enter your full Matrix ID")?;
    terminal.set_input("Matrix ID", "@terminal-fixture:example.invalid")?;
    terminal.click("Connection settings")?;
    terminal.wait_text("Homeserver")?;
    terminal.set_input("Homeserver", "ftp://example.invalid")?;
    terminal.click("Continue")?;
    terminal.wait_text("Homeservers need an HTTP or HTTPS URL.")?;
    terminal.set_input("Homeserver", "http://127.0.0.1:9")?;
    terminal.click("Continue")?;
    terminal.wait_text("Password")?;
    let text = terminal.text();
    terminal.require(
        !text.contains("Matrix ID") && !text.contains("Connection settings"),
        "the password step retained editable account settings",
    )?;
    terminal.require(
        !text.contains("Enter your password, or choose browser sign-in."),
        "Continue also submitted an empty password",
    )?;

    let password = Zeroizing::new("synthetic-Rust-PTY-password-canary".to_owned());
    terminal.register_secret(&password); // Register before input, including on early failures.
    terminal.focus_field("Password")?;
    terminal.paste(&password)?;
    terminal.pump(Duration::from_millis(150))?;
    terminal.assert_masked()?;
    terminal.require(
        terminal.text().contains("•••"),
        "the password field did not paint its masking glyphs",
    )?;
    terminal.send(b"\t\x1b[Z")?;
    terminal.pump(Duration::from_millis(100))?;
    terminal.assert_masked()?;
    terminal.require(
        terminal.text().contains("•••"),
        "Tab navigation lost the masked password field",
    )?;
    terminal.require(
        fs::read(fixture.config())? == original_config,
        "validation or password entry changed account metadata",
    )?;
    terminal.require(
        !fixture.root().join("data/profiles").exists(),
        "a form-only test created saved credential data",
    )?;
    terminal.quit_cleanly()
}
