#!/usr/bin/env python3
"""Check public read markers and live reader details using isolated localhost accounts.

All identities, messages, receipts, and stores are synthetic. No real account,
external app, or outgoing Matrix message is used.
"""
import argparse
import base64
import importlib.util
import io
import json
from pathlib import Path
import re
import secrets
import sys
import tempfile
import termios
import time
import struct

SPEC = importlib.util.spec_from_file_location("ode_receipt_login", Path(__file__).with_name("smoke-login.py"))
login = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(login)
GRAPHICS_SPEC = importlib.util.spec_from_file_location("ode_receipt_kitty", Path(__file__).with_name("smoke-kitty-images.py"))
graphics_support = importlib.util.module_from_spec(GRAPHICS_SPEC)
GRAPHICS_SPEC.loader.exec_module(graphics_support)
ALICE = "@alice:example.invalid"
BOB = "@bob:example.invalid"
CAROL = "@carol:example.invalid"
DAVE = "@dave:example.invalid"
ERIN = "@erin:example.invalid"
PRIVATE = "@private:example.invalid"
ANCHORS = ["Receipt anchor one", "Receipt anchor two", "Receipt anchor three"]
EVENTS = ["$receipt-one", "$receipt-two", "$receipt-three"]
NAMES = {ALICE: "Alice Account", BOB: "Bob Baker", CAROL: "Carol Chen", DAVE: "Dave Dunn",
         ERIN: "Erin Evans", PRIVATE: "Private Viewer"}
AVATARS = {BOB: "mxc://example.invalid/receipt-avatar-bob", CAROL: "mxc://example.invalid/receipt-avatar-carol"}


class AvatarKitty(graphics_support.Kitty):
    """Keep the actual encoded avatar PNGs, rather than accepting text or blocks."""

    def __init__(self):
        super().__init__()
        self.pngs = {}
        self.pending_png = None

    def update(self, output):
        for match in self.COMMAND.finditer(output, self.offset):
            header, _, payload = match.group(1).partition(b";")
            values = dict(part.split(b"=", 1) for part in header.split(b",") if b"=" in part)
            action = values.get(b"a")
            if action == b"t":
                self.pending_png = (int(values[b"i"]), bytearray()) if values.get(b"f") == b"100" else None
            if self.pending_png is not None and (action == b"t" or action is None and payload):
                image_id, data = self.pending_png
                data.extend(base64.b64decode(payload))
                if values.get(b"m", b"0") == b"0":
                    self.pngs[image_id] = bytes(data)
                    self.pending_png = None
        super().update(output)

    def avatar_active(self):
        return any(self.images.get(image_id) == (64, 64) and image_id in self.pngs
                   for image_id, _ in self.placements)


class ReceiptPty(login.pty_support.DemoPty):
    """Answer the native Kitty capability query only for the graphics variant."""

    def __init__(self, *args, graphics=False, **kwargs):
        self.graphics = graphics
        self.query_offset = 0
        super().__init__(*args, **kwargs)

    def read(self, duration=0.15):
        super().read(duration)
        if self.graphics:
            start = self.query_offset
            for match in re.finditer(rb"\x1b_Gi=31337[^\x1b]*\x1b\\", self.output[start:]):
                self.query_offset = start + match.end()
                self.send(b"\x1b_Gi=31337;OK\x1b\\")


