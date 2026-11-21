#!/usr/bin/env python3
"""Exercise native video playback with synthetic localhost Matrix media in an isolated PTY.

Uses the checked-in tiny H.264/AAC fixtures; no ffmpeg, Matrix account, or external
player is needed. Open externally is inspected but never activated.
"""
import argparse
import importlib.util
import io
import json
from pathlib import Path
import re
import secrets
import shutil
import shlex
import stat
import sys
import tempfile
import termios
import time

SPEC = importlib.util.spec_from_file_location("ode_kitty_smoke", Path(__file__).with_name("smoke-graphics-support.py"))
graphics = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(graphics)
login = graphics.login


class VideoKitty(graphics.Kitty):
    """Retain upload formats: encoded PNG posters use 100; native video uses 24/32."""

    def __init__(self):
        super().__init__()
        self.formats = {}
        self.pending_format = None

    def update(self, output):
        for match in self.COMMAND.finditer(output, self.offset):
            header, _, payload = match.group(1).partition(b";")
            values = dict(part.split(b"=", 1) for part in header.split(b",") if b"=" in part)
            action = values.get(b"a")
            if action == b"t":
                self.pending_format = (int(values[b"i"]), int(values.get(b"f", b"32")))
            if (action == b"t" or (action is None and payload)) and self.pending_format is not None:
                if values.get(b"m", b"0") == b"0":
                    image_id, encoding = self.pending_format
                    self.formats[image_id] = encoding
                    self.pending_format = None
            elif action == b"d" and values.get(b"d") == b"I" and b"i" in values:
                self.formats.pop(int(values[b"i"]), None)
        super().update(output)

    def png_active(self, dimensions=(64, 32)):
        return any(self.formats.get(image_id) == 100 and self.images.get(image_id) == dimensions
                   for image_id, _ in self.placements)

    def native_active(self):
        return any(self.formats.get(image_id) in (24, 32) and video_frame(self.images[image_id])
                   for image_id, _ in self.placements)


def content(filename, data, thumbnail=False, declared_size=None):
    info = {"w": 64, "h": 32, "duration": 8000, "size": len(data) if declared_size is None else declared_size,
            "mimetype": "video/quicktime" if filename.endswith(".mov") else "video/mp4"}
    if thumbnail:
        info.update({"thumbnail_url": "mxc://example.invalid/video-thumbnail",
                     "thumbnail_info": {"w": 32, "h": 16, "mimetype": "image/png",
                                        "size": len(login.fixture_png())}})
    return {"msgtype": "m.video", "body": filename, "url": "mxc://example.invalid/video-original", "info": info}


def start(executable, root, fixture, password, restore=False, extra_env=None):
    if not restore:
        login.isolate_directories(root)
    temporary = root / "tmp"
    temporary.mkdir(exist_ok=True)
    env = {"OPENTUI_IMAGE_PROTOCOL": "kitty", "TMPDIR": str(temporary)}
    env.update(extra_env or {})
    terminal = login.pty_support.DemoPty(executable, columns=120, rows=44,
        arguments=(["--login"] if not restore else []) + ["-C", str(root / "config")], extra_env=env)
    check = login.LoginSmoke(terminal, password)
    try:
        if not restore:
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
        return terminal, check
    except BaseException:
        terminal.close()
        raise


def video_frame(dimensions):
    # Native display-aspect rounding can produce 63 pixels from the 64-pixel source.
    return dimensions[0] in (63, 64) and dimensions[1] == 32


def uploaded(kitty):
    return sum(event[0] == "upload" and video_frame(event[2]) for event in kitty.events)


