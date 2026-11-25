//! Port of account/logout/recovery/removal and local-vault Python terminal checks.
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::Result;
use ode_terminal_harness::matrix::{MatrixFixture, MatrixOptions};
use ode_terminal_harness::{Fixture, Terminal};
use zeroize::Zeroizing;

#[path = "support/account_flow.rs"]
pub mod account_flow;
use account_flow::{Credentials, prepare_sign_in, sign_in, wait_connected, wait_draft, wait_text};

fn spawn(
    fixture: &Fixture,
    server: &MatrixFixture,
    credentials: &Credentials,
    name: &str,
    args: &[&str],
) -> Result<Terminal> {
    let mut terminal = Terminal::spawn(fixture, name, args, 120, 44)?;
    terminal.set_session_timeout(Duration::from_secs(180));
    credentials.register(&mut terminal, server);
    Ok(terminal)
}

fn files(directory: &Path, paths: &mut Vec<PathBuf>) -> Result<()> {
    if !directory.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            files(&entry.path(), paths)?;
        } else if entry.file_type()?.is_file() {
            paths.push(entry.path());
        }
    }
    Ok(())
}

fn private_files(
    terminal: &mut Terminal,
    fixture: &Fixture,
    server: &MatrixFixture,
    credentials: &Credentials,
    additional: &[&str],
) -> Result<()> {
    let mut needles = vec![
        credentials.password.as_bytes().to_vec(),
        credentials.passphrase.as_bytes().to_vec(),
    ];
    needles.extend(
        server
            .snapshot()
            .server_accounts
            .iter()
            .map(|user| server.token_for(user).into_bytes()),
    );
    needles.extend(additional.iter().map(|secret| secret.as_bytes().to_vec()));
    let mut paths = Vec::new();
    files(fixture.root(), &mut paths)?;
    for path in paths {
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        terminal.require(
            !needles.iter().any(|needle| {
                !needle.is_empty() && bytes.windows(needle.len()).any(|part| part == needle)
            }),
            "a fixture credential was stored in plaintext",
        )?;
    }
    Ok(())
}

fn encrypted_session(terminal: &mut Terminal, fixture: &Fixture, name: &str) -> Result<Vec<u8>> {
    let bytes = fs::read(fixture.profile(name).join("session.json"))?;
    let value: serde_json::Value = serde_json::from_slice(&bytes)?;
    terminal.require(
        value["format"] == "ode-session" &&
            value.get("sealed").is_some() &&
            value.get("access_token").is_none(),
        "saved credentials are not an encrypted session envelope",
    )?;
    Ok(bytes)
}

fn retained_keys(terminal: &mut Terminal, fixture: &Fixture, name: &str) -> Result<()> {
    let profile = fixture.profile(name);
    terminal.require(
        profile.join("vault.json").is_file() &&
            profile.join("device.json").is_file() &&
            profile.join("sqlite/matrix-sdk-crypto.sqlite3").is_file(),
        "logout or removal discarded the vault, device information, or crypto database",
    )
}

fn open_accounts(terminal: &mut Terminal) -> Result<()> {
    terminal.click("Accounts")?;
    terminal.wait_text("Add account")
}

fn palette(terminal: &mut Terminal, query: &str) -> Result<()> {
    terminal.send(b"\x1b[112;6u")?;
    terminal.wait_text("Command palette")?;
    terminal.paste(query)?;
    terminal.send(b"\r")
}

fn wait_unlock_prompt(terminal: &mut Terminal) -> Result<()> {
    terminal.wait_for(
        Duration::from_secs(20),
        "the existing storage unlock form is fully visible",
        |screen| {
            let text = screen.contents();
            text.contains("Unlock account") &&
                text.contains("Storage passphrase") &&
                !text.contains("Unlocking")
        },
    )
}

fn wait_counter(
    terminal: &mut Terminal,
    description: &str,
    predicate: impl Fn() -> bool,
) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        terminal.pump(Duration::from_millis(30))?;
        terminal.assert_masked()?;
        if predicate() {
            return Ok(());
        }
        if terminal.process_exited()? {
            break;
        }
    }
    terminal.require(false, description)
}

