#!/usr/bin/env python3
"""Check native sign-in validation and password masking in an isolated Unix PTY.

Usage: python3 scripts/smoke-login.py [target/debug/ode]
This uses temporary directories and synthetic input. With --accounts it also
signs in to a local fake homeserver; it never contacts a real Matrix server.
"""

import argparse
import importlib.util
import json
import struct
import zlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import threading
from urllib.parse import urlsplit, parse_qs, unquote
from pathlib import Path
import secrets
import sys
import tempfile
import termios
import time
import fcntl
import os

SPEC = importlib.util.spec_from_file_location("opentui_smoke", Path(__file__).with_name("smoke-opentui.py"))
pty_support = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(pty_support)


class LoginSmoke:
    def __init__(self, terminal, password, auto_unlock=True):
        self.terminal = terminal
        self.password = password
        self.storage_passphrase = "Synthetic-local-vault-" + password
        self.auto_unlock = auto_unlock
        self.storage_prompts = 0

    def masked(self):
        screen = self.terminal.screen.text()
        for secret in (self.password, self.storage_passphrase):
            if secret in screen or secret.encode() in self.terminal.output:
                raise AssertionError("a password or storage passphrase was emitted without masking")

    def wait(self, text, timeout=8):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            self.terminal.read(0.05)
            self.masked()
            if self.auto_unlock and self.handle_storage_prompt():
                continue
            if text in self.terminal.screen.text():
                return
            if self.terminal.process.poll() is not None:
                break
        raise AssertionError("timed out waiting for " + repr(text) + "\n"
                             + self.terminal.screen.text().replace(self.storage_passphrase, "[redacted]")
                             .replace(self.password, "[redacted]"))

    def handle_storage_prompt(self):
        """Only synthetic passphrase fixtures may be unlocked automatically; never use the OS keychain."""
        screen = self.terminal.screen.text()
        if "Try keychain again" in screen:
            raise AssertionError("isolated fixture unexpectedly attempted the OS keychain")
        creating = "Protect this account" in screen and "Create secure storage" in screen
        unlocking = "Unlock account" in screen and "Unlocking" not in screen
        if not creating and not unlocking:
            return False
        if any(fragment in screen for fragment in ("Check the passphrase", "already open in another", "invalid or damaged")):
            raise AssertionError("synthetic storage unlock was rejected\n" + screen)
        self.field("Storage passphrase", self.storage_passphrase, replace=False)
        if creating:
            self.field("Confirm passphrase", self.storage_passphrase, replace=False)
        self.click_last("Create secure storage" if creating else "Unlock")
        self.storage_prompts += 1
        return True

    def field(self, label, value, replace=True):
        matches = []
        exact = []
        for y, row in enumerate(self.terminal.screen.cells):
            text = "".join(row)
            index = text.find(label)
            if index >= 0:
                position = (pty_support.width(text[:index]), y)
                matches.append(position)
                if text[index:].strip(" │─╭╮╰╯┌┐└┘┏┓┗┛━┃") == label:
                    exact.append(position)
        if not matches:
            raise AssertionError(f"field label {label!r} was not visible")
        x, y = (exact or matches)[-1]
        # A field title may be above its border or embedded in the border itself.
        target_y = y + 1
        following = "".join(self.terminal.screen.cells[target_y])
        if any(corner in following for corner in ("╭", "┌", "┏")):
            target_y += 1
        self.terminal.send(f"\x1b[<0;{x + 2};{target_y + 1}M\x1b[<0;{x + 2};{target_y + 1}m".encode())
        self.terminal.read()
        if replace:
            # Native Input follows terminal editing: Ctrl+A goes home; Ctrl+K clears to end.
            self.terminal.send(b"\x01\x0b")
        self.terminal.paste(value)
        self.masked()

    def click_last(self, label, padding=False):
        self.before_submit = set(self.terminal.screen.text().splitlines())
        matches = []
        bounded = []
        for y, row in enumerate(self.terminal.screen.cells):
            text = "".join(row)
            index = text.find(label)
            if index >= 0:
                point = (pty_support.width(text[:index]), y)
                matches.append(point)
                rows = self.terminal.screen.cells
                if (y > 0 and y + 1 < len(rows)
                        and any(corner in "".join(rows[y - 1]) for corner in ("╭", "┌", "┏"))
                        and any(corner in "".join(rows[y + 1]) for corner in ("╰", "└", "┗"))):
                    bounded.append(point)
        if not matches:
            raise AssertionError(f"button {label!r} was not visible")
        x, y = (bounded or matches)[-1]
        if padding:
            x = max(0, x - 2)
        self.terminal.send(f"\x1b[<0;{x + 1};{y + 1}M\x1b[<0;{x + 1};{y + 1}m".encode())
        self.terminal.read(0.2)
        self.masked()

    def connection_settings(self):
        if "Homeserver" not in self.terminal.screen.text():
            self.click_last("Connection settings")

    def account_name(self, value):
        if "Account name" not in self.terminal.screen.text():
            self.connection_settings()
        self.field("Account name", value)

    def password_step(self):
        self.wait("Password")
        text = self.terminal.screen.text()
        if "Enter your password, or choose browser sign-in." in text:
            raise AssertionError("one Continue activation also submitted the empty password")
        if any(label in text for label in ("Homeserver", "Connection settings", "Matrix ID")):
            raise AssertionError("password step still shows editable identity/settings controls")
        if "SSO" in text or "OAuth" in text:
            raise AssertionError("technical browser methods are visible before disclosure")

    def wait_error(self, fragments):
        deadline = time.monotonic() + 3
        while time.monotonic() < deadline:
            self.terminal.read(0.05)
            self.masked()
            changed = "\n".join(line for line in self.terminal.screen.text().splitlines()
                                if line not in self.before_submit).lower()
            if any(fragment.lower() in changed for fragment in fragments):
                return
        raise AssertionError("native form did not show the expected validation error\n"
                             + self.terminal.screen.text().replace(self.password, "[redacted]"))



def isolate_directories(root):
    # Global directory overrides only; native UI still creates all account metadata.
    config_dir = root / "config" / "ode"
    config_dir.mkdir(parents=True)
    config = config_dir / "config.toml"
    config.write_text('[settings.security]\nprovider = "passphrase"\n\n[dirs]\n' + "".join(
        key + " = " + json.dumps(str(root / key)) + "\n"
        for key in ("data", "cache", "logs")))
    return config