def add_detour_room(fixture):
    """Adapt only this fixture's sync response; keep the shared mock unchanged."""
    base = fixture.server.RequestHandlerClass

    class TwoRooms(base):
        def respond(self):
            if not login.urlsplit(self.path).path.endswith("/sync"):
                return super().respond()
            original, buffered = self.wfile, io.BytesIO()
            try:
                self.wfile = buffered
                super().respond()
            finally:
                self.wfile = original
            headers, body = buffered.getvalue().split(b"\r\n\r\n", 1)
            response = json.loads(body)
            token = self.headers.get("Authorization", "").removeprefix("Bearer ")
            user = fixture.tokens.get(token, "@alice:example.invalid")
            def event(kind, content, key=None):
                result = {"type": kind, "content": content, "sender": user,
                          "event_id": "$detour-" + kind, "origin_server_ts": 1_700_000_000_001}
                if key is not None:
                    result["state_key"] = key
                return result
            response["rooms"]["join"]["!poster-detour:example.invalid"] = {
                "state": {"events": [event("m.room.create", {"creator": user, "room_version": "10"}, ""),
                    event("m.room.name", {"name": "Poster detour"}, ""),
                    event("m.room.member", {"membership": "join", "displayname": "Alice"}, user)]},
                "timeline": {"events": [event("m.room.message", {"msgtype": "m.text", "body": "Detour conversation without video"})],
                             "limited": False, "prev_batch": "t0"},
                "summary": {"m.joined_member_count": 1},
                "unread_notifications": {"notification_count": 0, "highlight_count": 0}}
            data = json.dumps(response).encode()
            headers = re.sub(rb"(?im)^Content-Length: \d+", b"Content-Length: " + str(len(data)).encode(), headers)
            try:
                original.write(headers + b"\r\n\r\n" + data)
            except (BrokenPipeError, ConnectionResetError):
                pass

    fixture.server.RequestHandlerClass = TwoRooms


def click_poster(terminal):
    # The inline image occupies the area between its filename and Play row. Using their actual
    # painted positions avoids fixed terminal coordinates and exercises the image, not Play.
    x, top = terminal.screen.locate("persistent-poster.mov")
    _, bottom = terminal.screen.locate("▶ Play")
    if bottom - top < 4:
        raise AssertionError("video poster did not reserve a clickable picture area")
    y = (top + bottom) // 2
    terminal.send(f"\x1b[<0;{x + 16};{y + 1}M\x1b[<0;{x + 16};{y + 1}m".encode())
    terminal.read(0.1)


def persistent_poster(executable, root, data):
    if not shutil.which("ffmpeg"):
        print("SKIP: persistent generated poster needs optional ffmpeg; native fallback is tested separately")
        return
    filename = "persistent-poster.mov"
    fixture = login.MockMatrix(extra_messages=[content(filename, data, declared_size=15 * 1024 * 1024)],
                               media={"video-original": ("video/quicktime", data)})
    add_detour_room(fixture)
    terminal = None
    password = secrets.token_urlsafe(20)
    kitty = VideoKitty()
    try:
        terminal, check = start(executable, root, fixture, password)
        check.wait(filename)
        graphics.wait(terminal, kitty, kitty.png_active,
                      "15 MiB no-thumbnail MOV did not generate a PNG poster before Play", timeout=30)
        terminal.read(0.3)
        kitty.update(terminal.output)
        frames = uploaded(kitty)
        terminal.read(0.8)
        kitty.update(terminal.output)
        if uploaded(kitty) != frames or fixture.media_requests["video-original"] != [True]:
            raise AssertionError("generated poster played automatically or fetched the original more than once; "
                                 + f"uploads={frames}->{uploaded(kitty)}, requests={fixture.media_requests['video-original']!r}, formats={kitty.formats!r}")
        print("PASS: 15 MiB no-thumbnail MOV shows a generated PNG first frame before Play without autoplay")
        terminal.send(b"\x0c")
        terminal.paste("Keep persistent poster draft")
        terminal.click("Poster detour")
        check.wait("Detour conversation without video")
        graphics.wait(terminal, kitty, lambda: not kitty.placements, "video graphics remained in another room")
        terminal.click("Mock Alice")
        check.wait(filename)
        graphics.wait(terminal, kitty, kitty.png_active, "returning to the room lost its generated poster")
        check.wait("Keep persistent poster draft")
        if fixture.media_requests["video-original"] != [True]:
            raise AssertionError("returning to the room downloaded the video again")
        print("PASS: room change and return restore the cached PNG poster and unsent draft without another download")
        quit_cleanly(terminal, check, root)
        terminal.close()
        terminal = None
        origin = fixture.media.pop("video-original")  # Any accidental original fetch now returns invalid video JSON.
        requests = sum(item["path"].endswith("/video-original") for item in fixture.media_transactions)
        logins = dict(fixture.logins)
        terminal, check = start(executable, root, fixture, password, restore=True)
        kitty = VideoKitty()  # Fresh output tracker cannot mistake old pixels for a persistent cache hit.
        check.wait(filename)
        graphics.wait(terminal, kitty, kitty.png_active,
                      "saved-profile restart did not restore PNG poster with original endpoint unavailable", timeout=30)
        terminal.read(0.5)
        if (sum(item["path"].endswith("/video-original") for item in fixture.media_transactions) != requests
                or fixture.logins != logins or list((root / "tmp").glob("ode-video-*"))):
            raise AssertionError("persistent PNG poster required original video, a playback tempfile, or another login")
        print("PASS: fresh-process saved-session restart restores PNG poster without original endpoint, playback tempfile, or relogin")
        fixture.media["video-original"] = origin
        terminal.send(b"\x0c")
        terminal.paste("Cached poster playback draft")
        before = uploaded(kitty)
        click_poster(terminal)
        check.wait("Open externally")
        graphics.wait(terminal, kitty, lambda: uploaded(kitty) >= before + 2,
                      "clicking cached PNG preview did not start native video frames")
        terminal.send(b"\x1b")
        graphics.wait(terminal, kitty, kitty.png_active, "closing video did not restore cached poster")
        before = uploaded(kitty)
        terminal.send(b"\r")  # Closing restores the focused preview; Enter should activate that same image.
        check.wait("Open externally")
        graphics.wait(terminal, kitty, lambda: uploaded(kitty) >= before + 2,
                      "Enter on cached PNG preview did not reopen the native player")
        terminal.send(b"\x1b")
        check.wait("Cached poster playback draft")
        if fixture.media_requests["video-original"] != [True, True]:
            raise AssertionError("manual playback did not make exactly one new authenticated original fetch")
        quit_cleanly(terminal, check, root)
        print("PASS: cached PNG supports pointer and focused Enter playback, preserving drafts and terminal cleanup")
    except (OSError, AssertionError, ValueError, KeyError) as error:
        raise AssertionError(str(error).replace(password, "[redacted]")) from None
    finally:
        if terminal is not None:
            terminal.close()
        fixture.close()