#[test]
#[ignore = "prebuilt ode; native onboarding only, no authentication or OS keychain"]
fn onboarding_and_returning_account_use_native_forms_without_writes() -> Result<()> {
    for demo in [false, true] {
        let fixture = Fixture::new()?;
        fs::remove_file(fixture.config())?;
        let mut terminal = Terminal::spawn(
            &fixture,
            "native-onboarding",
            if demo { &["--demo"] } else { &[] },
            120,
            40,
        )?;
        if demo {
            terminal.wait_text("OFFLINE DEMO")?;
            // The header can arrive in an earlier PTY read than the footer control.
            terminal.wait_text("Sign in / Accounts")?;
            terminal.click("Sign in / Accounts")?;
        }
        terminal.wait_text("Matrix ID")?;
        terminal.require(
            !fixture.config().exists(),
            "opening native onboarding created account metadata",
        )?;
        terminal.quit_cleanly()?;
    }
    let fixture = Fixture::new()?;
    let mut config = fs::read_to_string(fixture.config())?;
    config.push_str("\n[profiles.returning]\nuser_id = \"@returning:example.invalid\"\nurl = \"http://127.0.0.1:9\"\n");
    fs::write(fixture.config(), &config)?;
    let mut terminal = Terminal::spawn(&fixture, "returning-account", &["--login"], 120, 40)?;
    terminal.wait_text("@returning:example.invalid")?;
    terminal.click("@returning:example.invalid")?;
    terminal.wait_text("Password")?;
    let text = terminal.text();
    terminal.require(
        text.contains("@returning:example.invalid") &&
            !text.contains("Matrix ID") &&
            !text.contains("Homeserver") &&
            !text.contains("Connection settings"),
        "a returning account did not open its summary-only password step",
    )?;
    terminal.require(
        fs::read_to_string(fixture.config())? == config &&
            !fixture.root().join("data/profiles").exists(),
        "opening a returning account changed its metadata or created credentials",
    )?;
    terminal.quit_cleanly()
}

