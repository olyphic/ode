#!/usr/bin/env python3
"""Exercise masked local-vault setup, retry, cancellation and process locking in a disposable PTY.

Only localhost synthetic Matrix accounts and temporary profile directories are used.
No OS keychain is read or written: the fixture explicitly selects the passphrase provider.
Usage: python3 scripts/smoke-secrets.py [target/debug/ode]
"""
import argparse
import importlib.util
import json
from pathlib import Path
import secrets
import sys
import tempfile
import termios
import time

SPEC = importlib.util.spec_from_file_location("ode_secrets_login", Path(__file__).with_name("smoke-login.py"))
login = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(login)


def start(executable, root, password, explicit=False):
    terminal = login.pty_support.DemoPty(executable, columns=100, rows=36,
        arguments=(["--login"] if explicit else []) + ["-C", str(root / "config")])
    return terminal, login.LoginSmoke(terminal, password, auto_unlock=False)


def quit_cleanly(terminal, check):
    terminal.send(b"\x11")
    deadline = time.monotonic() + 8
    while terminal.process.poll() is None and time.monotonic() < deadline:
        terminal.read(0.05)
    terminal.read(0.1)
    check.masked()
    if terminal.process.poll() != 0 or termios.tcgetattr(terminal.slave) != terminal.before:
        raise AssertionError("secure-storage prompt did not exit cleanly and restore the terminal")
    if (login.pty_support.LEAVE_ALT not in terminal.output or
            terminal.output.rfind(login.pty_support.LEAVE_ALT) < terminal.output.rfind(login.pty_support.ENTER_ALT)):
        raise AssertionError("secure-storage prompt did not leave the alternate screen")


def submit_unlock(check, value):
    check.field("Storage passphrase", value, replace=False)
    check.click_last("Unlock")


def smoke(executable):
    password = secrets.token_urlsafe(20)
    wrong = "synthetic-incorrect-storage-passphrase"
    confirmation = "synthetic-unmatched-confirmation"
    terminal = secondary = None
    fixture = login.MockMatrix()
    try:
        with tempfile.TemporaryDirectory(prefix="ode-vault-smoke-") as temporary:
            root = Path(temporary)
            login.isolate_directories(root)
            terminal, check = start(executable, root, password, explicit=True)
            check.wait("Matrix ID")
            check.field("Matrix ID", "@alice:example.invalid")
            check.connection_settings()
            check.field("Homeserver", fixture.url)
            check.account_name("alice")
            check.click_last("Continue")
            check.password_step()
            check.field("Password", password, replace=False)
            check.click_last("Sign in")
            check.wait("Protect this account", timeout=20)
            check.wait("Confirm passphrase")
            profile = root / "data" / "profiles" / "alice"
            if any((profile / name).exists() for name in ("vault.json", "session.json", "sqlite")):
                raise AssertionError("local credentials or SDK stores were created before storage consent")
            check.field("Storage passphrase", check.storage_passphrase, replace=False)
            check.field("Confirm passphrase", confirmation, replace=False)
            check.click_last("Create secure storage")
            check.wait("passphrases do not match")
            if (profile / "vault.json").exists() or fixture.message_sends:
                raise AssertionError("mismatched confirmation created a vault or sent a message")
            if confirmation.encode() in terminal.output:
                raise AssertionError("confirmation passphrase was emitted without masking")
            print("PASS: masked storage setup requires matching confirmation before saving credentials or opening SDK stores")

            # Masked fields use Ctrl+A to select everything; native Input's Ctrl+K is not used.
            terminal.send(b"\x01")
            terminal.paste(check.storage_passphrase)
            check.click_last("Create secure storage")
            check.wait("Local conversation for alice", timeout=35)
            login.assert_encrypted_sessions(root, password, check.storage_passphrase, fixture.tokens)
            vault = json.loads((profile / "vault.json").read_text())
            if vault.get("provider") != "passphrase" or not vault.get("wrapped_key"):
                raise AssertionError("explicit passphrase setup did not save a wrapped account key")
            before_vault = (profile / "vault.json").read_bytes()
            before_logins = dict(fixture.logins)
            print("PASS: authenticated sign-in saves encrypted sessions and a passphrase-wrapped account key without plaintext credentials")
            quit_cleanly(terminal, check)
            terminal.close()
            terminal = None

            # An existing passphrase vault is authoritative even if the config reverts to its default.
            config = root / "config" / "ode" / "config.toml"
            source = config.read_text()
            changed = source.replace('provider = "passphrase"', 'provider = "keyring"')
            if changed == source:
                raise AssertionError("fixture could not change the configured provider for the restart check")
            config.write_text(changed)
            terminal, check = start(executable, root, password)
            check.wait("Unlock account", timeout=20)
            if "Confirm passphrase" in terminal.screen.text() or "Try keychain again" in terminal.screen.text():
                raise AssertionError("restoring a passphrase vault offered a new setup or the OS keychain")
            submit_unlock(check, wrong)
            check.wait("Check the passphrase", timeout=20)
            if wrong.encode() in terminal.output:
                raise AssertionError("incorrect passphrase was emitted without masking")
            if fixture.logins != before_logins or (profile / "vault.json").read_bytes() != before_vault:
                raise AssertionError("wrong-passphrase retry reauthenticated or replaced secure storage")
            terminal.send(b"\x1b")
            check.wait("Your accounts")
            if "Storage passphrase" in terminal.screen.text():
                raise AssertionError("cancelling unlock left a secret field visible")
            terminal.click("@alice:example.invalid")
            check.wait("Unlock account")
            submit_unlock(check, check.storage_passphrase)
            check.wait("Local conversation for alice", timeout=35)
            if fixture.logins != before_logins:
                raise AssertionError("saved-session restore performed another password login")
            print("PASS: restart follows the stored provider, retries a wrong passphrase, cancels safely, and restores without another login")

            terminal.send(b"\x0a")  # Ctrl+J: focus composer.
            terminal.paste("Vault lock keeps this draft")
            before_session = (profile / "session.json").read_bytes()
            secondary, second_check = start(executable, root, password)
            second_check.wait("Unlock account", timeout=20)
            submit_unlock(second_check, second_check.storage_passphrase)
            second_check.wait("already open", timeout=20)
            if (profile / "vault.json").read_bytes() != before_vault or (profile / "session.json").read_bytes() != before_session:
                raise AssertionError("a second process changed a locked profile's credentials")
            quit_cleanly(secondary, second_check)
            secondary.close()
            secondary = None
            check.wait("Vault lock keeps this draft")
            if fixture.message_sends or fixture.logins != before_logins:
                raise AssertionError("unlock interactions sent a message or repeated password authentication")
            login.assert_encrypted_sessions(root, password, check.storage_passphrase, fixture.tokens)
            quit_cleanly(terminal, check)
            print("PASS: a second process cannot open or overwrite the active account; draft and terminal state remain intact")
    except (OSError, AssertionError, ValueError) as error:
        message = str(error)
        for secret in (password, "Synthetic-local-vault-" + password, wrong, confirmation):
            message = message.replace(secret, "[redacted]")
        print("FAIL: " + message, file=sys.stderr)
        return 1
    finally:
        if secondary is not None:
            secondary.close()
        if terminal is not None:
            terminal.close()
        fixture.close()
    return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", nargs="?", type=Path,
                        default=Path(__file__).resolve().parent.parent / "target/debug/ode")
    args = parser.parse_args()
    return smoke(args.executable.resolve())


if __name__ == "__main__":
    raise SystemExit(main())