class ReceiptFixture:
    """Add members/messages/ephemeral data without changing the shared MockMatrix."""

    def __init__(self, avatars=False):
        self.matrix = login.MockMatrix()
        self.avatars = avatars
        self.avatar_requests = []
        self.bob_avatar_available = True
        self.public = {user: (EVENTS[0], 1_700_000_005_000) for user in (BOB, CAROL, DAVE, ERIN)}
        self.emit_receipts = True
        self.receipt_posts = []
        outer = self
        base = self.matrix.server.RequestHandlerClass

        class Handler(base):
            def respond(self):
                path = login.unquote(login.urlsplit(self.path).path).rstrip("/")
                if self.command == "POST" and ("/receipt/" in path or path.endswith("/read_markers")):
                    outer.receipt_posts.append(path)
                if outer.avatars and "/media/" in path and path.rsplit("/", 1)[-1].startswith("receipt-avatar-"):
                    media_id = path.rsplit("/", 1)[-1]
                    authorized = self.headers.get("Authorization", "").removeprefix("Bearer ") in outer.matrix.tokens
                    success = media_id == "receipt-avatar-bob" and outer.bob_avatar_available
                    outer.avatar_requests.append({"id": media_id, "authorized": authorized,
                        "route": "thumbnail" if "/thumbnail/" in path else "download", "status": 200 if success else 404})
                    body = login.fixture_png() if success else json.dumps({"errcode": "M_NOT_FOUND", "error": "No synthetic avatar"}).encode()
                    try:
                        self.send_response(200 if success else 404)
                        self.send_header("Content-Type", "image/png" if success else "application/json")
                        self.send_header("Content-Length", str(len(body)))
                        self.send_header("Connection", "close")
                        self.end_headers()
                        self.wfile.write(body)
                    except (BrokenPipeError, ConnectionResetError):
                        pass
                    return
                kind = next((kind for kind in ("sync", "members", "joined_members") if path.endswith("/" + kind)), None)
                if kind is None:
                    return super().respond()
                original, buffered = self.wfile, io.BytesIO()
                try:
                    self.wfile = buffered
                    super().respond()
                finally:
                    self.wfile = original
                headers, body = buffered.getvalue().split(b"\r\n\r\n", 1)
                response = json.loads(body)
                members = [outer.event("m.room.member", {"membership": "join", "displayname": name,
                                       **({"avatar_url": AVATARS[user]} if outer.avatars and user in AVATARS else {})},
                                       "$receipt-member-" + user[1:].split(":", 1)[0], user)
                           for user, name in NAMES.items()]
                if kind == "members":
                    response = {"chunk": members}
                elif kind == "joined_members":
                    response = {"joined": {user: {"display_name": name,
                        **({"avatar_url": AVATARS[user]} if outer.avatars and user in AVATARS else {})}
                        for user, name in NAMES.items()}}
                else:
                    room = response["rooms"]["join"]["!alice:example.invalid"]
                    room["state"]["events"] = [event for event in room["state"]["events"] if event["type"] != "m.room.member"] + members
                    room["summary"]["m.joined_member_count"] = len(NAMES)
                    room["timeline"]["events"] = [outer.event("m.room.message", {"msgtype": "m.text", "body": text},
                        event_id, sender=sender, timestamp=1_700_000_000_000 + index * 1000)
                        # SDK infers sender receipts from timeline events. Own-authored anchors
                        # keep remote positions controlled by the explicit public fixture data.
                        for index, (text, event_id, sender) in enumerate(zip(ANCHORS, EVENTS, (ALICE, ALICE, ALICE)))]
                    room["ephemeral"] = {"events": outer.ephemeral()}
                data = json.dumps(response).encode()
                headers = re.sub(rb"(?im)^Content-Length: \d+", b"Content-Length: " + str(len(data)).encode(), headers)
                try:
                    original.write(headers + b"\r\n\r\n" + data)
                except (BrokenPipeError, ConnectionResetError):
                    pass

        self.matrix.server.RequestHandlerClass = Handler

    @staticmethod
    def event(kind, content, event_id, state_key=None, sender=ALICE, timestamp=1_700_000_000_000):
        result = {"type": kind, "content": content, "event_id": event_id, "sender": sender, "origin_server_ts": timestamp}
        if state_key is not None:
            result["state_key"] = state_key
        return result

    def ephemeral(self):
        if not self.emit_receipts:
            return []
        content = {}
        for user, (event_id, timestamp) in {**self.public, ALICE: (EVENTS[2], 1_700_000_008_000)}.items():
            receipt = {"ts": timestamp}
            if user == BOB:
                receipt["thread_id"] = "main"  # Exercise stored scoped and unthreaded receipts together.
            content.setdefault(event_id, {}).setdefault("m.read", {})[user] = receipt
        content.setdefault(EVENTS[2], {}).setdefault("m.read.private", {})[PRIVATE] = {"ts": 1_700_000_009_000}
        return [{"type": "m.receipt", "content": content}]

    def close(self):
        self.matrix.close()