#[test]
#[ignore = "local synthetic Matrix HTTP fixture and passphrase profiles only"]
fn accounts_switch_and_logout_preserve_other_sessions_keys_and_drafts() -> Result<()> {
    let server = MatrixFixture::start(MatrixOptions::default())?;
    let fixture = Fixture::new()?;
    let alice = Credentials::new("@alice:example.invalid", "alice");
    let bob = Credentials::new("@bob:example.invalid", "bob");
    let mut terminal = spawn(&fixture, &server, &alice, "accounts-logout", &["--login"])?;
    sign_in(&mut terminal, &server, &alice)?;
    let configured =
        format!("default_profile = \"alice\"\n{}", fs::read_to_string(fixture.config())?);
    fs::write(fixture.config(), &configured)?;
    terminal.focus_composer()?;
    terminal.paste("Unsent Alice account draft")?;
    wait_draft(&mut terminal, "Unsent Alice account draft")?;
    open_accounts(&mut terminal)?;
    terminal.click("Back to chat")?;
    wait_draft(&mut terminal, "Unsent Alice account draft")?;
    open_accounts(&mut terminal)?;
    terminal.click("+ Add account")?;
    sign_in(&mut terminal, &server, &bob)?;
    let configured = fs::read_to_string(fixture.config())?;
    terminal.require(
        configured.starts_with("default_profile = \"alice\"\n") &&
            !configured.contains("[opentui]"),
        "signing into another account changed the configured default or wrote frontend metadata",
    )?;
    terminal.focus_composer()?;
    terminal.paste("Unsent Bob account draft")?;
    wait_draft(&mut terminal, "Unsent Bob account draft")?;
    open_accounts(&mut terminal)?;
    terminal.click(&alice.user)?;
    wait_connected(&mut terminal, &server, &alice)?;
    wait_draft(&mut terminal, "Unsent Alice account draft")?;
    terminal.require(
        fs::read_to_string(fixture.config())? == configured,
        "switching to a saved account rewrote configuration",
    )?;
    terminal.require(
        !terminal.text().contains("Unsent Bob account draft"),
        "another account's draft appeared in the current conversation",
    )?;
    let expected = BTreeMap::from([(alice.user.clone(), 1), (bob.user.clone(), 1)]);
    terminal.require(
        server.snapshot().logins == expected,
        "account switching performed another password login",
    )?;
    let alice_before = encrypted_session(&mut terminal, &fixture, "alice")?;
    let bob_before = encrypted_session(&mut terminal, &fixture, "bob")?;
    private_files(&mut terminal, &fixture, &server, &alice, &[])?;

    palette(&mut terminal, "Log out")?;
    terminal.wait_text("Log out?")?;
    terminal.click("Cancel")?;
    wait_draft(&mut terminal, "Unsent Alice account draft")?;
    terminal.require(
        server.snapshot().logouts.is_empty() &&
            fs::read(fixture.profile("alice").join("session.json"))? == alice_before,
        "cancelling logout revoked or rewrote the active session",
    )?;
    palette(&mut terminal, "Log out")?;
    terminal.wait_text("Log out?")?;
    terminal.click("Log out")?;
    terminal.wait_text_for(Duration::from_secs(20), "Add account")?;
    terminal.require(
        server.snapshot().logouts == [alice.user.clone()] &&
            !server.tokens().contains(&server.token_for(&alice.user)),
        "logout did not revoke exactly the current fixture session",
    )?;
    terminal.require(
        !fixture.profile("alice").join("session.json").exists(),
        "logout retained the signed-out token file",
    )?;
    retained_keys(&mut terminal, &fixture, "alice")?;
    let config = fs::read_to_string(fixture.config())?;
    terminal.require(
        config.contains(&alice.user) && config.contains(&bob.user),
        "logout removed saved account profiles",
    )?;
    terminal.require(
        fs::read(fixture.profile("bob").join("session.json"))? == bob_before,
        "logging out changed another account's saved credentials",
    )?;
    terminal.click(&bob.user)?;
    wait_connected(&mut terminal, &server, &bob)?;
    wait_draft(&mut terminal, "Unsent Bob account draft")?;
    terminal.require(
        server.snapshot().logins == expected && server.snapshot().message_sends.is_empty(),
        "switching after logout reauthenticated or sent an unsent draft",
    )?;
    terminal.quit_cleanly()
}