def no_ffmpeg_poster(executable, root, data):
    filename = "native-fallback.mov"
    fixture = login.MockMatrix(extra_messages=[content(filename, data, declared_size=15 * 1024 * 1024)],
                               media={"video-original": ("video/quicktime", data)})
    terminal = None
    password = secrets.token_urlsafe(20)
    try:
        shim = root / "empty-path"
        shim.mkdir(parents=True)
        marker = root / "ffmpeg-invoked"
        command = shim / "ffmpeg"
        command.write_text("#!/bin/sh\n: > " + shlex.quote(str(marker)) + "\nexit 127\n")
        command.chmod(0o700)
        terminal, check = start(executable, root, fixture, password, extra_env={"PATH": str(shim)})
        kitty = VideoKitty()
        # The marker proves the selected generator exited 127 with no PNG output. Native display
        # aspect rounding may upload either 63 or 64 pixels; neither requires a generated PNG here.
        graphics.wait(terminal, kitty, lambda: marker.exists() and kitty.native_active(),
                      "failed optional ffmpeg command removed the native first-frame fallback", timeout=30)
        terminal.read(0.3)
        kitty.update(terminal.output)
        count = uploaded(kitty)
        terminal.read(0.8)
        kitty.update(terminal.output)
        if uploaded(kitty) != count or fixture.media_requests["video-original"] != [True]:
            raise AssertionError("no-ffmpeg fallback autoplayed or made duplicate original requests")
        quit_cleanly(terminal, check, root)
        print("PASS: failed optional ffmpeg command is invoked and preserves the paused native poster with one authenticated fetch")
    finally:
        if terminal is not None:
            terminal.close()
        fixture.close()


def position(terminal):
    # Match the player's elapsed/duration pair rather than message timestamps behind it.
    pair = re.search(r"\b(\d+):(\d{2})\s*/\s*(\d+):(\d{2})\b", terminal.screen.text())
    if pair is None:
        raise AssertionError("video elapsed/duration pair was not visible\n" + terminal.screen.text())
    return int(pair[1]) * 60 + int(pair[2])