def assert_encrypted_sessions(root, password, storage_passphrase, tokens):
    sessions = list(root.rglob("session.json"))
    if not sessions:
        raise AssertionError("no encrypted fixture session was saved")
    for path in sessions:
        value = json.loads(path.read_text())
        if value.get("format") != "ode-session" or "sealed" not in value or "access_token" in value:
            raise AssertionError("saved session is not an encrypted session envelope")
    needles = [password.encode(), storage_passphrase.encode(), *[token.encode() for token in tokens]]
    for path in root.rglob("*"):
        if path.is_file() and path.name != ".ode-profile.lock":
            contents = path.read_bytes()
            if any(needle and needle in contents for needle in needles):
                raise AssertionError("a credential was stored in plaintext inside the isolated profile")


def smoke(executable):
    password = secrets.token_urlsafe(20)
    terminal = None
    try:
        with tempfile.TemporaryDirectory(prefix="ode-login-smoke-") as temp:
            root = Path(temp)
            config = isolate_directories(root)
            original_config = config.read_bytes()
            terminal = pty_support.DemoPty(
                executable, columns=120, rows=40,
                arguments=["--login", "-C", str(root / "config")],
                extra_env={"XDG_CONFIG_HOME": str(root / "config"),
                           "XDG_CACHE_HOME": str(root / "cache"),
                           "XDG_DATA_HOME": str(root / "data"),
                           "XDG_STATE_HOME": str(root / "state")},
            )
            check = LoginSmoke(terminal, password)
            check.wait("Matrix ID")
            check.field("Matrix ID", "local-username")
            check.click_last("Continue")
            check.wait_error(("full Matrix ID", "start with @", "@user:server", "@user:example", "invalid Matrix"))
            print("PASS: local-only username is rejected inside the form")

            check.field("Matrix ID", "@smoke:example.invalid")
            check.connection_settings()
            check.account_name("smoke")
            check.field("Homeserver", "ftp://example.invalid")
            check.click_last("Continue")
            check.wait_error(("http or https", "http:// or https://", "invalid server", "invalid homeserver", "must use HTTP"))
            print("PASS: invalid homeserver URL is rejected inside the form")

            check.field("Homeserver", "http://127.0.0.1:9")
            check.click_last("Continue", padding=True)
            check.password_step()
            print("PASS: Continue padding advances once to a focused password step")
            check.field("Password", password, replace=False)
            print("PASS: pasted password stays masked")

            # Tab and Shift+Tab stay responsive after a rejected submission.
            terminal.send(b"\t\x1b[Z")
            terminal.read(0.2)
            check.masked()
            if not any(mark * 3 in terminal.screen.text() for mark in ("•", "●", "*")):
                raise AssertionError("password mask was not visible after keyboard navigation")
            if config.read_bytes() != original_config or any(root.rglob("session.json")):
                raise AssertionError("rejected sign-in unexpectedly saved a profile or session")
            print("PASS: Tab navigation preserves masking and rejected forms save no account")

            terminal.send(b"\x11")  # Ctrl+Q
            deadline = time.monotonic() + 6
            while terminal.process.poll() is None and time.monotonic() < deadline:
                terminal.read(0.05)
            terminal.read(0.1)
            check.masked()
            if terminal.process.poll() != 0:
                raise AssertionError(f"Ctrl+Q exit code: {terminal.process.poll()}")
            if (pty_support.ENTER_ALT not in terminal.output
                    or pty_support.LEAVE_ALT not in terminal.output
                    or terminal.output.rfind(pty_support.LEAVE_ALT) < terminal.output.rfind(pty_support.ENTER_ALT)):
                raise AssertionError("sign-in did not restore the alternate screen")
            if termios.tcgetattr(terminal.slave) != terminal.before:
                raise AssertionError("sign-in did not restore terminal termios")
            if any(fcntl.fcntl(fd, fcntl.F_GETFL) & os.O_NONBLOCK for fd in (terminal.slave, terminal.input)):
                raise AssertionError("sign-in did not restore terminal file flags")
            print("PASS: Ctrl+Q restores the terminal from native sign-in")
    except (OSError, AssertionError) as error:
        # Never include synthetic password text in diagnostic output, even if masking regresses.
        print("FAIL: " + str(error).replace(password, "[redacted]"), file=sys.stderr)
        return 1
    finally:
        if terminal is not None:
            terminal.close()
    return 0




def smoke_onboarding(executable, from_demo=False):
    terminal = None
    try:
        with tempfile.TemporaryDirectory(prefix="ode-onboarding-smoke-") as temp:
            arguments = ["-C", str(Path(temp) / "config")]
            if from_demo:
                arguments.insert(0, "--demo")
            terminal = pty_support.DemoPty(executable, columns=120, rows=40,
                arguments=arguments)
            if from_demo:
                terminal.wait_text("OFFLINE DEMO")
                terminal.wait_text("Sign in / Accounts")
                terminal.click("Sign in / Accounts")
            terminal.wait_text("Matrix ID")
            terminal.send(b"\x11")
            deadline = time.monotonic() + 6
            while terminal.process.poll() is None and time.monotonic() < deadline:
                terminal.read(0.05)
            terminal.read(0.1)
            if terminal.process.poll() != 0 or termios.tcgetattr(terminal.slave) != terminal.before:
                raise AssertionError("first-launch onboarding did not quit cleanly")
            print("PASS: demo Sign in / Accounts opens native setup" if from_demo
                  else "PASS: ordinary first launch opens native setup without a config file")
    except (OSError, AssertionError) as error:
        print("FAIL: " + str(error), file=sys.stderr)
        return 1
    finally:
        if terminal is not None: terminal.close()
    return 0



def smoke_returning_account(executable):
    terminal = None
    try:
        with tempfile.TemporaryDirectory(prefix="ode-returning-smoke-") as temp:
            root = Path(temp)
            config = isolate_directories(root)
            with config.open("a") as output:
                output.write('\n[profiles.returning]\nuser_id = "@returning:example.invalid"\nurl = "http://127.0.0.1:9"\n')
            terminal = pty_support.DemoPty(executable, columns=120, rows=40,
                arguments=["--login", "-C", str(root / "config")])
            terminal.wait_text("@returning:example.invalid")
            terminal.click("@returning:example.invalid")
            check = LoginSmoke(terminal, "not-a-secret-never-entered")
            check.password_step()
            if "@returning:example.invalid" not in terminal.screen.text():
                raise AssertionError("returning-account summary was not visible")
            terminal.send(b"\x11")
            deadline = time.monotonic() + 6
            while terminal.process.poll() is None and time.monotonic() < deadline:
                terminal.read(0.05)
            terminal.read(0.1)
            if terminal.process.poll() != 0 or termios.tcgetattr(terminal.slave) != terminal.before:
                raise AssertionError("returning-account screen did not quit cleanly")
            print("PASS: returning account opens its summary and password without editable connection fields")
    except (OSError, AssertionError) as error:
        print("FAIL: " + str(error), file=sys.stderr)
        return 1
    finally:
        if terminal is not None: terminal.close()
    return 0