#[test]
#[ignore = "local synthetic Matrix HTTP fixture; removes only temporary account profiles"]
fn inactive_and_current_account_removal_preserve_keys_server_accounts_and_draft() -> Result<()> {
    let server = MatrixFixture::start(MatrixOptions::default())?;
    let fixture = Fixture::new()?;
    let alice = Credentials::new("@alice:example.invalid", "alice");
    let bob = Credentials::new("@bob:example.invalid", "bob");
    let mut terminal = spawn(&fixture, &server, &alice, "accounts-removal", &["--login"])?;
    sign_in(&mut terminal, &server, &alice)?;
    open_accounts(&mut terminal)?;
    terminal.click("+ Add account")?;
    sign_in(&mut terminal, &server, &bob)?;
    terminal.focus_composer()?;
    terminal.paste("Unsent Bob removal draft")?;
    wait_draft(&mut terminal, "Unsent Bob removal draft")?;
    let alice_before = encrypted_session(&mut terminal, &fixture, "alice")?;
    let bob_before = encrypted_session(&mut terminal, &fixture, "bob")?;
    open_accounts(&mut terminal)?;
    terminal.click("Manage accounts")?;
    terminal.click(&alice.user)?;
    terminal.wait_text("Remove saved account?")?;
    terminal.send(b"\r")?; // Cancel is initially focused.
    terminal.wait_text("Done managing")?;
    terminal.require(
        server.snapshot().logouts.is_empty() &&
            fs::read(fixture.profile("alice").join("session.json"))? == alice_before,
        "initial Enter did not safely cancel inactive-account removal",
    )?;
    terminal.send(b"\x1b[3~")?;
    terminal.wait_text("Remove saved account?")?;
    terminal.send(b"\t\r")?;
    wait_text(&mut terminal, &server, &alice, "Done managing")?;
    terminal.require(
        server.snapshot().logouts == [alice.user.clone()] &&
            !server.tokens().contains(&server.token_for(&alice.user)) &&
            !fixture.profile("alice").join("session.json").exists(),
        "confirmed inactive removal did not revoke and remove its session",
    )?;
    terminal.require(
        !terminal.text().contains(&alice.user),
        "removed account remained visible in the picker",
    )?;
    retained_keys(&mut terminal, &fixture, "alice")?;
    let config = fs::read_to_string(fixture.config())?;
    terminal.require(
        !config.contains(&alice.user) && config.contains(&bob.user),
        "inactive removal did not preserve the other account's metadata",
    )?;
    let state = server.snapshot();
    terminal.require(
        state.account_deactivations.is_empty() &&
            state.server_accounts.contains(&alice.user) &&
            fs::read(fixture.profile("bob").join("session.json"))? == bob_before &&
            server.tokens().contains(&server.token_for(&bob.user)),
        "inactive removal altered a server account or another saved session",
    )?;
    terminal.click("Done managing")?;
    terminal.click("Back to chat")?;
    wait_draft(&mut terminal, "Unsent Bob removal draft")?;
    terminal.require(
        server.snapshot().logins.get(&bob.user) == Some(&1),
        "inactive removal reauthenticated the active account",
    )?;

    open_accounts(&mut terminal)?;
    terminal.click("Manage accounts")?;
    terminal.click(&bob.user)?;
    terminal.wait_text("Remove saved account?")?;
    terminal.send(b"\x1b")?;
    terminal.wait_text("Done managing")?;
    terminal.require(
        server.snapshot().logouts == [alice.user.clone()] &&
            fs::read(fixture.profile("bob").join("session.json"))? == bob_before,
        "Escape changed the current account while cancelling removal",
    )?;
    terminal.send(b"\x1b[3~")?;
    terminal.wait_text("Remove saved account?")?;
    terminal.click("Remove account")?;
    terminal.wait_text_for(Duration::from_secs(20), "Matrix ID")?;
    terminal.require(
        server.snapshot().logouts == [alice.user.clone(), bob.user.clone()] &&
            !server.tokens().contains(&server.token_for(&bob.user)) &&
            !fixture.profile("bob").join("session.json").exists(),
        "current-account removal did not revoke its worker session",
    )?;
    retained_keys(&mut terminal, &fixture, "bob")?;
    terminal.require(
        server.snapshot().account_deactivations.is_empty() &&
            server.snapshot().server_accounts ==
                BTreeSet::from([alice.user.clone(), bob.user.clone()]),
        "saved-account removal deleted a Matrix server account",
    )?;
    terminal.require(
        !fs::read_to_string(fixture.config())?.contains(&bob.user) &&
            server.snapshot().message_sends.is_empty(),
        "last-account removal retained metadata or sent a draft",
    )?;
    terminal.quit_cleanly()
}