def private_files(root):
    files = list((root / "tmp").glob("ode-video-*"))
    if not files:
        raise AssertionError("authenticated video did not create a temporary playback file")
    if any(stat.S_IMODE(path.stat().st_mode) & 0o077 for path in files):
        raise AssertionError("video playback file has group or other-user permissions")


def quit_cleanly(terminal, check, root):
    terminal.send(b"\x11")
    deadline = time.monotonic() + 6
    while terminal.process.poll() is None and time.monotonic() < deadline:
        terminal.read(0.05)
    terminal.read(0.1)
    check.masked()
    if terminal.process.poll() != 0 or termios.tcgetattr(terminal.slave) != terminal.before:
        raise AssertionError("video regression did not exit cleanly and restore terminal settings")
    if list((root / "tmp").glob("ode-video-*")):
        raise AssertionError("normal shutdown left private video playback files behind")


def playback(executable, root, data, filename, thumbnail):
    fixture = login.MockMatrix(extra_messages=[content(filename, data, thumbnail)], media={
        "video-original": ("video/quicktime" if filename.endswith(".mov") else "video/mp4", data),
        "video-thumbnail": ("image/png", login.fixture_png()),
    })
    terminal = None
    password = secrets.token_urlsafe(20)
    kitty = VideoKitty()
    draft = "Keep video inspection draft"
    try:
        terminal, check = start(executable, root, fixture, password)
        check.wait(filename)
        def has_inline():
            if thumbnail:
                return (32, 16) in kitty.active()
            # A native first-frame -> PNG replacement during preparation is not autoplay.
            return kitty.png_active() if shutil.which("ffmpeg") else kitty.native_active()
        graphics.wait(terminal, kitty, has_inline, "video inline poster did not render")
        if thumbnail and fixture.media_requests["video-original"]:
            raise AssertionError("Matrix thumbnail automatically downloaded the original video")
        if not thumbnail and fixture.media_requests["video-original"] != [True]:
            raise AssertionError("small no-thumbnail clip was not downloaded through the authenticated account")
        terminal.read(0.3)
        kitty.update(terminal.output)
        poster_uploads = uploaded(kitty)
        terminal.read(0.8)
        kitty.update(terminal.output)
        if uploaded(kitty) != poster_uploads:
            raise AssertionError("inline video poster advanced without an explicit playback action")
        print("PASS: " + ("Matrix thumbnail avoids original download" if thumbnail else "small MOV shows a paused native first frame") + "; inline video never autoplays")
        terminal.send(b"\x0c")
        terminal.paste(draft)
        terminal.send(b"\x10")
        check.wait("Command palette")
        graphics.wait(terminal, kitty, lambda: not kitty.placements, "palette left video graphics above its cells")
        terminal.send(b"\x1b")
        graphics.wait(terminal, kitty, has_inline, "closing palette did not restore video poster")
        print("PASS: modal occlusion removes and restores video poster graphics")
        terminal.click(filename)
        check.wait("Play video")
        check.click_last("Play video")
        check.wait("Open externally")
        graphics.wait(terminal, kitty, lambda: any(map(video_frame, kitty.active())), "video viewer did not render a native frame")
        before = uploaded(kitty)
        graphics.wait(terminal, kitty, lambda: uploaded(kitty) > before, "opened video did not advance its native frames")
        if thumbnail and (32, 16) in kitty.active():
            raise AssertionError("inline thumbnail remained above the video viewer")
        private_files(root)
        terminal.send(b" ")
        terminal.read(0.3)
        kitty.update(terminal.output)
        paused = uploaded(kitty)
        paused_at = position(terminal)
        terminal.read(0.8)
        kitty.update(terminal.output)
        if uploaded(kitty) != paused or position(terminal) != paused_at:
            raise AssertionError("Space did not pause native video playback")
        terminal.send(b"\x1b[C")
        terminal.read(0.3)
        sought_at = position(terminal)
        if sought_at < min(paused_at + 5, 8):
            raise AssertionError("Right did not seek five seconds forward")
        terminal.send(b"\x1b[D")
        terminal.read(0.2)
        if position(terminal) > max(sought_at - 5, 0):
            raise AssertionError("Left did not seek five seconds backward")
        terminal.send(b"\x1b[C")
        terminal.read(0.2)
        terminal.send(b"0")
        terminal.read(0.2)
        if position(terminal) != 0:
            raise AssertionError("0 did not seek to the start")
        muted = " · muted" in terminal.screen.text()
        terminal.send(b"m")
        terminal.read(0.1)
        if (" · muted" in terminal.screen.text()) == muted:
            raise AssertionError("M did not toggle the player's mute state")
        terminal.send(b" ")
        before = uploaded(kitty)
        graphics.wait(terminal, kitty, lambda: uploaded(kitty) > before, "Space did not resume native video playback")
        print("PASS: native video frames advance; Space pauses/resumes, arrows seek, 0 restarts, and mute remains usable")
        terminal.send(b"\x1b")
        check.wait(draft)
        graphics.wait(terminal, kitty, has_inline, "closing viewer did not restore the inline poster")
        if "Open externally" in terminal.screen.text():
            raise AssertionError("Escape left the player open")
        if fixture.media_requests["video-original"] != [True]:
            raise AssertionError("playback redownloaded or bypassed authentication for the original video")
        print("PASS: Escape closes playback, restores the poster, and preserves the unsent draft")
        quit_cleanly(terminal, check, root)
        print("PASS: video PTY restores terminal settings and removes private playback files")
    except (OSError, AssertionError, ValueError, KeyError) as error:
        raise AssertionError(str(error).replace(password, "[redacted]")) from None
    finally:
        if terminal is not None:
            terminal.close()
        fixture.close()