def fixture_png(width=32, height=16):
    """A small opaque two-color PNG, built without a third-party image dependency."""
    def chunk(kind, data):
        return struct.pack("!I", len(data)) + kind + data + struct.pack("!I", zlib.crc32(kind + data))
    scanlines = b"".join(b"\0" + bytes((240, 40, 20, 255) if y < height // 2 else (20, 100, 240, 255)) * width
                         for y in range(height))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack("!IIBBBBB", width, height, 8, 6, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(scanlines)) + chunk(b"IEND", b""))


class MockMatrix:
    """Small local Matrix fixture: synthetic accounts and one unencrypted room each."""

    def __init__(self, recovery=False, images=False, extra_messages=None, media=None,
                 upload_limit=128 * 1024 * 1024, reject_uploads=False, echo_sent_messages=False):
        self.recovery = recovery
        self.images = images
        self.image_requests = []
        self.image_paths = []
        self.image_bytes = fixture_png() if images else b""
        self.original_image_bytes = fixture_png(1600, 1200) if images else b""
        self.original_image_requests = []
        self.extra_messages = extra_messages or []
        self.media = media or {}  # media ID -> (content type, bytes), for standalone fixtures.
        self.media_requests = {key: [] for key in self.media}
        self.upload_limit = upload_limit
        self.reject_uploads = reject_uploads
        self.media_configs = []
        self.uploads = []
        self.message_sends = []
        self.message_contents = []
        self.echo_sent_messages = echo_sent_messages
        self.upload_gate = None
        self.upload_read_delay = 0.0
        self.upload_read_chunk = 16 * 1024
        self.upload_reads = []
        self.message_gate = None
        self.message_requests = []
        self.media_transactions = []
        self.sensitive_writes = []
        self.recovery_fetches = 0
        self.tokens = {}
        self.logins = {}
        self.logouts = []
        self.server_accounts = set()
        self.account_deactivations = []
        self.sequence = 0
        fixture = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass  # HTTP requests can contain credentials; never print them.

            def do_GET(self): self.respond()
            def do_POST(self): self.respond()
            def do_PUT(self): self.respond()
            def do_DELETE(self): self.respond()

            def respond(self):
                path = urlsplit(self.path).path
                query = parse_qs(urlsplit(self.path).query)
                if fixture.images and ("media" in path or "fixture.png" in path):
                    fixture.image_paths.append(path)
                length = int(self.headers.get("Content-Length", "0"))
                if length and path.endswith("/upload") and "/media/" in path and fixture.upload_read_delay:
                    progress = {"total": length, "received": 0, "done": False}
                    fixture.upload_reads.append(progress)
                    chunks = []
                    self.connection.settimeout(20)
                    while progress["received"] < length:
                        try:
                            chunk = self.rfile.read(min(fixture.upload_read_chunk, length - progress["received"]))
                        except (TimeoutError, ConnectionError):
                            return
                        if not chunk:
                            return
                        chunks.append(chunk)
                        progress["received"] += len(chunk)
                        time.sleep(fixture.upload_read_delay)
                    progress["done"] = True
                    body = b"".join(chunks)
                else:
                    body = self.rfile.read(length) if length else b"{}"
                try: payload = json.loads(body)
                except ValueError: payload = {}
                token = self.headers.get("Authorization", "").removeprefix("Bearer ")
                user = fixture.tokens.get(token, "@alice:example.invalid")
                status, result = 200, {}
                image_reply = None
                media_type = "image/png"
                if self.command != "GET" and any(part in path for part in (
                        "/account_data/m.secret_storage.", "/room_keys/version", "/keys/device_signing/upload")):
                    fixture.sensitive_writes.append((self.command, path))
                if "/media/download/" in path and path.endswith("/fixture-image"):
                    fixture.image_requests.append(token in fixture.tokens)
                    # First load fails; a visible Retry image action must really fetch again.
                    image_reply = b"not a PNG" if len(fixture.image_requests) == 1 else fixture.image_bytes
                elif "/media/download/" in path and path.endswith("/fixture-original"):
                    fixture.original_image_requests.append(token in fixture.tokens)
                    image_reply = fixture.original_image_bytes
                elif "/media/download/" in path and path.rsplit("/", 1)[-1] in fixture.media:
                    media_id = path.rsplit("/", 1)[-1]
                    fixture.media_requests[media_id].append(token in fixture.tokens)
                    media_type, image_reply = fixture.media[media_id]
                elif path.endswith("/config") and "/media/" in path:
                    fixture.media_configs.append((path, token in fixture.tokens))
                    result = {"m.upload.size": fixture.upload_limit}
                elif path.endswith("/upload") and "/media/" in path:
                    rejected = fixture.reject_uploads
                    attempt = {"authorized": token in fixture.tokens, "size": length,
                               "filename": query.get("filename", [None])[0], "rejected": rejected}
                    fixture.uploads.append(attempt)
                    attempt_index = len(fixture.uploads)
                    gate = fixture.upload_gate
                    if gate is not None:
                        gate.wait(timeout=15)
                    if rejected:
                        status, result = 413, {"errcode": "M_TOO_LARGE", "error": "Synthetic attachment too large."}
                    else:
                        media_id = "fixture-upload-" + str(attempt_index)
                        fixture.media[media_id] = (self.headers.get("Content-Type", "application/octet-stream"), body)
                        fixture.media_requests[media_id] = []
                        result = {"content_uri": "mxc://example.invalid/" + media_id}
                elif "/send/m.room.message/" in path and self.command == "PUT":
                    fixture.message_requests.append({"authorized": token in fixture.tokens, "body": payload.get("body")})
                    message_gate = fixture.message_gate
                    if message_gate is not None:
                        message_gate.wait(timeout=15)
                    fixture.message_sends.append(token in fixture.tokens)
                    event_id = "$fixture-sent-" + str(len(fixture.message_sends))
                    fixture.message_contents.append({"sender": user, "content": payload,
                        "event_id": event_id, "transaction_id": unquote(path.rsplit("/", 1)[-1]),
                        "timestamp": int(time.time() * 1000)})
                    result = {"event_id": event_id}
                elif path.endswith("/versions"):
                    result = {"versions": ["v1.11"], "unstable_features": {}}
                elif path.endswith("/login") and self.command == "POST":
                    user = payload.get("identifier", {}).get("user", "@alice:example.invalid")
                    token = "fixture-" + user
                    fixture.tokens[token] = user
                    fixture.server_accounts.add(user)
                    fixture.logins[user] = fixture.logins.get(user, 0) + 1
                    result = {"user_id": user, "device_id": "SMOKEDEVICE", "access_token": token}
                elif path.endswith("/login"):
                    result = {"flows": [{"type": "m.login.password"}]}
                elif path.endswith("/account/deactivate"):
                    fixture.account_deactivations.append(user)
                    fixture.server_accounts.discard(user)
                elif path.endswith("/logout") and self.command == "POST":
                    fixture.logouts.append(user)
                    fixture.tokens.pop(token, None)
                elif path.endswith("/account/whoami"):
                    if token in fixture.tokens:
                        result = {"user_id": user, "device_id": "SMOKEDEVICE"}
                    else:
                        status, result = 401, {"errcode": "M_UNKNOWN_TOKEN", "error": "Synthetic session revoked"}
                elif path.endswith("/capabilities"):
                    result = {"capabilities": {}}
                elif path.endswith("/sync"):
                    if query.get("since"): time.sleep(0.2)
                    fixture.sequence += 1
                    name = user[1:].split(":", 1)[0]
                    room = "!" + name + ":example.invalid"
                    def event(kind, content, key=None):
                        item = {"type": kind, "content": content, "sender": user,
                                "event_id": "$" + name + "-" + kind, "origin_server_ts": 1_700_000_000_000}
                        if key is not None: item["state_key"] = key
                        return item
                    state = [event("m.room.create", {"creator": user, "room_version": "10"}, ""),
                             event("m.room.name", {"name": "Mock " + name.title()}, ""),
                             event("m.room.member", {"membership": "join", "displayname": name.title()}, user)]
                    timeline = [event("m.room.message", {"msgtype": "m.text", "body": "Local conversation for " + name})]
                    if fixture.images:
                        image_event = event("m.room.message", {"msgtype": "m.image", "body": "fixture-preview.png",
                            "url": "mxc://example.invalid/fixture-original",
                            "info": {"w": 1600, "h": 1200, "mimetype": "image/png", "size": len(fixture.original_image_bytes),
                                "thumbnail_url": "mxc://example.invalid/fixture-image",
                                "thumbnail_info": {"w": 32, "h": 16, "mimetype": "image/png", "size": len(fixture.image_bytes)}}})
                        image_event["event_id"] = "$" + name + "-image"
                        timeline.append(image_event)
                    for index, content in enumerate(fixture.extra_messages):
                        extra = event("m.room.message", content)
                        extra["event_id"] = "$" + name + "-extra-" + str(index)
                        timeline.append(extra)
                    if fixture.echo_sent_messages:
                        for sent in list(fixture.message_contents):
                            if sent["sender"] == user:
                                timeline.append({"type": "m.room.message", "content": sent["content"],
                                    "sender": user, "event_id": sent["event_id"],
                                    "origin_server_ts": sent["timestamp"],
                                    "unsigned": {"transaction_id": sent["transaction_id"]}})
                    result = {"next_batch": "s" + str(fixture.sequence),
                              "rooms": {"join": {room: {
                                  "state": {"events": state},
                                  "timeline": {"events": timeline, "limited": False, "prev_batch": "t0"},
                                  "summary": {"m.joined_member_count": 1},
                                  "unread_notifications": {"notification_count": 0, "highlight_count": 0}}}},
                              "account_data": {"events": [{"type": "m.secret_storage.default_key", "content": {"key": "fixture-recovery-key"}}] if fixture.recovery else []}, "to_device": {"events": []},
                              "device_lists": {"changed": [], "left": []},
                              "device_one_time_keys_count": {"signed_curve25519": 50}}
                elif path.endswith("/keys/upload"):
                    result = {"one_time_key_counts": {"signed_curve25519": 50}}
                elif path.endswith("/keys/query"):
                    result = {"device_keys": {}, "failures": {}}
                elif path.endswith("/keys/claim"):
                    result = {"one_time_keys": {}, "failures": {}}
                elif path.endswith("/filter"):
                    result = {"filter_id": "0"}
                elif path.endswith("/joined_members"):
                    result = {"joined": {user: {"display_name": user[1:].split(":", 1)[0]}}}
                elif path.endswith("/members"):
                    result = {"chunk": []}
                elif path.endswith("/messages"):
                    result = {"start": "t0", "end": "t0", "chunk": []}
                elif unquote(path).rstrip("/").endswith("/state/m.room.encryption"):
                    status, result = 404, {"errcode": "M_NOT_FOUND", "error": "Synthetic room is not encrypted"}
                elif self.command == "GET" and fixture.recovery and path.endswith("/account_data/m.secret_storage.default_key"):
                    result = {"key": "fixture-recovery-key"}
                elif self.command == "GET" and fixture.recovery and path.endswith("/account_data/m.secret_storage.key.fixture-recovery-key"):
                    fixture.recovery_fetches += 1
                    result = {"algorithm": "m.secret_storage.v1.aes-hmac-sha2",
                              "iv": "AAAAAAAAAAAAAAAAAAAAAA",
                              "mac": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}
                elif self.command == "GET" and ("/account_data/" in path or "/room_keys/" in path):
                    status, result = 404, {"errcode": "M_NOT_FOUND", "error": "No fixture data"}
                data = image_reply if image_reply is not None else json.dumps(result).encode()
                if "/media/" in path or "/state/" in path:
                    fixture.media_transactions.append({"method": self.command, "path": path,
                        "status": status, "response_keys": sorted(result) if image_reply is None else ["binary"]})
                try:
                    self.send_response(status)
                    self.send_header("Content-Type", media_type if image_reply is not None else "application/json")
                    self.send_header("Content-Length", str(len(data)))
                    self.send_header("Connection", "close")
                    self.end_headers()
                    self.wfile.write(data)
                except (BrokenPipeError, ConnectionResetError):
                    pass

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.server.daemon_threads = True
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()
        self.url = "http://127.0.0.1:" + str(self.server.server_port)

    def close(self):
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(timeout=2)