def wait_until(terminal, predicate, description, timeout=15):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        terminal.read(0.05)
        if predicate():
            return
        if terminal.process.poll() is not None:
            break
    raise AssertionError(description + "\n" + terminal.screen.text())


def start(executable, root, fixture, password, restore=False, graphics=False):
    if not restore:
        login.isolate_directories(root)
    terminal = ReceiptPty(executable, columns=120, rows=44, graphics=graphics,
        arguments=(["--login"] if not restore else []) + ["-C", str(root / "config")],
        extra_env={"OPENTUI_IMAGE_PROTOCOL": "kitty" if graphics else "blocks",
                   "OPENTUI_GRAPHICS": "true" if graphics else "false",
                   "SSH_CONNECTION": "192.0.2.1 54321 192.0.2.2 22"})
    check = login.LoginSmoke(terminal, password)
    try:
        if not restore:
            check.wait("Matrix ID")
            check.field("Matrix ID", ALICE)
            check.connection_settings()
            check.field("Homeserver", fixture.matrix.url)
            check.account_name("alice")
            check.click_last("Continue")
            check.password_step()
            check.field("Password", password, replace=False)
            check.click_last("Sign in")
        check.wait(ANCHORS[2], timeout=30)
        return terminal, check
    except BaseException:
        terminal.close()
        raise