def unsupported(executable, root):
    data = b"synthetic unsupported video bytes"
    fixture = login.MockMatrix(extra_messages=[content("unsupported-video.mp4", data)],
                               media={"video-original": ("video/mp4", data)})
    terminal = None
    password = secrets.token_urlsafe(20)
    try:
        terminal, check = start(executable, root, fixture, password)
        check.wait("unsupported-video.mp4")
        terminal.click("unsupported-video.mp4")
        check.wait("Play video")
        check.click_last("Play video")
        check.wait("This video can’t play here.")
        check.wait("Open externally")
        terminal.read(0.3)
        if fixture.media_requests["video-original"] != [True]:
            raise AssertionError("unsupported clip did not use exactly one authenticated download")
        private_files(root)
        terminal.send(b"\x1b")
        check.wait("unsupported-video.mp4")
        if "Open externally" in terminal.screen.text():
            raise AssertionError("Escape did not close unsupported-video fallback")
        quit_cleanly(terminal, check, root)
        print("PASS: unsupported clip retains explicit Open externally fallback without opening a GUI player")
    except (OSError, AssertionError, ValueError, KeyError) as error:
        raise AssertionError(str(error).replace(password, "[redacted]")) from None
    finally:
        if terminal is not None:
            terminal.close()
        fixture.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", nargs="?", type=Path,
                        default=Path(__file__).resolve().parent.parent / "target/debug/ode")
    parser.add_argument("--poster-only", action="store_true", help="only test generated poster reuse, persistence, activation, and optional-tool fallback")
    args = parser.parse_args()
    try:
        with tempfile.TemporaryDirectory(prefix="ode-video-smoke-") as directory:
            root = Path(directory)
            fixtures = Path(__file__).with_name("fixtures")
            if not args.poster_only:
                playback(args.executable.resolve(), root / "mp4", (fixtures / "video-smoke.mp4").read_bytes(), "fixture-video.mp4", True)
                playback(args.executable.resolve(), root / "mov", (fixtures / "video-smoke.mov").read_bytes(), "fixture-video.mov", False)
                unsupported(args.executable.resolve(), root / "unsupported")
            persistent_poster(args.executable.resolve(), root / "persistent", (fixtures / "video-smoke.mov").read_bytes())
            no_ffmpeg_poster(args.executable.resolve(), root / "no-ffmpeg", (fixtures / "video-smoke.mov").read_bytes())
    except (OSError, AssertionError) as error:
        print("FAIL: " + str(error), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