def smoke_accounts(executable, logout=False):
    password = secrets.token_urlsafe(20)
    terminal = None
    fixture = MockMatrix()
    try:
        with tempfile.TemporaryDirectory(prefix="ode-accounts-smoke-") as temp:
            root = Path(temp)
            isolate_directories(root)
            terminal = pty_support.DemoPty(executable, columns=120, rows=40,
                arguments=["--login", "-C", str(root / "config")])
            check = LoginSmoke(terminal, password)

            def sign_in(name):
                check.wait("Matrix ID")
                check.field("Matrix ID", "@" + name + ":example.invalid")
                check.connection_settings()
                check.field("Homeserver", fixture.url)
                check.account_name(name)
                check.click_last("Continue", padding=True)
                check.password_step()
                check.field("Password", password, replace=False)
                check.click_last("Sign in")
                check.wait("Local conversation for " + name, timeout=30)

            sign_in("alice")
            terminal.send(b"\x0c")
            terminal.paste("Unsent Alice draft")
            check.click_last("Accounts")
            check.wait("Add account")
            check.click_last("Back to chat")
            check.wait("Unsent Alice draft")
            print("PASS: cancelling account selection returns to the current chat and draft")
            check.click_last("Accounts")
            check.wait("Add account")
            check.click_last("+ Add account")
            sign_in("bob")
            terminal.send(b"\x0c")
            terminal.paste("Unsent Bob draft")
            check.click_last("Accounts")
            check.wait("Add account")
            terminal.click("@alice:example.invalid")
            check.wait("Local conversation for alice", timeout=30)
            check.wait("Unsent Alice draft")
            if "Unsent Bob draft" in terminal.screen.text():
                raise AssertionError("draft from another account appeared in the conversation")
            if fixture.logins != {"@alice:example.invalid": 1, "@bob:example.invalid": 1}:
                raise AssertionError("switching accounts performed an unexpected password login")
            print("PASS: two local accounts sign in and saved sessions switch without a password")
            print("PASS: unsent drafts restore to the correct account")
            for path in list(root.rglob("config.toml")) + list(root.rglob("session.json")):
                if password.encode() in path.read_bytes():
                    raise AssertionError("password was persisted in account metadata or a session")
            assert_encrypted_sessions(root, password, check.storage_passphrase, fixture.tokens)
            print("PASS: account metadata has no password and saved sessions are encrypted")
            if logout:
                alice_session = root / "data" / "profiles" / "alice" / "session.json"
                bob_session = root / "data" / "profiles" / "bob" / "session.json"
                alice_before = alice_session.read_bytes()
                bob_before = bob_session.read_bytes()
                crypto = root / "data" / "profiles" / "alice" / "sqlite"
                if not crypto.is_dir() or not any(crypto.iterdir()):
                    raise AssertionError("local encryption store was not created for the fixture")

                def open_logout():
                    terminal.send(b"\x10")
                    check.wait("Command palette")
                    terminal.paste("Log out")
                    terminal.send(b"\r")
                    check.wait("Cancel")

                open_logout()
                check.click_last("Cancel")
                check.wait("Unsent Alice draft")
                if fixture.logouts or alice_session.read_bytes() != alice_before:
                    raise AssertionError("cancelling logout revoked or changed the active session")
                print("PASS: cancelling Ctrl+P logout preserves the conversation and draft")
                open_logout()
                check.click_last("Log out")
                check.wait("Add account", timeout=15)
                if fixture.logouts != ["@alice:example.invalid"] or "fixture-@alice:example.invalid" in fixture.tokens:
                    raise AssertionError("logout did not revoke exactly the current synthetic session")
                if alice_session.exists() or not (alice_session.parent / "device.json").is_file():
                    raise AssertionError("logout did not remove the session while preserving the device")
                if not crypto.is_dir() or not any(crypto.iterdir()):
                    raise AssertionError("logout removed the local encryption store")
                metadata = (root / "config" / "ode" / "config.toml").read_text()
                if "@alice:example.invalid" not in metadata or "@bob:example.invalid" not in metadata:
                    raise AssertionError("logout removed account profiles")
                print("PASS: confirmed logout revokes only the current session and keeps profile/device/crypto")
                if bob_session.read_bytes() != bob_before:
                    raise AssertionError("logout changed another account's saved session")
                terminal.click("@bob:example.invalid")
                check.wait("Unsent Bob draft", timeout=30)
                if fixture.logins["@bob:example.invalid"] != 1:
                    raise AssertionError("another account lost its reusable saved session")
                print("PASS: another account keeps its saved session and draft after logout")
            terminal.send(b"\x11")
            deadline = time.monotonic() + 6
            while terminal.process.poll() is None and time.monotonic() < deadline:
                terminal.read(0.05)
            terminal.read(0.1)
            if terminal.process.poll() != 0 or termios.tcgetattr(terminal.slave) != terminal.before:
                raise AssertionError("account-switch smoke did not exit cleanly and restore the terminal")
            check.masked()
    except (OSError, AssertionError) as error:
        print("FAIL: " + str(error).replace(password, "[redacted]"), file=sys.stderr)
        return 1
    finally:
        if terminal is not None: terminal.close()
        fixture.close()
    return 0



