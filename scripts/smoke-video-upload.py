#!/usr/bin/env python3
"""Verify actual outgoing Matrix video thumbnails using isolated localhost accounts.

Uses the checked-in tiny MOV. Requires optional ffmpeg for the positive case;
a marker-based failing command verifies video-only fallback. Never contacts a
real homeserver or opens an external player.
"""
import argparse
import importlib.util
from pathlib import Path
import secrets
import shlex
import shutil
import struct
import sys
import tempfile
import time

SPEC = importlib.util.spec_from_file_location("ode_video_smoke", Path(__file__).with_name("smoke-videos.py"))
videos = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(videos)
login = videos.login


def wait_until(terminal, predicate, description, timeout=30):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        terminal.read(0.05)
        if predicate():
            return
        if terminal.process.poll() is not None:
            break
    raise AssertionError(description + "\n" + terminal.screen.text())


def uploaded_media(fixture, uri):
    media_id = uri.rsplit("/", 1)[-1]
    if not uri.startswith("mxc://example.invalid/") or media_id not in fixture.media:
        raise AssertionError("outgoing video referenced media that the fixture never received")
    return media_id, fixture.media[media_id]


def upload(executable, root, original, with_thumbnail):
    terminal = None
    fixture = login.MockMatrix(echo_sent_messages=True)
    password = secrets.token_urlsafe(20)
    try:
        root.mkdir(parents=True)
        path = root / "outbound-clip.mov"
        path.write_bytes(original)
        extra_env = None
        marker = root / "ffmpeg-was-invoked"
        if not with_thumbnail:
            commands = root / "command-shim"
            commands.mkdir()
            command = commands / "ffmpeg"
            command.write_text("#!/bin/sh\n: > " + shlex.quote(str(marker)) + "\nexit 127\n")
            command.chmod(0o700)
            extra_env = {"PATH": str(commands)}
        terminal, check = videos.start(executable, root, fixture, password, extra_env=extra_env)
        terminal.send(b"\x0c")
        draft = "Keep outgoing video draft"
        terminal.paste(draft)
        terminal.send(b"\x0f")
        check.wait("Attach a file")
        terminal.paste(str(path))
        terminal.send(b"\r")
        wait_until(terminal, lambda: len(fixture.message_contents) == 1,
                   "native attachment confirmation did not send the outgoing video", timeout=45)
        message = fixture.message_contents[0]["content"]
        if message.get("msgtype") != "m.video" or message.get("body") != path.name:
            raise AssertionError("native video attachment did not preserve its Matrix type and filename")
        info = message.get("info", {})
        if info.get("size") != len(original):
            raise AssertionError("outgoing video did not carry its original byte size")
        video_id, (video_mime, video_bytes) = uploaded_media(fixture, message.get("url", ""))
        if video_bytes != original or video_mime.split(";", 1)[0] != "video/quicktime":
            raise AssertionError("uploaded video bytes or MIME type differ from the selected MOV")
        if not all(attempt["authorized"] for attempt in fixture.uploads) or fixture.message_sends != [True]:
            raise AssertionError("video or thumbnail upload/event send bypassed authentication")
        if with_thumbnail:
            thumbnail_id, (mime, png) = uploaded_media(fixture, info.get("thumbnail_url", ""))
            if len(fixture.uploads) != 2 or thumbnail_id == video_id:
                raise AssertionError("video thumbnail flow did not make exactly two distinct media uploads")
            if mime.split(";", 1)[0] != "image/png" or png[:8] != b"\x89PNG\r\n\x1a\n":
                raise AssertionError("thumbnail upload is not an actual PNG")
            dimensions = struct.unpack("!II", png[16:24])
            metadata = info.get("thumbnail_info", {})
            if (metadata.get("w"), metadata.get("h")) != dimensions:
                raise AssertionError("thumbnail dimensions do not match the uploaded PNG header")
            if metadata.get("size") != len(png) or metadata.get("mimetype") != "image/png":
                raise AssertionError("thumbnail byte size or MIME metadata does not match uploaded PNG")
            if dimensions != (64, 32):
                raise AssertionError("tiny fixture thumbnail was unexpectedly enlarged or distorted")
            kitty = videos.VideoKitty()
            videos.graphics.wait(terminal, kitty, lambda: kitty.png_active(dimensions),
                                  "own uploaded video did not render its provided Matrix thumbnail")
            terminal.read(0.8)
            if fixture.media_requests[video_id]:
                raise AssertionError("provided thumbnail caused an automatic original video download")
            order = "thumbnail then video" if thumbnail_id.endswith("-1") else "video then thumbnail"
            print("PASS: native MOV attachment uploads authenticated video and real PNG (" + order + ") with matching outgoing m.video thumbnail metadata")
            print("PASS: own video renders its provided Matrix thumbnail without downloading the original")
        else:
            if not marker.exists():
                raise AssertionError("failing optional ffmpeg shim was not invoked")
            if len(fixture.uploads) != 1 or any(key in info for key in ("thumbnail_url", "thumbnail_file", "thumbnail_info")):
                raise AssertionError("failed thumbnail generator did not preserve a clean video-only send")
            terminal.read(0.8)
            print("PASS: failing optional thumbnail encoder keeps one authenticated original upload and one valid video-only event")
        if len(fixture.message_contents) != 1 or len(fixture.uploads) != (2 if with_thumbnail else 1):
            raise AssertionError("thumbnail generation duplicated an upload or message send")
        check.wait(draft)
        videos.quit_cleanly(terminal, check, root)
        print("PASS: video upload preserves composer draft, restores terminal, and removes private temporary files")
    except (OSError, AssertionError, ValueError, KeyError) as error:
        raise AssertionError((str(error) + "\nSynthetic media HTTP diagnostics: " + repr(fixture.media_transactions)
                              + "\nSynthetic uploads: " + repr(fixture.uploads)).replace(password, "[redacted]")) from None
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
        if not shutil.which("ffmpeg"):
            raise AssertionError("positive video thumbnail upload regression requires ffmpeg in PATH")
        original = Path(__file__).with_name("fixtures").joinpath("video-smoke.mov").read_bytes()
        with tempfile.TemporaryDirectory(prefix="ode-video-upload-smoke-") as directory:
            root = Path(directory)
            upload(args.executable.resolve(), root / "thumbnail", original, True)
            upload(args.executable.resolve(), root / "fallback", original, False)
    except (OSError, AssertionError) as error:
        print("FAIL: " + str(error), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