def chat_bounds(terminal):
    # Native panel outlines identify the actual body columns without fixing sidebar widths.
    row = terminal.screen.cells[1]
    left = next((index + 1 for index, cell in enumerate(row) if row[0] == "╭" and cell == "╮"), 0)
    right = next((index for index in range(terminal.screen.columns // 2, len(row)) if row[index] == "╭"), len(row))
    return left, right


def markers(terminal):
    found = []
    left, right = chat_bounds(terminal)
    for row, cells in enumerate(terminal.screen.cells[1:-1], 1):
        text = "".join(cells[left:right])
        for match in re.finditer(r"✓(?: \+\d+| [A-Z]{1,2}(?: [A-Z]{1,2})*)", text):
            found.append((match[0], row))
    return found


def markers_at(terminal, expected):
    """Compare each visible marker with the message body immediately above its position."""
    left, right = chat_bounds(terminal)
    rows = [(index, "".join(cells[left:right])) for index, cells in enumerate(terminal.screen.cells[1:-1], 1)]
    positions = [next((index for index, text in rows if anchor in text), None) for anchor in ANCHORS]
    if any(position is None for position in positions):
        return False
    actual = {}
    for label, row in markers(terminal):
        previous = [index for index, position in enumerate(positions) if position < row]
        if not previous:
            return False
        index = previous[-1]
        actual.setdefault(index, []).append(label)
    return actual == expected


def reader_surface(terminal):
    x, y = terminal.screen.locate("Who has read")
    for top in range(y - 1, -1, -1):
        row = terminal.screen.cells[top]
        left = next((column for column in range(x, -1, -1) if row[column] == "╭"), None)
        if left is None:
            continue
        right = next((column for column in range(x, len(row)) if row[column] == "╮"), None)
        if right is None:
            continue
        for bottom in range(y + 1, terminal.screen.rows):
            if terminal.screen.cells[bottom][left] == "╰" and terminal.screen.cells[bottom][right] == "╯":
                return "\n".join("".join(row[left:right + 1]) for row in terminal.screen.cells[top:bottom + 1])
    raise AssertionError("reader details did not have a bounded native surface")


def readers_are(terminal, users):
    try:
        text = reader_surface(terminal)
    except AssertionError:
        return False
    return (all(NAMES[user] in text and user in text for user in users)
            and all(user not in text for user in NAMES if user not in users))


def quit_cleanly(terminal, check):
    terminal.send(b"\x11")
    deadline = time.monotonic() + 6
    while terminal.process.poll() is None and time.monotonic() < deadline:
        terminal.read(0.05)
    terminal.read(0.1)
    check.masked()
    restored = termios.tcgetattr(terminal.slave) == terminal.before
    if terminal.process.poll() != 0 or not restored:
        raise AssertionError("read receipt regression did not exit cleanly and restore terminal settings: "
                             + f"exit={terminal.process.poll()}, termios_restored={restored}\n"
                             + terminal.screen.text())


def filter_readers(terminal, value, previous=""):
    # Reader details focus the filter. End/backspace edits it without colliding with Ctrl+K's
    # global message-focus shortcut; all fixture queries are ASCII.
    terminal.send(b"\x1b[F" + b"\x7f" * len(previous))
    if value:
        terminal.paste(value)
    else:
        terminal.read(0.1)


def close_readers(terminal):
    terminal.send(b"\x1b")
    # Allow the terminal's standalone-Escape deadline before a following Ctrl+Q; adjacent bytes
    # would otherwise be interpreted as an Alt-modified control key.
    wait_until(terminal, lambda: "Who has read" not in terminal.screen.text(), "Escape did not close reader details")


def members_surface(terminal):
    rows = terminal.screen.cells
    if len(rows) < 3:
        return ""
    left = next((column for column in range(len(rows[1]) - 1, terminal.screen.columns // 2, -1)
                 if rows[1][column] == "╭"), None)
    if left is None:
        return ""
    return "\n".join("".join(row[left:]) for row in rows[1:-1])


def copy_room_id(terminal, check, draft):
    room_id = "!alice:example.invalid"
    if room_id in members_surface(terminal):
        raise AssertionError("Members still exposes a raw room ID instead of its copy action")
    terminal.send(b"\x0a\x0c")  # Ctrl+J composer, Ctrl+L into the open Members panel.
    check.wait("j/k scroll")
    terminal.send(b"jk\x1b[6~\x1b[5~\x1b[H")
    terminal.read(0.1)
    terminal.send(b"\x1b[104;5u")  # Explicit Ctrl+H, distinct from Backspace.
    terminal.read(0.1)
    terminal.send(b"!")
    check.wait(draft + "!")
    terminal.send(b"\x7f")
    check.wait(draft)
    terminal.send(b"\x0c")
    check.wait("j/k scroll")
    for _ in range(96):
        if "› Copy room ID" in members_surface(terminal):
            break
        terminal.send(b"\t")
        terminal.read(0.04)
    else:
        raise AssertionError("Tab could not focus Copy room ID")
    offset = len(terminal.output)
    terminal.send(b"\r")
    encoded = base64.b64encode(room_id.encode())
    wait_until(terminal, lambda: b"\x1b]52;" in terminal.output[offset:] and encoded in terminal.output[offset:],
               "keyboard Copy room ID did not copy the complete opaque room ID via terminal clipboard")
    check.wait(draft)


def smoke(executable):
    terminal = None
    fixture = ReceiptFixture(avatars=True)
    password = secrets.token_urlsafe(20)
    try:
        with tempfile.TemporaryDirectory(prefix="ode-read-receipt-smoke-") as directory:
            root = Path(directory)
            terminal, check = start(executable, root, fixture, password)
            wait_until(terminal, lambda: markers_at(terminal, {0: ["✓ +4"]}),
                       "large public read group was not count-only, was duplicated, or included self/private receipts")
            terminal.send(b"\x0c")
            terminal.paste("Keep receipt draft")
            terminal.send(b"v")
            draft = "Keep receipt draftv"
            check.wait(draft)
            if "Who has read" in terminal.screen.text():
                raise AssertionError("composer v opened reader details instead of editing the draft")
            terminal.read(0.8)
            reads = len(fixture.receipt_posts)
            terminal.click("✓ +4")
            check.wait("Who has read")
            wait_until(terminal, lambda: readers_are(terminal, (BOB, CAROL, DAVE, ERIN)),
                       "right reader panel did not show exactly the public readers' names and Matrix IDs")
            title_x, _ = terminal.screen.locate("Who has read")
            if title_x < terminal.screen.columns // 2:
                raise AssertionError("wide reader details opened a central modal instead of the right contextual panel")
            filter_readers(terminal, "Bob")
            wait_until(terminal, lambda: readers_are(terminal, (BOB,)), "reader name filter did not narrow the panel")
            terminal.send(b"\x1c")  # Raw Ctrl+backslash toggles visibility without discarding context.
            wait_until(terminal, lambda: not members_surface(terminal), "context toggle did not hide Readers")
            terminal.read(0.25)
            terminal.send(b"\x1c")
            wait_until(terminal, lambda: readers_are(terminal, (BOB,)),
                       "context toggle did not restore Readers and its Bob filter")
            terminal.send(b"\x0c")  # Reopening preserves chat focus; Ctrl+L re-enters the filter.
            filter_readers(terminal, "", "Bob")
            wait_until(terminal, lambda: readers_are(terminal, (BOB, CAROL, DAVE, ERIN)), "clearing reader search lost the public group")
            terminal.click("Members")
            wait_until(terminal, lambda: all(user in members_surface(terminal) for user in NAMES),
                       "Members did not switch the right panel back to room members")
            copy_room_id(terminal, check, draft)
            terminal.send(b"\x0bkkv")  # Latest message -> second -> first, then contextual readers.
            check.wait("Who has read")
            wait_until(terminal, lambda: readers_are(terminal, (BOB, CAROL, DAVE, ERIN)), "v did not switch Members back to selected message readers")
            close_readers(terminal)
            check.wait(draft)
            terminal.read(0.3)
            if len(fixture.receipt_posts) != reads:
                raise AssertionError("reader/search/Members controls posted an extra own read receipt")
            print("PASS: large groups show count-only markers; searchable right Readers panel excludes self/private, switches with Members, copies room ID by keyboard, and preserves the draft")

            fixture.public = {BOB: (EVENTS[2], 1_700_000_010_000),
                              **{user: (EVENTS[0], 1_700_000_005_000) for user in (CAROL, DAVE, ERIN)}}
            wait_until(terminal, lambda: markers_at(terminal, {0: ["✓ CC DD EE"], 2: ["✓ BB"]}),
                       "live receipt did not move Bob's marker without duplication")
            terminal.read(0.3)
            reads = len(fixture.receipt_posts)
            terminal.send(b"\x0bkkv")
            check.wait("Who has read")
            wait_until(terminal, lambda: readers_are(terminal, (BOB, CAROL, DAVE, ERIN)), "v did not show cumulative readers for the older message")
            text = reader_surface(terminal)
            if not (text.index("Here") < text.index(NAMES[CAROL]) < text.index("Further ahead") < text.index(NAMES[BOB])):
                raise AssertionError("right panel did not distinguish exact Here markers from Further ahead readers")
            filter_readers(terminal, "@bob:")
            wait_until(terminal, lambda: readers_are(terminal, (BOB,)), "reader Matrix-ID search did not narrow the panel")
            fixture.public = {BOB: (EVENTS[2], 1_700_000_010_000), CAROL: (EVENTS[2], 1_700_000_011_000),
                              **{user: (EVENTS[0], 1_700_000_005_000) for user in (DAVE, ERIN)}}
            terminal.read(0.8)
            if not readers_are(terminal, (BOB,)):
                raise AssertionError("live receipt update lost the active reader search")
            filter_readers(terminal, "", "@bob:")
            wait_until(terminal, lambda: readers_are(terminal, (BOB, CAROL, DAVE, ERIN))
                       and "Further ahead · 2" in reader_surface(terminal),
                       "right reader panel did not update its groups while staying open")
            close_readers(terminal)
            check.wait(draft)
            wait_until(terminal, lambda: markers_at(terminal, {0: ["✓ DD EE"], 2: ["✓ BB CC"]}),
                       "public marker positions did not update to the new exact groups")
            terminal.send(b"\x0bv")
            wait_until(terminal, lambda: readers_are(terminal, (BOB, CAROL)), "latest-message Readers included people who only read the older message")
            close_readers(terminal)
            check.wait(draft)
            terminal.read(0.3)
            if len(fixture.receipt_posts) != reads or fixture.matrix.message_sends:
                raise AssertionError("live reader panel posted a receipt or sent a Matrix message")
            print("PASS: exact markers move live; Here/Further ahead and name/ID filtering update without duplicates, own receipt posts, or sends")

            terminal.resize(80, 36)
            terminal.send(b"\x0bv")
            check.wait("Who has read")
            wait_until(terminal, lambda: "Here · 2" in reader_surface(terminal)
                       and BOB in reader_surface(terminal), "narrow terminal did not open compact reader fallback")
            title_x, title_y = terminal.screen.locate("Who has read")
            if title_x >= terminal.screen.columns // 2 or title_y <= 2:
                raise AssertionError("narrow reader details did not use a compact central fallback")
            # Compact bodies scroll; searching must also expose readers below the initial fold.
            filter_readers(terminal, "Carol")
            wait_until(terminal, lambda: readers_are(terminal, (CAROL,)),
                       "compact reader filter did not expose the matching reader below its initial fold")
            close_readers(terminal)
            check.wait(draft)
            terminal.resize(120, 44)
            quit_cleanly(terminal, check)
            terminal.close()
            terminal = None
            fixture.emit_receipts = False
            logins = dict(fixture.matrix.logins)
            terminal, check = start(executable, root, fixture, password, restore=True)
            wait_until(terminal, lambda: markers_at(terminal, {0: ["✓ DD EE"], 2: ["✓ BB CC"]}),
                       "saved-profile restart lost scoped/unthreaded public receipts without new receipt events")
            terminal.send(b"\x0bv")
            wait_until(terminal, lambda: readers_are(terminal, (BOB, CAROL)), "stored receipts did not hydrate contextual reader names and Matrix IDs")
            close_readers(terminal)
            if fixture.matrix.logins != logins or fixture.matrix.message_sends:
                raise AssertionError("restoring public receipts relogged in or sent a Matrix message")
            if fixture.avatar_requests:
                raise AssertionError("text-only terminal fetched avatars instead of retaining initials")
            quit_cleanly(terminal, check)
            print("PASS: compact fallback preserves draft; stored public markers and contextual readers survive restart without new receipts, relogin, or sends")
    except (OSError, AssertionError, ValueError, KeyError) as error:
        print("FAIL: " + str(error).replace(password, "[redacted]"), file=sys.stderr)
        return 1
    finally:
        if terminal is not None:
            terminal.close()
        fixture.close()
    return 0


def avatar_smoke(executable):
    fixture = ReceiptFixture(avatars=True)
    terminal = None
    password = secrets.token_urlsafe(20)
    kitty = AvatarKitty()
    try:
        with tempfile.TemporaryDirectory(prefix="ode-receipt-avatar-smoke-") as directory:
            root = Path(directory)
            terminal, check = start(executable, root, fixture, password, graphics=True)
            wait_until(terminal, lambda: markers_at(terminal, {0: ["✓ +4"]}), "large avatar group did not stay count-only")
            terminal.read(0.5)
            kitty.update(terminal.output)
            if fixture.avatar_requests or kitty.placements:
                raise AssertionError("count-only receipt group loaded avatars")
            terminal.send(b"\x0c")
            draft = "Keep graphic avatar draft"
            terminal.paste(draft)
            fixture.public = {BOB: (EVENTS[2], 1_700_000_010_000), CAROL: (EVENTS[2], 1_700_000_011_000),
                              **{user: (EVENTS[0], 1_700_000_005_000) for user in (DAVE, ERIN)}}
            graphics_support.wait(terminal, kitty, kitty.avatar_active,
                                  "small receipt group did not render a real Kitty avatar PNG", timeout=30)
            wait_until(terminal, lambda: any(item["id"] == "receipt-avatar-carol" for item in fixture.avatar_requests),
                       "missing avatar fixture did not exercise failed-avatar fallback")
            terminal.read(0.5)
            kitty.update(terminal.output)
            png = next(kitty.pngs[image_id] for image_id, _ in kitty.placements if kitty.images.get(image_id) == (64, 64))
            if png[:8] != b"\x89PNG\r\n\x1a\n" or struct.unpack("!II", png[16:24]) != (64, 64) or png[25] != 6:
                raise AssertionError("rendered avatar is not a normalized 64×64 RGBA PNG")
            left, right = chat_bounds(terminal)
            chat = "\n".join("".join(row[left:right]) for row in terminal.screen.cells[1:-1])
            if not all(initial in chat for initial in ("CC", "DD", "EE")):
                raise AssertionError("missing or failed avatar did not retain its initials fallback")
            expected = {"receipt-avatar-bob": 1, "receipt-avatar-carol": 1}
            counts = {key: sum(item["id"] == key for item in fixture.avatar_requests) for key in expected}
            if counts != expected or not all(item["authorized"] and item["route"] == "thumbnail" for item in fixture.avatar_requests):
                raise AssertionError("avatars made excess requests, bypassed authentication, or fetched original media")
            print("PASS: small receipt groups render authenticated 64×64 RGBA avatar graphics mixed with missing/failed initials; large groups fetch nothing")
            terminal.send(b"\x10")
            check.wait("Command palette")
            graphics_support.wait(terminal, kitty, lambda: not kitty.placements,
                                  "avatar graphics remained above the command palette")
            terminal.send(b"\x1b")
            wait_until(terminal, lambda: "Command palette" not in terminal.screen.text(), "Escape did not close palette")
            graphics_support.wait(terminal, kitty, kitty.avatar_active, "closing palette did not restore avatar graphics")
            if {key: sum(item["id"] == key for item in fixture.avatar_requests) for key in expected} != expected:
                raise AssertionError("avatar modal cleanup refetched media")
            check.wait(draft)
            quit_cleanly(terminal, check)
            terminal.close()
            terminal = None
            fixture.emit_receipts = False
            fixture.bob_avatar_available = False
            logins = dict(fixture.matrix.logins)
            terminal, check = start(executable, root, fixture, password, restore=True, graphics=True)
            kitty = AvatarKitty()
            graphics_support.wait(terminal, kitty, kitty.avatar_active,
                                  "saved-session restart did not restore cached avatar PNG", timeout=30)
            terminal.read(0.8)
            bob = [item for item in fixture.avatar_requests if item["id"] == "receipt-avatar-bob"]
            carol = [item for item in fixture.avatar_requests if item["id"] == "receipt-avatar-carol"]
            if len(bob) != 1 or len(carol) > 2 or fixture.matrix.logins != logins or fixture.matrix.message_sends:
                raise AssertionError("cached avatar restart refetched unavailable Bob, retried failed avatars excessively, relogged in, or sent a message")
            quit_cleanly(terminal, check)
            print("PASS: avatar placements hide/restore around modals and cached PNG survives restart without a new successful-avatar request or relogin")
        return 0
    except (OSError, AssertionError, ValueError, KeyError) as error:
        print("FAIL: " + (str(error) + "\nSynthetic avatar requests: " + repr(fixture.avatar_requests)).replace(password, "[redacted]"), file=sys.stderr)
        return 1
    finally:
        if terminal is not None:
            terminal.close()
        fixture.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", nargs="?", type=Path,
                        default=Path(__file__).resolve().parent.parent / "target/debug/ode")
    parser.add_argument("--avatars-only", action="store_true", help="only run Kitty avatar rendering/cache/fallback regressions")
    args = parser.parse_args()
    executable = args.executable.resolve()
    if not args.avatars_only:
        result = smoke(executable)
        if result:
            return result
    return avatar_smoke(executable)


if __name__ == "__main__":
    raise SystemExit(main())