def smoke_recovery(executable):
    password = secrets.token_urlsafe(20)
    recovery_key = "invalid-recovery-" + secrets.token_urlsafe(28)
    terminal = None
    fixture = MockMatrix(recovery=True)
    try:
        with tempfile.TemporaryDirectory(prefix="ode-recovery-smoke-") as temp:
            root = Path(temp)
            isolate_directories(root)
            terminal = pty_support.DemoPty(executable, columns=120, rows=40,
                arguments=["--login", "-C", str(root / "config")])
            check = LoginSmoke(terminal, password)
            check.wait("Matrix ID")
            check.field("Matrix ID", "@carol:example.invalid")
            check.connection_settings()
            check.field("Homeserver", fixture.url)
            check.account_name("carol")
            check.click_last("Continue", padding=True)
            check.password_step()
            check.field("Password", password, replace=False)
            check.click_last("Sign in")
            check.wait("Restore encrypted history", timeout=30)
            check.wait("Skip for now")
            print("PASS: configured secret storage automatically opens encrypted-history recovery")
            sensitive_baseline = len(fixture.sensitive_writes)
            key_check = LoginSmoke(terminal, recovery_key)
            key_check.field("Recovery key", recovery_key, replace=False)
            if not any(mark * 3 in terminal.screen.text() for mark in ("•", "●", "*")):
                raise AssertionError("recovery-key mask was not visible")
            key_check.masked()
            first_fetches = fixture.recovery_fetches
            key_check.click_last("Restore")
            key_check.wait_error(("try again", "check your", "invalid", "could not", "couldn’t", "couldn't", "unable"))
            if fixture.recovery_fetches <= first_fetches:
                raise AssertionError("invalid-key recovery did not reach the existing secret-store metadata")
            print("PASS: invalid recovery key stays masked and offers another attempt")

            # Retry the same invalid synthetic key through the real SDK path.
            key_check.field("Recovery key", recovery_key, replace=False)
            retry_fetches = fixture.recovery_fetches
            key_check.click_last("Restore")
            deadline = time.monotonic() + 5
            while fixture.recovery_fetches <= retry_fetches and time.monotonic() < deadline:
                terminal.read(0.05)
            if fixture.recovery_fetches <= retry_fetches:
                raise AssertionError("recovery retry did not reach the existing secret store")
            # The second error may intentionally have the same text as the first.
            key_check.before_submit = set()
            key_check.wait_error(("try again", "check your", "invalid", "could not", "couldn’t", "couldn't", "unable"))
            key_check.click_last("Skip for now")
            terminal.read(0.8)
            if "Skip for now" in terminal.screen.text():
                raise AssertionError("skipped recovery immediately reopened itself")
            print("PASS: recovery can be retried and skipped without blocking chat")

            terminal.send(b"\x10")
            check.wait("Command palette")
            terminal.paste("Restore encrypted history")
            terminal.send(b"\r")
            check.wait("Skip for now")
            key_check.masked()
            check.click_last("Skip for now")
            print("PASS: Ctrl+P can reopen recovery after skipping")
            if len(fixture.sensitive_writes) != sensitive_baseline:
                raise AssertionError("recovery attempted to replace secret storage or create/delete a backup")
            for path in (item for item in root.rglob("*") if item.is_file()):
                contents = path.read_bytes()
                if password.encode() in contents or recovery_key.encode() in contents:
                    raise AssertionError("a password or recovery key was persisted in a local file")
            print("PASS: failed recovery preserves existing secret storage and saves no recovery key")
            terminal.send(b"\x11")
            deadline = time.monotonic() + 6
            while terminal.process.poll() is None and time.monotonic() < deadline:
                terminal.read(0.05)
            terminal.read(0.1)
            check.masked()
            key_check.masked()
            if terminal.process.poll() != 0 or termios.tcgetattr(terminal.slave) != terminal.before:
                raise AssertionError("recovery smoke did not restore the terminal")
    except (OSError, AssertionError) as error:
        message = str(error).replace(password, "[redacted]").replace(recovery_key, "[redacted]")
        print("FAIL: " + message, file=sys.stderr)
        return 1
    finally:
        if terminal is not None: terminal.close()
        fixture.close()
    return 0



