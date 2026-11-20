#!/usr/bin/env python3
"""Check XDG/native config discovery and account writes with isolated localhost sign-in."""
import argparse
import importlib.util
import json
from pathlib import Path
import secrets
import sys
import tempfile
import termios
import time

SPEC = importlib.util.spec_from_file_location("ode_config_login", Path(__file__).with_name("smoke-login.py"))
login = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(login)


def quit_cleanly(terminal, check):
    terminal.send(b"\x11")
    deadline = time.monotonic() + 6
    while terminal.process.poll() is None and time.monotonic() < deadline:
        terminal.read(0.05)
    terminal.read(0.1)
    check.masked()
    if terminal.process.poll() != 0 or termios.tcgetattr(terminal.slave) != terminal.before:
        raise AssertionError("configuration discovery did not exit cleanly and restore the terminal")


def scenario(executable, root, layered):
    password = secrets.token_urlsafe(20)
    fixture = login.MockMatrix()
    terminal = None
    try:
        home, xdg = root / "home", root / "xdg"
        native = home / "Library" / "Application Support" / "ode" / "config.toml"
        config = xdg / "ode" / "config.toml"
        config.parent.mkdir(parents=True)
        home.mkdir()
        source = "# shared configuration\n" + ("" if not layered else
            '[profiles.alice]\nuser_id = "@alice:example.invalid"\nurl = "http://127.0.0.1:9"\n')
        source += '\n[settings.security]\nprovider = "passphrase"\n\n[dirs]\n' + "".join(
            name + " = " + json.dumps(str(root / name)) + "\n" for name in ("data", "cache", "logs"))
        config.write_text(source)
        included = None
        if layered:
            native.parent.mkdir(parents=True)
            native.write_text('# machine-specific settings\ninclude = ["local.toml"]\n')
            included = native.with_name("local.toml")
            included.write_text('[profiles.alice]\nurl = ' + json.dumps(fixture.url) + '\n')
            include_before = included.read_bytes()
        env = {"HOME": str(home), "XDG_CONFIG_HOME": str(xdg),
               "XDG_DATA_HOME": str(root / "xdg-data"), "XDG_CACHE_HOME": str(root / "xdg-cache")}
        terminal = login.pty_support.DemoPty(executable, columns=120, rows=40,
            arguments=["--login"], extra_env=env)
        check = login.LoginSmoke(terminal, password)
        if layered:
            check.wait("› @alice:example.invalid")
            terminal.send(b"\r")
        else:
            check.wait("Matrix ID")
            check.field("Matrix ID", "@alice:example.invalid")
            check.connection_settings()
            check.field("Homeserver", fixture.url)
            check.account_name("alice")
            check.click_last("Continue")
        check.password_step()
        check.field("Password", password, replace=False)
        check.click_last("Sign in")
        check.wait("Local conversation for alice", timeout=30)
        if layered:
            if config.read_text() != source or included.read_bytes() != include_before:
                raise AssertionError("account save changed the shared or included configuration")
            if "# machine-specific settings" not in native.read_text() or "@alice:example.invalid" not in native.read_text():
                raise AssertionError("account save did not preserve and update the native override")
            print("PASS: native override and its relative include control sign-in; account save preserves shared config and includes")
        else:
            if native.exists() or "@alice:example.invalid" not in config.read_text():
                raise AssertionError("XDG-only sign-in did not keep its existing config location")
            print("PASS: default discovery signs in through XDG config without -C or creating a native override")
        before = dict(fixture.logins)
        quit_cleanly(terminal, check)
        terminal.close()
        terminal = login.pty_support.DemoPty(executable, columns=120, rows=40,
            arguments=[], extra_env=env)
        check = login.LoginSmoke(terminal, password)
        check.wait("Local conversation for alice", timeout=30)
        if fixture.logins != before:
            raise AssertionError("restart lost the discovered account's saved session")
        if layered and (config.read_text() != source or included.read_bytes() != include_before):
            raise AssertionError("restart changed lower configuration layers")
        quit_cleanly(terminal, check)
        print("PASS: discovered account restores its session after restart without another password login")
    except (OSError, AssertionError) as error:
        raise AssertionError(str(error).replace(password, "[redacted]")) from None
    finally:
        if terminal is not None:
            terminal.close()
        fixture.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", nargs="?", type=Path,
        default=Path(__file__).resolve().parent.parent / "target/debug/ode")
    args = parser.parse_args()
    if sys.platform not in ("darwin", "linux"):
        print("SKIP: isolated HOME discovery PTY requires Linux or macOS")
        return 0
    try:
        with tempfile.TemporaryDirectory(prefix="ode-config-layers-") as temporary:
            root = Path(temporary)
            scenario(args.executable.resolve(), root / "xdg-only", False)
            if sys.platform == "darwin":
                scenario(args.executable.resolve(), root / "layered", True)
    except (OSError, AssertionError) as error:
        print("FAIL: " + str(error), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
