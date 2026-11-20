#!/usr/bin/env python3
"""Check native Kitty placement cleanup against synthetic localhost Matrix images."""
import argparse
import base64
import importlib.util
import re
import secrets
import struct
import sys
import tempfile
import termios
import time
from pathlib import Path

SPEC = importlib.util.spec_from_file_location("ode_login_smoke", Path(__file__).with_name("smoke-login.py"))
login = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(login)


class Kitty:
    """Track terminal graphics state, including chunked PNGs and reused image IDs."""
    COMMAND = re.compile(rb"\x1b_G([^\x1b]*?)\x1b\\")

    def __init__(self):
        self.offset = 0
        self.upload = None
        self.images = {}
        self.placements = {}
        self.events = []

    def update(self, output):
        for match in self.COMMAND.finditer(output, self.offset):
            self.offset = match.end()
            header, _, payload = match.group(1).partition(b";")
            values = dict(part.split(b"=", 1) for part in header.split(b",") if b"=" in part)
            action = values.get(b"a")
            if action == b"t":
                self.upload = (values, bytearray())
            if action == b"t" or (action is None and self.upload is not None and payload):
                metadata, data = self.upload
                data.extend(base64.b64decode(payload))
                if values.get(b"m", b"0") == b"0":
                    image_id = int(metadata[b"i"])
                    if metadata.get(b"f") == b"100":
                        if data[:8] != b"\x89PNG\r\n\x1a\n":
                            raise AssertionError("native Kitty PNG transmission has no PNG header")
                        dimensions = struct.unpack("!II", data[16:24])
                    else:
                        dimensions = (int(metadata[b"s"]), int(metadata[b"v"]))
                    self.images[image_id] = dimensions
                    self.events.append(("upload", image_id, dimensions))
                    self.upload = None
            elif action == b"p":
                image_id = int(values[b"i"])
                placement_id = int(values.get(b"p", b"0"))
                if image_id not in self.images:
                    raise AssertionError("native Kitty placement references an unknown image")
                self.placements[(image_id, placement_id)] = dict(values)
                self.events.append(("place", image_id, self.images[image_id]))
            elif action == b"d":
                image_id = int(values[b"i"]) if b"i" in values else None
                placement_id = int(values[b"p"]) if b"p" in values else None
                for key in list(self.placements):
                    if (image_id is None or key[0] == image_id) and (placement_id is None or key[1] == placement_id):
                        del self.placements[key]
                if values.get(b"d") == b"I" and image_id is not None:
                    self.images.pop(image_id, None)
                self.events.append(("delete", image_id, placement_id))

    def active(self):
        return [self.images[key[0]] for key in self.placements]

    def geometry(self):
        fields = (b"x", b"y", b"w", b"h", b"c", b"r")
        return sorted((key, tuple(values.get(field) for field in fields))
                      for key, values in self.placements.items())


def wait(terminal, kitty, predicate, description, timeout=15):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        terminal.read(0.05)
        kitty.update(terminal.output)
        if predicate():
            return
        if terminal.process.poll() is not None:
            break
    raise AssertionError(f"{description}; active={kitty.active()!r}, events={kitty.events[-12:]!r}\n{terminal.screen.text()}")