def smoke_removal(executable):
    password = secrets.token_urlsafe(20)
    terminal = None
    fixture = MockMatrix()
    try:
        with tempfile.TemporaryDirectory(prefix="ode-removal-smoke-") as temp:
            root = Path(temp)
            isolate_directories(root)
            terminal = pty_support.DemoPty(executable, columns=120, rows=40,
                arguments=["--login", "-C", str(root / "config")])
            check = LoginSmoke(terminal, password)

            def sign_in(name):
                check.wait("Matrix ID")
                check.field("Matrix ID", "@" + name + ":example.invalid")
                check.connection_settings()
                check.field("Homeserver", fixture.url)
                check.account_name(name)
                check.click_last("Continue", padding=True)
                check.password_step()
                check.field("Password", password, replace=False)
                check.click_last("Sign in")
                check.wait("Local conversation for " + name, timeout=30)

            sign_in("alice")
            check.click_last("Accounts")
            check.wait("Add account")
            check.click_last("+ Add account")
            sign_in("bob")
            terminal.send(b"\x0c")
            terminal.paste("Unsent Bob removal draft")
            alice_session = root / "data" / "profiles" / "alice" / "session.json"
            bob_session = root / "data" / "profiles" / "bob" / "session.json"
            alice_before, bob_before = alice_session.read_bytes(), bob_session.read_bytes()
            crypto = root / "data" / "profiles" / "alice" / "sqlite"
            check.click_last("Accounts")
            check.wait("Add account")
            check.click_last("Manage accounts")
            terminal.click("@alice:example.invalid")
            check.wait("Remove saved account?")
            # Cancel starts focused, so Enter must not remove anything.
            terminal.send(b"\r")
            check.wait("Done managing")
            if fixture.logouts or alice_session.read_bytes() != alice_before:
                raise AssertionError("initial Enter removed or signed out the selected account")
            print("PASS: account-removal confirmation initially focuses Cancel and Enter preserves the account")

            terminal.send(b"\x1b[3~")  # Delete on the selected Alice card.
            check.wait("Remove saved account?")
            terminal.send(b"\t\r")  # Tab from Cancel to Remove account, then confirm.
            deadline = time.monotonic() + 15
            while alice_session.exists() and time.monotonic() < deadline:
                terminal.read(0.05)
                check.handle_storage_prompt()
            check.wait("Done managing")
            if fixture.logouts != ["@alice:example.invalid"] or alice_session.exists():
                raise AssertionError("removing the inactive account did not revoke its saved session")
            if "@alice:example.invalid" in terminal.screen.text():
                raise AssertionError("removed account is still visible in the picker")
            if not (alice_session.parent / "device.json").is_file() or not crypto.is_dir() or not any(crypto.iterdir()):
                raise AssertionError("account removal deleted the saved device or encryption store")
            metadata = (root / "config" / "ode" / "config.toml").read_text()
            if "@alice:example.invalid" in metadata or "@bob:example.invalid" not in metadata:
                raise AssertionError("account removal did not preserve the remaining profile correctly")
            print("PASS: Delete and confirm remove the inactive saved account while keeping device and encryption data")
            if fixture.account_deactivations or "@alice:example.invalid" not in fixture.server_accounts:
                raise AssertionError("saved-account removal deleted the synthetic Matrix account")
            if bob_session.read_bytes() != bob_before or "fixture-@bob:example.invalid" not in fixture.tokens:
                raise AssertionError("removal changed another account's saved session")
            print("PASS: removing a saved account preserves its server account and another saved session")
            check.click_last("Done managing")
            check.click_last("Back to chat")
            check.wait("Unsent Bob removal draft")
            if fixture.logins["@bob:example.invalid"] != 1:
                raise AssertionError("active account was unexpectedly reauthenticated during removal")
            print("PASS: the current conversation and draft remain available after removing another account")

            # Remove the remaining active account as well; this exercises the serial worker logout path.
            bob_crypto = root / "data" / "profiles" / "bob" / "sqlite"
            check.click_last("Accounts")
            check.wait("Manage accounts")
            check.click_last("Manage accounts")
            terminal.click("@bob:example.invalid")
            check.wait("Remove saved account?")
            terminal.send(b"\x1b")
            check.wait("Done managing")
            if fixture.logouts != ["@alice:example.invalid"] or bob_session.read_bytes() != bob_before:
                raise AssertionError("cancelling active-account removal changed its session")
            print("PASS: Escape cancels current-account removal without revoking the live session")
            terminal.send(b"\x1b[3~")
            check.wait("Remove saved account?")
            check.click_last("Remove account")
            check.wait("Matrix ID", timeout=15)
            if fixture.logouts != ["@alice:example.invalid", "@bob:example.invalid"] or bob_session.exists():
                raise AssertionError("active-account removal did not revoke its saved device session")
            if not (bob_session.parent / "device.json").is_file() or not bob_crypto.is_dir() or not any(bob_crypto.iterdir()):
                raise AssertionError("active-account removal deleted local encryption or device data")
            if fixture.account_deactivations or fixture.server_accounts != {"@alice:example.invalid", "@bob:example.invalid"}:
                raise AssertionError("active-account removal deleted a server-side account")
            if "@bob:example.invalid" in (root / "config" / "ode" / "config.toml").read_text():
                raise AssertionError("last removed account remained in saved profile metadata")
            print("PASS: removing the last active account returns to fresh sign-in and preserves local keys and server accounts")
            terminal.send(b"\x11")
            deadline = time.monotonic() + 6
            while terminal.process.poll() is None and time.monotonic() < deadline:
                terminal.read(0.05)
            terminal.read(0.1)
            check.masked()
            if terminal.process.poll() != 0 or termios.tcgetattr(terminal.slave) != terminal.before:
                raise AssertionError("account-removal smoke did not restore the terminal")
    except (OSError, AssertionError) as error:
        print("FAIL: " + str(error).replace(password, "[redacted]"), file=sys.stderr)
        return 1
    finally:
        if terminal is not None: terminal.close()
        fixture.close()
    return 0


