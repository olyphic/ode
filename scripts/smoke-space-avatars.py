#!/usr/bin/env python3
"""Exercise real Matrix Space avatars and sidebar clipping in isolated terminal sessions."""
import argparse
import importlib.util
import io
import json
from pathlib import Path
import re
import secrets
import sys
import tempfile

SPEC = importlib.util.spec_from_file_location("ode_space_receipts", Path(__file__).with_name("smoke-read-receipts.py"))
receipts = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(receipts)


class SpaceFixture:
    def __init__(self):
        self.receipts = receipts.ReceiptFixture(avatars=True)
        self.receipts.public = {receipts.BOB: (receipts.EVENTS[2], 1_700_000_010_000),
                               receipts.CAROL: (receipts.EVENTS[0], 1_700_000_005_000)}
        self.matrix = self.receipts.matrix
        fixture = self
        base = self.matrix.server.RequestHandlerClass

        class Handler(base):
            def respond(self):
                if not receipts.login.urlsplit(self.path).path.endswith("/sync"):
                    return super().respond()
                original, buffered = self.wfile, io.BytesIO()
                try:
                    self.wfile = buffered
                    super().respond()
                finally:
                    self.wfile = original
                headers, body = buffered.getvalue().split(b"\r\n\r\n", 1)
                response = json.loads(body)
                rooms = response["rooms"]["join"]
                for event in rooms["!alice:example.invalid"]["state"]["events"]:
                    if event["type"] == "m.room.name":
                        event["content"]["name"] = "00 Lobby"
                rooms.update(fixture.rooms())
                data = json.dumps(response).encode()
                headers = re.sub(rb"(?im)^Content-Length: \d+", b"Content-Length: " + str(len(data)).encode(), headers)
                try:
                    original.write(headers + b"\r\n\r\n" + data)
                except (BrokenPipeError, ConnectionResetError):
                    pass

        self.matrix.server.RequestHandlerClass = Handler

    @staticmethod
    def room(room_id, name, text, space=False, avatar=None, children=()):
        def event(kind, content, key=None):
            item = {"type": kind, "content": content, "event_id": "$" + room_id[1:].split(":")[0] + "-" + kind,
                    "sender": receipts.ALICE, "origin_server_ts": 1_700_000_000_000}
            if key is not None:
                item["state_key"] = key
                item["event_id"] += "-" + key.replace(":", "-")
            return item
        creation = {"creator": receipts.ALICE, "room_version": "10"}
        if space:
            creation["type"] = "m.space"
        state = [event("m.room.create", creation, ""), event("m.room.name", {"name": name}, ""),
                 event("m.room.member", {"membership": "join", "displayname": "Alice Account"}, receipts.ALICE)]
        if avatar:
            state.append(event("m.room.avatar", {"url": avatar}, ""))
        state.extend(event("m.space.child", {"via": ["example.invalid"]}, child) for child in children)
        return {"state": {"events": state},
                "timeline": {"events": [event("m.room.message", {"msgtype": "m.text", "body": text})],
                             "limited": False, "prev_batch": "t0"},
                "summary": {"m.joined_member_count": 1},
                "unread_notifications": {"notification_count": 0, "highlight_count": 0}}

    def rooms(self):
        child = "!atlas-child:example.invalid"
        # More rows than the entire terminal height guarantees that End/Home exercise scrolling
        # even if footer/layout spacing changes and the list gains several visible rows.
        gallery = [f"!gallery-{index:02}:example.invalid" for index in range(40)]
        result = {
            "!atlas:example.invalid": self.room("!atlas:example.invalid", "Atlas", "Atlas space description", True,
                receipts.AVATARS[receipts.BOB], ("!alice:example.invalid", child)),
            child: self.room(child, "Atlas chat", "Atlas child conversation"),
            "!broken:example.invalid": self.room("!broken:example.invalid", "Broken", "Broken space description", True,
                receipts.AVATARS[receipts.CAROL]),
            "!cedar:example.invalid": self.room("!cedar:example.invalid", "Cedar", "Cedar space description", True),
            "!gallery:example.invalid": self.room("!gallery:example.invalid", "Gallery", "Gallery space description", True,
                children=gallery),
            "!zenith:example.invalid": self.room("!zenith:example.invalid", "Zenith", "Zenith space description", True,
                receipts.AVATARS[receipts.BOB]),
        }
        result.update({room_id: self.room(room_id, f"Gallery {index:02}", f"Gallery child conversation {index:02}")
                       for index, room_id in enumerate(gallery)})
        return result

    def close(self):
        self.receipts.close()


