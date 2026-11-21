#!/usr/bin/env python3
"""Shared Matrix/sign-in fixtures for unmigrated Python media tests.

Image scenarios now live in the Rust terminal harness; this module retains
only fixture and sign-in support for videos.
"""

import importlib.util
import json
import struct
import zlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import threading
from urllib.parse import urlsplit, parse_qs, unquote
from pathlib import Path
import time

SPEC = importlib.util.spec_from_file_location("ode_media_pty_support", Path(__file__).with_name("smoke-pty-support.py"))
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