def smoke_images(executable):
    password = secrets.token_urlsafe(20)
    terminal = None
    fixture = MockMatrix(images=True)
    try:
        with tempfile.TemporaryDirectory(prefix="ode-images-smoke-") as temp:
            root = Path(temp)
            isolate_directories(root)
            terminal = pty_support.DemoPty(executable, columns=120, rows=44,
                arguments=["--login", "-C", str(root / "config")])
            check = LoginSmoke(terminal, password)
            check.wait("Matrix ID")
            check.field("Matrix ID", "@alice:example.invalid")
            check.connection_settings()
            check.field("Homeserver", fixture.url)
            check.account_name("alice")
            check.click_last("Continue")
            check.password_step()
            check.field("Password", password, replace=False)
            check.click_last("Sign in")
            check.wait("fixture-preview.png", timeout=30)
            check.wait("Retry image", timeout=15)
            if fixture.image_requests != [True]:
                raise AssertionError(f"initial inline preview expected one authenticated Matrix download; flags={fixture.image_requests!r}, paths={fixture.image_paths!r}")
            print("PASS: corrupt inline image shows an actionable fallback without crashing")
            check.click_last("Retry image")
            deadline = time.monotonic() + 15
            while time.monotonic() < deadline:
                terminal.read(0.1)
                if len(fixture.image_requests) >= 2 and any(glyph in terminal.screen.text() for glyph in "▀▄█"):
                    break
            else:
                raise AssertionError("retried image did not paint native terminal blocks\n" + terminal.screen.text())
            if fixture.image_requests != [True, True]:
                raise AssertionError("image retry did not issue exactly one fresh authenticated request")
            if "Retry image" in terminal.screen.text() or "Image preview unavailable" in terminal.screen.text():
                raise AssertionError("successful image preview retained its error fallback")
            # These RGB values belong to the fixture rather than the interface theme.
            if not any(color in terminal.output for color in (b";240;40;20", b";20;100;240")):
                raise AssertionError("native block preview emitted no fixture image colors")
            if fixture.original_image_requests:
                raise AssertionError("inline preview fetched the full original instead of its supplied thumbnail")
            print("PASS: Retry image fetches again and paints real PNG colors through the native Blocks fallback")
            terminal.send(b"\x0c")
            terminal.paste("Unsent image inspection draft")
            # Click the actual picture area, not its surrounding message or a toolbar fallback.
            blocks = [(x, y) for y, row in enumerate(terminal.screen.cells)
                      for x, character in enumerate(row) if character in "▀▄█"]
            if not blocks:
                raise AssertionError("inline picture disappeared before opening it")
            x, y = blocks[len(blocks) // 2]
            terminal.send(f"\x1b[<0;{x + 1};{y + 1}M\x1b[<0;{x + 1};{y + 1}m".encode())
            check.wait("Esc close")
            deadline = time.monotonic() + 15
            while time.monotonic() < deadline:
                terminal.read(0.1)
                painted_rows = sum(any(character in "▀▄█" for character in row)
                                   for row in terminal.screen.cells)
                if (fixture.original_image_requests == [True]
                        and "Loading original image" not in terminal.screen.text()
                        and painted_rows > 12):
                    break
            else:
                raise AssertionError("clicking preview did not show the authenticated full original\n"
                                     + terminal.screen.text())
            print("PASS: clicking the picture fetches its distinct original and opens a larger native image")
            terminal.send(b"+")
            check.wait("2× fit")
            terminal.send(b"\x1b[C\x1b[B\x1b[6~")
            terminal.read(0.3)
            check.wait("2× fit")
            terminal.send(b"0")
            terminal.read(0.3)
            if "2× fit" in terminal.screen.text():
                raise AssertionError("zero did not reset the image viewer to fit")
            terminal.send(b"\x1b")
            check.wait("Unsent image inspection draft")
            if "Esc close" in terminal.screen.text():
                raise AssertionError("Escape left the image viewer open")
            if fixture.original_image_requests != [True]:
                raise AssertionError("zooming or panning unexpectedly redownloaded the original")
            print("PASS: keyboard zoom, pan, fit, and Escape preserve the unsent conversation draft")
            terminal.send(b"\x11")
            deadline = time.monotonic() + 6
            while terminal.process.poll() is None and time.monotonic() < deadline:
                terminal.read(0.05)
            terminal.read(0.1)
            check.masked()
            if terminal.process.poll() != 0 or termios.tcgetattr(terminal.slave) != terminal.before:
                raise AssertionError("image preview smoke did not restore the terminal")
            print("PASS: image preview exits cleanly and restores the terminal")

            # The next process must reuse this exact saved account, SDK SQLite cache,
            # thumbnail source, and original source. Quit above deliberately did not log out.
            media_requests = (list(fixture.image_requests), list(fixture.original_image_requests))
            login_requests = dict(fixture.logins)
            if not any(root.rglob("session.json")) or fixture.logouts:
                raise AssertionError("image-cache restart lost or revoked the saved session")
            terminal.close()
            terminal = None
            terminal = pty_support.DemoPty(executable, columns=120, rows=44,
                arguments=["-C", str(root / "config")])
            # A new PTY owns a new Screen and output buffer: old image pixels cannot satisfy
            # these assertions, and ordinary startup exercises saved-session restoration.
            check = LoginSmoke(terminal, password)
            check.wait("fixture-preview.png", timeout=30)
            deadline = time.monotonic() + 15
            while time.monotonic() < deadline:
                terminal.read(0.1)
                screen = terminal.screen.text()
                if (any(glyph in screen for glyph in "▀▄█")
                        and any(color in terminal.output for color in (b";240;40;20", b";20;100;240"))
                        and "Loading image" not in screen and "Retry image" not in screen):
                    break
            else:
                raise AssertionError("cached thumbnail did not paint after a fresh process restart\n"
                                     + terminal.screen.text())
            if ((fixture.image_requests, fixture.original_image_requests) != media_requests
                    or fixture.logins != login_requests or fixture.logouts):
                raise AssertionError("saved-session restart redownloaded cached media or signed in again; "
                                     f"thumbnail={fixture.image_requests!r}, original={fixture.original_image_requests!r}")
            print("PASS: a fresh process restores the saved session and paints its cached thumbnail without downloading")

            terminal.send(b"\x0c")
            terminal.paste("Cached original inspection draft")
            blocks = [(x, y) for y, row in enumerate(terminal.screen.cells)
                      for x, character in enumerate(row) if character in "▀▄█"]
            if not blocks:
                raise AssertionError("cached thumbnail disappeared before opening its original")
            x, y = blocks[len(blocks) // 2]
            terminal.send(f"\x1b[<0;{x + 1};{y + 1}M\x1b[<0;{x + 1};{y + 1}m".encode())
            check.wait("Esc close")
            deadline = time.monotonic() + 15
            while time.monotonic() < deadline:
                terminal.read(0.1)
                painted_rows = sum(any(character in "▀▄█" for character in row)
                                   for row in terminal.screen.cells)
                if "Loading original image" not in terminal.screen.text() and painted_rows > 12:
                    break
            else:
                raise AssertionError("cached original did not paint after a fresh process restart\n"
                                     + terminal.screen.text())
            terminal.send(b"+")
            check.wait("2× fit")
            terminal.send(b"\x1b")
            check.wait("Cached original inspection draft")
            terminal.read(0.3)
            if (fixture.image_requests, fixture.original_image_requests) != media_requests:
                raise AssertionError("opening the original after restart redownloaded media; "
                                     f"thumbnail={fixture.image_requests!r}, original={fixture.original_image_requests!r}")
            print("PASS: original image cache survives restart, supports zoom, and avoids another authenticated fetch")
            terminal.send(b"\x11")
            deadline = time.monotonic() + 6
            while terminal.process.poll() is None and time.monotonic() < deadline:
                terminal.read(0.05)
            terminal.read(0.1)
            check.masked()
            if terminal.process.poll() != 0 or termios.tcgetattr(terminal.slave) != terminal.before:
                raise AssertionError("restarted image-cache smoke did not restore the terminal")
    except (OSError, AssertionError) as error:
        print("FAIL: " + str(error).replace(password, "[redacted]"), file=sys.stderr)
        return 1
    finally:
        if terminal is not None: terminal.close()
        fixture.close()
    return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", nargs="?", type=Path,
                        default=Path(__file__).resolve().parent.parent / "target/debug/ode")
    parser.add_argument("--accounts", action="store_true", help="also sign in and switch two synthetic accounts on a local fake homeserver")
    parser.add_argument("--logout", action="store_true", help="also check current-account logout cancellation/revocation and another saved account")
    parser.add_argument("--recovery", action="store_true", help="also test masked invalid-key recovery against local synthetic secret-storage metadata")
    parser.add_argument("--remove", "--removeaccount", dest="remove", action="store_true", help="also remove an inactive synthetic saved account without deleting its server account or encryption data")
    parser.add_argument("--images", action="store_true", help="also verify inline PNG retry, original viewer, zoom/pan, and persistent image caching across a saved-session process restart on a local Matrix fixture")
    args = parser.parse_args()
    result = smoke(args.executable.resolve())
    if result == 0:
        result = smoke_onboarding(args.executable.resolve())
    if result == 0:
        result = smoke_onboarding(args.executable.resolve(), from_demo=True)
    if result == 0:
        result = smoke_returning_account(args.executable.resolve())
    if result == 0 and (args.accounts or args.logout):
        result = smoke_accounts(args.executable.resolve(), logout=args.logout)
    if result == 0 and args.recovery:
        result = smoke_recovery(args.executable.resolve())
    if result == 0 and args.remove:
        result = smoke_removal(args.executable.resolve())
    if result == 0 and args.images:
        result = smoke_images(args.executable.resolve())
    return result


if __name__ == "__main__":
    raise SystemExit(main())