class SpaceKitty(receipts.AvatarKitty):
    """Follow cursor-positioned Kitty placements to validate actual sidebar clipping."""
    def __init__(self, columns=120, rows=44):
        super().__init__()
        self.cursor = receipts.login.pty_support.Screen(columns, rows)
        self.geometry_offset = 0
        self.bounds = {}
        self.viewport_top = None

    def resize(self, columns, rows):
        self.cursor.resize(columns, rows)

    def update(self, output):
        for match in self.COMMAND.finditer(output, self.geometry_offset):
            self.cursor.feed(output[self.geometry_offset:match.start()])
            header = match.group(1).partition(b";")[0]
            values = dict(part.split(b"=", 1) for part in header.split(b",") if b"=" in part)
            if values.get(b"a") == b"p":
                key = (int(values[b"i"]), int(values.get(b"p", b"0")))
                self.bounds[key] = (self.cursor.x, self.cursor.y, int(values[b"c"]), int(values[b"r"]))
            elif values.get(b"a") == b"d":
                for key in list(self.bounds):
                    if ((b"i" not in values or key[0] == int(values[b"i"]))
                            and (b"p" not in values or key[1] == int(values[b"p"]))):
                        del self.bounds[key]
            self.geometry_offset = match.end()
        super().update(output)


def sidebar(terminal):
    left, _ = receipts.chat_bounds(terminal)
    if left <= 1:
        return ""
    return "\n".join("".join(row[1:left - 1]) for row in terminal.screen.cells[1:-1])


def sidebar_line(terminal, name):
    return next((row for row in sidebar(terminal).splitlines() if name in row), "")


def clipped(terminal, kitty):
    kitty.update(terminal.output)
    right = receipts.chat_bounds(terminal)[0] - 1
    if right <= 0:
        return not any(x < 30 for x, _, _, _ in kitty.bounds.values())
    try:
        kitty.viewport_top = terminal.screen.locate("Search rooms…")[1] + 2
    except AssertionError:
        pass  # The same field holds a query while filtering; its viewport remains in place.
    bottom = terminal.screen.locate("+ Join a room")[1] - 1
    if kitty.viewport_top is None:
        return False
    for key in kitty.placements:
        x, y, width, height = kitty.bounds[key]
        if x < right and not (x >= 1 and x + width <= right and y >= kitty.viewport_top and y + height <= bottom):
            return False
    return True


def sidebar_placements(terminal, kitty):
    right = receipts.chat_bounds(terminal)[0] - 1
    return [key for key in kitty.placements if kitty.bounds[key][0] < right]


def click_disclosure(terminal, name):
    x, y = terminal.screen.locate(name)
    prefix = "".join(terminal.screen.cells[y][:x])
    control = max(prefix.rfind("+"), prefix.rfind("−"))
    if control < 0:
        raise AssertionError("Space row has no disclosure control: " + name)
    terminal.send(f"\x1b[<0;{control + 1};{y + 1}M\x1b[<0;{control + 1};{y + 1}m".encode())
    terminal.read(0.1)


def counts(fixture):
    return {name: sum(item["id"] == "receipt-avatar-" + name for item in fixture.receipts.avatar_requests)
            for name in ("bob", "carol")}


def fallback_labels(terminal):
    return all(initial in sidebar_line(terminal, name).partition(name)[0]
               for name, initial in (("Broken", "B"), ("Cedar", "C")))