#[test]
#[ignore = "existing-secret-store localhost fixture; invalid keys only, no replacement or reset"]
fn recovery_key_is_masked_retryable_skippable_and_never_replaces_secret_storage() -> Result<()> {
    let server = MatrixFixture::start(MatrixOptions { recovery: true, ..Default::default() })?;
    let fixture = Fixture::new()?;
    let carol = Credentials::new("@carol:example.invalid", "carol");
    let mut terminal = spawn(&fixture, &server, &carol, "account-recovery", &["--login"])?;
    let recovery =
        Zeroizing::new("invalid-recovery-synthetic-terminal-key-01234567890123456789".to_owned());
    terminal.register_secret(&recovery);
    prepare_sign_in(&mut terminal, &server, &carol)?;
    wait_text(&mut terminal, &server, &carol, "Skip for now")?;
    terminal.require(
        terminal.text().contains("Restore encrypted history"),
        "configured secret storage did not automatically open recovery",
    )?;
    let writes = server.snapshot().sensitive_writes.len();
    for _ in 0..2 {
        terminal.focus_field("Recovery key")?;
        terminal.paste(&recovery)?;
        terminal.wait("the recovery key is painted as a masked field", |screen| {
            screen.contents().contains("•••")
        })?;
        terminal.assert_masked()?;
        let before = server.snapshot().recovery_fetches;
        terminal.click("Restore")?;
        wait_counter(
            &mut terminal,
            "invalid recovery did not read the existing key metadata",
            || server.snapshot().recovery_fetches > before,
        )?;
        terminal.wait("invalid recovery remains retryable", |screen| {
            let text = screen.contents();
            text.contains("Could not restore encrypted history.") && text.contains("Recovery key")
        })?;
    }
    terminal.click("Skip for now")?;
    terminal.wait("Skip closes the recovery dialog", |screen| {
        !screen.contents().contains("Skip for now")
    })?;
    terminal.pump(Duration::from_millis(600))?;
    terminal.require(
        !terminal.text().contains("Skip for now"),
        "skipped recovery immediately reopened",
    )?;
    palette(&mut terminal, "Restore encrypted history")?;
    terminal.wait_text("Skip for now")?;
    terminal.click("Skip for now")?;
    terminal.wait("manual recovery closes after skipping", |screen| {
        !screen.contents().contains("Skip for now")
    })?;
    terminal.require(
        server.snapshot().sensitive_writes.len() == writes &&
            server.snapshot().message_sends.is_empty(),
        "failed recovery reset secret storage, changed backups, or sent a message",
    )?;
    encrypted_session(&mut terminal, &fixture, "carol")?;
    private_files(&mut terminal, &fixture, &server, &carol, &[&recovery])?;
    terminal.quit_cleanly()
}

