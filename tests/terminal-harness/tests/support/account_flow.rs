//! Shared synthetic login helpers. Every credential is registered before authentication.
use std::time::{Duration, Instant};

use anyhow::Result;
use ode_terminal_harness::Terminal;
use ode_terminal_harness::matrix::MatrixFixture;
use zeroize::Zeroizing;

pub struct Credentials {
    pub user: String,
    pub profile: String,
    pub password: Zeroizing<String>,
    pub passphrase: Zeroizing<String>,
}

impl Credentials {
    pub fn new(user: &str, profile: &str) -> Self {
        Self {
            user: user.into(),
            profile: profile.into(),
            password: Zeroizing::new("Synthetic terminal Matrix password 2026".into()),
            passphrase: Zeroizing::new("Synthetic terminal storage passphrase 2026".into()),
        }
    }

    pub fn register(&self, terminal: &mut Terminal, server: &MatrixFixture) {
        terminal.register_secret(&self.password);
        terminal.register_secret(&self.passphrase);
        terminal.register_secret(&server.token_for(&self.user));
        for token in server.tokens() {
            terminal.register_secret(&token);
        }
    }
}

pub fn prepare_sign_in(
    terminal: &mut Terminal,
    server: &MatrixFixture,
    credentials: &Credentials,
) -> Result<()> {
    credentials.register(terminal, server);
    terminal.wait_text("Matrix ID")?;
    terminal.set_input("Matrix ID", &credentials.user)?;
    if !terminal.text().contains("Homeserver") {
        terminal.click("Connection settings")?;
    }
    terminal.wait_text("Homeserver")?;
    terminal.set_input("Homeserver", server.url())?;
    terminal.set_input("Account name", &credentials.profile)?;
    terminal.click("Continue")?;
    terminal.wait_text("Password")?;
    terminal.require(
        !terminal.text().contains("Enter your password, or choose browser sign-in."),
        "Continue also submitted an empty password",
    )?;
    terminal.focus_field("Password")?;
    terminal.paste(&credentials.password)?;
    terminal.assert_masked()?;
    terminal.click("Sign in")
}

fn unlock_if_needed(terminal: &mut Terminal, credentials: &Credentials) -> Result<()> {
    let text = terminal.text();
    terminal.require(
        !text.contains("Try keychain again"),
        "synthetic fixture unexpectedly attempted the OS keychain",
    )?;
    let setup = text.contains("Protect this account") && text.contains("Create secure storage");
    let unlock = text.contains("Unlock account") && !text.contains("Unlocking");
    if (!setup && !unlock) ||
        !text.contains("Storage passphrase") ||
        (setup && !text.contains("Confirm passphrase"))
    {
        return Ok(());
    }
    terminal.require(
        !text.contains("Check the passphrase") && !text.contains("account is busy"),
        "synthetic automatic storage unlock was rejected",
    )?;
    terminal.focus_field("Storage passphrase")?;
    terminal.send(b"\x01")?; // SecretField: select all, unlike native Input's Home action.
    terminal.paste(&credentials.passphrase)?;
    if setup {
        terminal.focus_field("Confirm passphrase")?;
        terminal.send(b"\x01")?;
        terminal.paste(&credentials.passphrase)?;
    }
    terminal.click(if setup {
        "Create secure storage"
    } else {
        "Unlock"
    })
}

pub fn wait_text(
    terminal: &mut Terminal,
    server: &MatrixFixture,
    credentials: &Credentials,
    text: &str,
) -> Result<()> {
    credentials.register(terminal, server);
    let deadline = Instant::now() + Duration::from_secs(35);
    loop {
        terminal.pump(Duration::from_millis(30))?;
        terminal.assert_masked()?;
        if terminal.text().contains(text) {
            return Ok(());
        }
        unlock_if_needed(terminal, credentials)?;
        if Instant::now() >= deadline || terminal.process_exited()? {
            return terminal.require(
                false,
                "synthetic account flow did not reach its expected screen before the deadline",
            );
        }
    }
}

pub fn wait_connected(
    terminal: &mut Terminal,
    server: &MatrixFixture,
    credentials: &Credentials,
) -> Result<()> {
    let localpart = credentials.user.trim_start_matches('@').split(':').next().unwrap_or("");
    wait_text(terminal, server, credentials, &format!("Local conversation for {localpart}"))
}

pub fn sign_in(
    terminal: &mut Terminal,
    server: &MatrixFixture,
    credentials: &Credentials,
) -> Result<()> {
    prepare_sign_in(terminal, server, credentials)?;
    wait_connected(terminal, server, credentials)
}

fn composer_text(screen: &vt100::Screen) -> Option<String> {
    let (rows, columns) = screen.size();
    for top in (0..rows.get()).rev() {
        let line: String = (0..columns.get())
            .filter_map(|column| screen.cell(top, column))
            .map(|cell| cell.contents())
            .collect();
        if !line.contains("Message") {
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
                        .map(|row| {
                            (left + 1..right)
                                .filter_map(|column| screen.cell(row, column))
                                .map(|cell| cell.contents())
                                .collect::<String>()
                        })
                        .collect::<Vec<_>>()
                        .join("\n"),
                );
            }
        }
    }
    None
}

pub fn wait_draft(terminal: &mut Terminal, value: &str) -> Result<()> {
    terminal.wait_for(
        Duration::from_secs(15),
        "the account's unsent draft remains in its composer",
        |screen| composer_text(screen).is_some_and(|draft| draft.contains(value)),
    )
}