def run_case(executable, root, graphics):
    fixture = SpaceFixture()
    terminal = None
    password = secrets.token_urlsafe(20)
    kitty = SpaceKitty()
    try:
        terminal, check = receipts.start(executable, root, fixture.receipts, password, graphics=graphics)
        receipts.wait_until(terminal, lambda: "Atlas chat" in sidebar(terminal) and "Cedar" in sidebar(terminal),
                            "real joined Spaces and child rooms did not appear")
        terminal.send(b"\x0a")
        draft = "Keep Space avatar draft"
        terminal.paste(draft)
        if graphics:
            receipts.graphics_support.wait(terminal, kitty,
                lambda: kitty.avatar_active() and bool(sidebar_placements(terminal, kitty)),
                "Space room avatar did not render a real Kitty PNG", timeout=30)
            receipts.wait_until(terminal, lambda: fallback_labels(terminal), "missing/failed Space avatar did not retain initials")
            terminal.read(0.6)
            kitty.update(terminal.output)
            if counts(fixture) != {"bob": 1, "carol": 1}:
                raise AssertionError("sidebar and read avatars did not deduplicate their shared media sources")
            if not clipped(terminal, kitty):
                raise AssertionError("initial Space graphics escaped the sidebar viewport")
            _, atlas_y = terminal.screen.locate("Atlas")
            if not any(kitty.bounds[key][1] == atlas_y for key in sidebar_placements(terminal, kitty)):
                raise AssertionError("avatar is not aligned beside the Space name/disclosure")
            print("PASS: real Space avatar PNG aligns with its disclosure/name, missing/failed avatars use initials, and read/sidebar sources share one authenticated fetch")
        else:
            receipts.wait_until(terminal, lambda: fallback_labels(terminal), "text terminal lost Space initials")
            terminal.read(0.5)
            if fixture.receipts.avatar_requests:
                raise AssertionError("text-only Space rows loaded avatar media")

        for closed in (True, False, True, False):
            if closed:
                terminal.click("Atlas")
            else:
                click_disclosure(terminal, "Atlas")
            receipts.wait_until(terminal, lambda: ("Atlas chat" not in sidebar(terminal)) == closed,
                                "Space row/disclosure activation did not toggle exactly once")
            check.wait(receipts.ANCHORS[2])
            check.wait(draft)
        terminal.click("Atlas chat")
        check.wait("Atlas child conversation")
        terminal.click("00 Lobby")
        check.wait(receipts.ANCHORS[2])
        check.wait(draft)
        if graphics:
            receipts.graphics_support.wait(terminal, kitty,
                lambda: bool(sidebar_placements(terminal, kitty)) and clipped(terminal, kitty),
                "returning to chat lost its visible Space avatar")
        print("PASS: Space row/disclosure clicks toggle once and child-room navigation restores the conversation draft")

        if graphics:
            terminal.send(b"\x00\x1b[F")  # Rooms, End: actual sidebar scroll to offscreen Space.
            check.wait("Zenith")
            receipts.graphics_support.wait(terminal, kitty,
                lambda: bool(sidebar_placements(terminal, kitty)) and clipped(terminal, kitty),
                "newly visible Space did not render a clipped avatar after End")
            if "Atlas chat" in sidebar(terminal):
                raise AssertionError("long Space children did not actually scroll out of the viewport\n" + terminal.screen.text())
            terminal.send(b"\x1b[H")
            check.wait("Atlas chat")
            receipts.graphics_support.wait(terminal, kitty,
                lambda: bool(sidebar_placements(terminal, kitty)) and clipped(terminal, kitty),
                "Home did not restore the visible Space avatar inside the viewport")
            terminal.send(b"/")
            terminal.paste("Cedar")
            receipts.wait_until(terminal, lambda: "Cedar" in sidebar(terminal) and "Atlas" not in sidebar(terminal),
                                "Space filter did not narrow native rows")
            receipts.graphics_support.wait(terminal, kitty, lambda: not sidebar_placements(terminal, kitty),
                                          "filter retained hidden Space avatar placements")
            terminal.send(b"\x1b")
            check.wait("Atlas chat")
            kitty.resize(76, 28)
            terminal.resize(76, 28)
            receipts.wait_until(terminal, lambda: clipped(terminal, kitty), "compact resize put avatar graphics over sidebar edges")
            kitty.resize(120, 44)
            terminal.resize(120, 44)
            check.wait("Gallery")
            terminal.click("Gallery")
            check.wait("Zenith")
            if "Gallery 00" in sidebar(terminal):
                raise AssertionError("collapsing long Space failed to hide its child rows")
            receipts.graphics_support.wait(terminal, kitty,
                lambda: len(sidebar_placements(terminal, kitty)) >= 2 and clipped(terminal, kitty),
                "two visible Spaces sharing an avatar did not both render after collapse")
            terminal.click("Spaces")
            receipts.wait_until(terminal, lambda: "Atlas" not in sidebar(terminal), "Spaces group did not collapse")
            receipts.graphics_support.wait(terminal, kitty, lambda: not sidebar_placements(terminal, kitty),
                                          "collapsed Space group left avatars in the sidebar")
            terminal.click("Spaces")
            check.wait("Atlas chat")
            receipts.graphics_support.wait(terminal, kitty,
                lambda: len(sidebar_placements(terminal, kitty)) >= 2 and clipped(terminal, kitty),
                "reopening Spaces did not restore both visible cached avatars")
            terminal.send(b"\x10")
            check.wait("Command palette")
            receipts.graphics_support.wait(terminal, kitty, lambda: not kitty.placements, "Space/read avatars remained above a modal")
            terminal.send(b"\x1b")
            receipts.wait_until(terminal, lambda: "Command palette" not in terminal.screen.text(), "Escape did not close palette")
            receipts.graphics_support.wait(terminal, kitty, kitty.avatar_active, "closing modal did not restore cached avatar graphics")
            check.wait(draft)
            if counts(fixture) != {"bob": 1, "carol": 1}:
                raise AssertionError("scroll/filter/resize/collapse/modal caused redundant avatar requests")
            print("PASS: long native Space rows scroll/filter/resize/collapse with clipped graphics; modals hide/restore images without refetch")
        if fixture.matrix.message_sends:
            raise AssertionError("Space avatar navigation sent a Matrix message")
        receipts.quit_cleanly(terminal, check)
        terminal.close()
        terminal = None
        if graphics:
            fixture.receipts.bob_avatar_available = False
            fixture.receipts.emit_receipts = False
            logins = dict(fixture.matrix.logins)
            terminal, check = receipts.start(executable, root, fixture.receipts, password, restore=True, graphics=True)
            kitty = SpaceKitty()
            receipts.graphics_support.wait(terminal, kitty,
                lambda: kitty.avatar_active() and bool(sidebar_placements(terminal, kitty)),
                "Space avatar cache did not survive saved-profile restart", timeout=30)
            terminal.read(0.8)
            if counts(fixture)["bob"] != 1 or counts(fixture)["carol"] > 2 or fixture.matrix.logins != logins:
                raise AssertionError("Space restart refetched unavailable avatar, retried failed media excessively, or relogged in")
            if not clipped(terminal, kitty):
                raise AssertionError("restored Space avatar escaped clipping")
            receipts.quit_cleanly(terminal, check)
            print("PASS: shared Space/read avatar PNG cache survives process restart with original endpoint unavailable and no relogin")
        else:
            if fixture.receipts.avatar_requests:
                raise AssertionError("text-only Space interaction fetched avatar media")
            print("PASS: text-only Space rows keep initials without avatar requests and restore terminal settings")
    except (OSError, AssertionError, ValueError, KeyError) as error:
        raise AssertionError((str(error) + "\nSynthetic avatar requests: " + repr(fixture.receipts.avatar_requests)).replace(password, "[redacted]")) from None
    finally:
        if terminal is not None:
            terminal.close()
        fixture.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", nargs="?", type=Path,
                        default=Path(__file__).resolve().parent.parent / "target/debug/ode")
    args = parser.parse_args()
    try:
        with tempfile.TemporaryDirectory(prefix="ode-space-avatar-smoke-") as directory:
            root = Path(directory)
            run_case(args.executable.resolve(), root / "graphics", True)
            run_case(args.executable.resolve(), root / "text", False)
    except (OSError, AssertionError) as error:
        print("FAIL: " + str(error), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