#[test]
#[ignore = "real local vault encryption and process lock; synthetic Matrix/passphrase fixtures only"]
fn vault_setup_retry_restart_and_process_lock_preserve_private_credentials() -> Result<()> {
    let server = MatrixFixture::start(MatrixOptions::default())?;
    let fixture = Fixture::new()?;
    let alice = Credentials::new("@alice:example.invalid", "alice");
    let wrong = Zeroizing::new("synthetic-incorrect-storage-passphrase".to_owned());
    let confirmation = Zeroizing::new("synthetic-unmatched-confirmation".to_owned());
    let mut terminal = spawn(&fixture, &server, &alice, "vault-setup", &["--login"])?;
    terminal.register_secret(&wrong);
    terminal.register_secret(&confirmation);
    prepare_sign_in(&mut terminal, &server, &alice)?;
    terminal.wait_text_for(Duration::from_secs(20), "Protect this account")?;
    terminal.wait_text("Confirm passphrase")?;
    let profile = fixture.profile("alice");
    terminal.require(
        !profile.join("vault.json").exists() &&
            !profile.join("session.json").exists() &&
            !profile.join("sqlite").exists(),
        "credentials or SDK stores were created before secure-storage confirmation",
    )?;
    terminal.focus_field("Storage passphrase")?;
    terminal.paste(&alice.passphrase)?;
    terminal.focus_field("Confirm passphrase")?;
    terminal.paste(&confirmation)?;
    terminal.click("Create secure storage")?;
    terminal.wait_text("passphrases do not match")?;
    terminal.assert_masked()?;
    terminal.require(
        !profile.join("vault.json").exists() && server.snapshot().message_sends.is_empty(),
        "mismatched confirmation created a vault or sent a message",
    )?;
    terminal.send(b"\x01")?;
    terminal.paste(&alice.passphrase)?;
    terminal.click("Create secure storage")?;
    wait_connected(&mut terminal, &server, &alice)?;
    encrypted_session(&mut terminal, &fixture, "alice")?;
    private_files(&mut terminal, &fixture, &server, &alice, &[&wrong, &confirmation])?;
    let vault_before = fs::read(profile.join("vault.json"))?;
    let vault: serde_json::Value = serde_json::from_slice(&vault_before)?;
    terminal.require(
        vault["provider"] == "passphrase" &&
            vault.get("wrapped_key").is_some_and(serde_json::Value::is_object),
        "passphrase setup did not save a wrapped account key",
    )?;
    let logins = server.snapshot().logins;
    terminal.quit_cleanly()?;
    drop(terminal);

    let config = fs::read_to_string(fixture.config())?;
    let changed = config.replace("provider = \"passphrase\"", "provider = \"keyring\"");
    if config == changed {
        anyhow::bail!("fixture did not change its configured provider for the restart check");
    }
    fs::write(fixture.config(), changed)?;
    let mut terminal = spawn(&fixture, &server, &alice, "vault-restart", &[])?;
    terminal.register_secret(&wrong);
    wait_unlock_prompt(&mut terminal)?;
    terminal.require(
        !terminal.text().contains("Confirm passphrase") &&
            !terminal.text().contains("Try keychain again"),
        "the saved vault did not determine its existing unlock provider",
    )?;
    terminal.focus_field("Storage passphrase")?;
    terminal.paste(&wrong)?;
    terminal.click("Unlock")?;
    terminal.wait_text_for(Duration::from_secs(20), "Check the passphrase")?;
    terminal.assert_masked()?;
    terminal.require(
        server.snapshot().logins == logins && fs::read(profile.join("vault.json"))? == vault_before,
        "wrong-passphrase retry reauthenticated or replaced secure storage",
    )?;
    terminal.send(b"\x1b")?;
    terminal.wait_for(
        Duration::from_secs(15),
        "cancelling unlock restores the account picker and removes the secret field",
        |screen| {
            let text = screen.contents();
            text.contains("Your accounts") &&
                text.contains(&alice.user) &&
                !text.contains("Storage passphrase")
        },
    )?;
    terminal.require(
        !terminal.text().contains("Storage passphrase"),
        "cancelling unlock retained a visible secret field",
    )?;
    terminal.click(&alice.user)?;
    wait_unlock_prompt(&mut terminal)?;
    terminal.focus_field("Storage passphrase")?;
    terminal.paste(&alice.passphrase)?;
    terminal.click("Unlock")?;
    wait_connected(&mut terminal, &server, &alice)?;
    terminal.require(
        server.snapshot().logins == logins,
        "saved-session restore performed another Matrix password login",
    )?;
    terminal.focus_composer()?;
    terminal.paste("Vault lock keeps this draft")?;
    wait_draft(&mut terminal, "Vault lock keeps this draft")?;
    let session_before = fs::read(profile.join("session.json"))?;
    let mut secondary = spawn(&fixture, &server, &alice, "vault-second-process", &[])?;
    wait_unlock_prompt(&mut secondary)?;
    secondary.focus_field("Storage passphrase")?;
    secondary.paste(&alice.passphrase)?;
    secondary.click("Unlock")?;
    secondary.wait_text_for(Duration::from_secs(20), "account is busy")?;
    secondary.require(
        fs::read(profile.join("vault.json"))? == vault_before &&
            fs::read(profile.join("session.json"))? == session_before,
        "another process changed the active profile's protected credentials",
    )?;
    secondary.quit_cleanly()?;
    drop(secondary);
    wait_draft(&mut terminal, "Vault lock keeps this draft")?;
    terminal.require(
        server.snapshot().logins == logins && server.snapshot().message_sends.is_empty(),
        "local unlock interactions reauthenticated or sent an unsent draft",
    )?;
    private_files(&mut terminal, &fixture, &server, &alice, &[&wrong, &confirmation])?;
    terminal.quit_cleanly()
}