def smoke(executable):
    terminal = None
    password = secrets.token_urlsafe(20)
    fixture = login.MockMatrix(images=True)
    kitty = Kitty()
    thumbnail = (32, 16)
    original = (1600, 1200)
    try:
        with tempfile.TemporaryDirectory(prefix="ode-kitty-images-") as temporary:
            root = Path(temporary)
            login.isolate_directories(root)
            terminal = login.pty_support.DemoPty(executable, columns=120, rows=44,
                arguments=["--login", "-C", str(root / "config")],
                extra_env={"OPENTUI_IMAGE_PROTOCOL": "kitty"})
            check = login.LoginSmoke(terminal, password)
            check.wait("Matrix ID")
            check.field("Matrix ID", "@alice:example.invalid")
            check.connection_settings()
            check.field("Homeserver", fixture.url)
            check.account_name("alice")
            check.click_last("Continue")
            check.password_step()
            check.field("Password", password, replace=False)
            check.click_last("Sign in")
            check.wait("Retry image", timeout=30)
            check.click_last("Retry image")
            wait(terminal, kitty, lambda: thumbnail in kitty.active(), "inline Kitty thumbnail did not become placed")
            if fixture.image_requests != [True, True]:
                raise AssertionError("thumbnail retry did not make exactly two authenticated fixture requests")
            print("PASS: native Kitty output uploads and places the inline thumbnail")
            terminal.send(b"\x0c")
            terminal.paste("Keep Kitty inspection draft")
            kitty.update(terminal.output)
            inline_ids = {key[0] for key in kitty.placements}
            start = len(kitty.events)
            terminal.send(b"\x10")
            check.wait("Command palette")
            wait(terminal, kitty, lambda: not kitty.placements, "palette left an inline Kitty placement active")
            if not inline_ids.issubset({event[1] for event in kitty.events[start:] if event[0] == "delete"}):
                raise AssertionError("palette did not explicitly delete the previous inline Kitty image IDs")
            print("PASS: opening a cell-based overlay deletes the inline terminal graphics placement")
            terminal.send(b"\x1b")
            check.wait("Keep Kitty inspection draft")
            wait(terminal, kitty, lambda: thumbnail in kitty.active(), "closing the palette did not restore its inline image")
            print("PASS: closing the overlay restores the cached inline Kitty placement")

            terminal.click("fixture-preview.png")
            check.wait("View image")
            kitty.update(terminal.output)
            inline_ids = {key[0] for key in kitty.placements}
            start = len(kitty.events)
            terminal.click("View image")
            check.wait("Esc close")
            wait(terminal, kitty, lambda: original in kitty.active(), "viewer original did not become a native Kitty placement")
            deleted = {event[1] for event in kitty.events[start:] if event[0] == "delete"}
            if not inline_ids.issubset(deleted):
                raise AssertionError("viewer did not delete inline image IDs before presenting its original")
            if thumbnail in kitty.active():
                raise AssertionError("viewer retained an active inline thumbnail placement")
            print("PASS: opening the original deletes the old inline placement, including when image IDs are reused")
            center = (terminal.screen.columns // 2, terminal.screen.rows // 2)
            terminal.send(f"\x1b[<64;{center[0] + 1};{center[1] + 1}M".encode())
            check.wait("2× fit")
            terminal.read(0.2)
            kitty.update(terminal.output)
            before_drag = kitty.geometry()
            dragged = (center[0] - 12, center[1] - 7)
            terminal.send((f"\x1b[<0;{center[0] + 1};{center[1] + 1}M"
                           f"\x1b[<32;{dragged[0] + 1};{dragged[1] + 1}M").encode())
            terminal.read(0.3)
            kitty.update(terminal.output)
            if kitty.geometry() == before_drag:
                raise AssertionError("raw SGR drag did not change the visible Kitty source rectangle")
            close_x, close_y = terminal.screen.locate("Close")
            terminal.send((f"\x1b[<32;{close_x + 1};{close_y + 1}M"
                           f"\x1b[<0;{close_x + 1};{close_y + 1}m").encode())
            terminal.read(0.2)
            kitty.update(terminal.output)
            if "Esc close" not in terminal.screen.text() or not kitty.placements:
                raise AssertionError("releasing a drag over Close accidentally activated it")
            released = kitty.geometry()
            terminal.send(f"\x1b[<32;{dragged[0] - 2};{dragged[1] - 1}M".encode())
            terminal.read(0.2)
            kitty.update(terminal.output)
            if kitty.geometry() != released:
                raise AssertionError("motion after release kept panning the Kitty image")
            terminal.send(f"\x1b[<65;{center[0] + 1};{center[1] + 1}M".encode())
            terminal.read(0.3)
            kitty.update(terminal.output)
            if "2× fit" in terminal.screen.text():
                raise AssertionError("raw SGR wheel down did not return the viewer to fit")
            print("PASS: raw SGR wheel zooms, dragging changes Kitty crop, and outside release does not activate Close")
            for keys in (b"+", b"\x1b[C\x1b[B\x1b[6~", b"0"):
                terminal.send(keys)
                terminal.read(0.3)
                kitty.update(terminal.output)
                if thumbnail in kitty.active():
                    raise AssertionError("zoom/pan restored an inline thumbnail behind the viewer")
            terminal.resize(100, 38)
            kitty.update(terminal.output)
            if thumbnail in kitty.active() or any(event[0] == "upload" and event[2] == thumbnail for event in kitty.events[start:]):
                raise AssertionError("inline thumbnail was retransmitted while the viewer was open")
            if not kitty.placements:
                raise AssertionError("viewer image disappeared during zoom/pan/resize")
            print("PASS: zoom, pan, fit, and resize never retransmit or retain inline graphics behind the viewer")
            terminal.send(b"\x1b")
            check.wait("Keep Kitty inspection draft")
            wait(terminal, kitty, lambda: kitty.active() and all(size == thumbnail for size in kitty.active()),
                 "closing the viewer did not remove the original and restore only inline graphics")
            if fixture.image_requests != [True, True] or fixture.original_image_requests != [True]:
                raise AssertionError("modal cleanup redownloaded a thumbnail or original")
            print("PASS: closing the viewer removes its placement and restores inline graphics without downloading")
            terminal.send(b"\x11")
            deadline = time.monotonic() + 6
            while terminal.process.poll() is None and time.monotonic() < deadline:
                terminal.read(0.05)
            terminal.read(0.1)
            check.masked()
            if terminal.process.poll() != 0 or termios.tcgetattr(terminal.slave) != terminal.before:
                raise AssertionError("Kitty regression did not restore the terminal")
            print("PASS: Kitty regression exits cleanly and restores terminal settings")
    except (OSError, AssertionError, ValueError, KeyError) as error:
        print("FAIL: " + str(error).replace(password, "[redacted]"), file=sys.stderr)
        return 1
    finally:
        if terminal is not None:
            terminal.close()
        fixture.close()
    return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", nargs="?", type=Path, default=Path(__file__).resolve().parent.parent / "target/debug/ode")
    args = parser.parse_args()
    return smoke(args.executable.resolve())


if __name__ == "__main__":
    raise SystemExit(main())
