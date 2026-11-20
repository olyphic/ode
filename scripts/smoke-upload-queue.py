#!/usr/bin/env python3
"""Check upload preflight and persistent failed-send retry/cancel on localhost.

Every account, file, store, and homeserver is synthetic and temporary. No real
profile or Matrix send queue is read or changed.
"""
import argparse
import importlib.util
import json
import re
from pathlib import Path
import secrets
import sqlite3
import sys
import tempfile
import termios
import threading
import time

SPEC = importlib.util.spec_from_file_location("ode_login_fixture", Path(__file__).with_name("smoke-login.py"))
login = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(login)
ERROR = "Attachment exceeds the homeserver's upload limit."


def synthetic_queue_errors(root):
    """Read only wedge reasons in this test's temporary stores, never session tables."""
    errors = []
    for path in (root / "data").rglob("*"):
        if not path.is_file():
            continue
        try:
            with path.open("rb") as source:
                if source.read(16) != b"SQLite format 3\0":
                    continue
            with sqlite3.connect(path.as_uri() + "?mode=ro", uri=True, timeout=0.2) as connection:
                for (reason,) in connection.execute("SELECT wedge_reason FROM send_queue_events WHERE wedge_reason IS NOT NULL"):
                    try:
                        errors.append(json.loads(reason))
                    except (ValueError, TypeError):
                        # Current SDK uses named MessagePack. Retain its printable error text
                        # without adding a package just for failure diagnostics in this fixture.
                        errors.append(bytes(reason).decode("utf-8", "replace"))
        except (OSError, sqlite3.Error):
            continue
    return errors


def wait_until(terminal, predicate, description, timeout=12):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        terminal.read(0.05)
        if predicate():
            return
        if terminal.process.poll() is not None:
            break
    raise AssertionError(description + "\n" + terminal.screen.text())


def launch(executable, root, fixture, password, restore=False, rows=40):
    if not restore:
        login.isolate_directories(root)
    terminal = login.pty_support.DemoPty(executable, columns=120, rows=rows,
        arguments=(["--login"] if not restore else []) + ["-C", str(root / "config")])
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


def quit_cleanly(terminal, check):
    terminal.send(b"\x11")
    deadline = time.monotonic() + 6
    while terminal.process.poll() is None and time.monotonic() < deadline:
        terminal.read(0.05)
    terminal.read(0.1)
    check.masked()
    if terminal.process.poll() != 0 or termios.tcgetattr(terminal.slave) != terminal.before:
        raise AssertionError("upload queue PTY did not restore terminal settings")


def preflight(executable, root, password):
    terminal = None
    fixture = login.MockMatrix(upload_limit=1)
    try:
        path = root / "oversize-preflight.png"
        path.parent.mkdir(parents=True)
        path.write_bytes(login.fixture_png())
        terminal, check = launch(executable, root, fixture, password)
        terminal.send(b"\x0c")
        terminal.paste("Preflight draft stays here")
        terminal.send(b"\x0f")
        check.wait("Attach a file")
        terminal.paste(str(path))
        check.wait("File exceeds this server’s")
        terminal.send(b"\r")
        terminal.read(0.5)
        if "Attach a file" not in terminal.screen.text():
            raise AssertionError("oversized attachment escaped review after Enter")
        if fixture.uploads or fixture.message_sends:
            raise AssertionError("preflight rejection reached an upload or message-send endpoint")
        if not fixture.media_configs:
            raise AssertionError("attachment preflight did not fetch the homeserver media configuration")
        terminal.send(b"\x1b")
        check.wait("Preflight draft stays here")
        if path.name in terminal.screen.text():
            raise AssertionError("preflight rejection left an oversized file queued in the conversation")
        quit_cleanly(terminal, check)
        print("PASS: advertised upload limit blocks an oversized attachment in review without uploading, sending, or changing the draft")
    finally:
        if terminal is not None:
            terminal.close()
        fixture.close()


def failed_queue(executable, root, password):
    terminal = None
    fixture = login.MockMatrix(reject_uploads=True)
    try:
        path = root / "forced-upload-rejection.png"
        path.parent.mkdir(parents=True)
        path.write_bytes(login.fixture_png())
        terminal, check = launch(executable, root, fixture, password)
        terminal.send(b"\x0f")
        check.wait("Attach a file")
        terminal.paste(str(path))
        terminal.send(b"\r")
        check.wait(ERROR, timeout=30)
        check.wait("failed")
        wait_until(terminal, lambda: fixture.uploads, "forced 413 did not reach media upload")
        terminal.read(0.8)
        attempts = len(fixture.uploads)
        if not all(item["authorized"] for item in fixture.uploads) or fixture.message_sends:
            raise AssertionError("rejected attachment was uploaded without authentication or sent as a Matrix message")
        quit_cleanly(terminal, check)
        terminal.close()
        terminal = None
        logins = dict(fixture.logins)
        terminal, check = launch(executable, root, fixture, password, restore=True)
        check.wait(path.name)
        check.wait(ERROR)
        check.wait("failed")
        terminal.read(1)
        if len(fixture.uploads) != attempts or fixture.logins != logins or fixture.message_sends:
            raise AssertionError("restoring a failed send retried its upload, relogged in, or sent a message automatically")
        print("PASS: server-rejected attachment restores as failed with its explanation and never automatically resends")
        terminal.send(b"\x0c")
        draft = "Keep restored queue draft"
        terminal.paste(draft)
        terminal.send(b"\x0b")
        check.wait("r retry")
        terminal.send(b"r")
        wait_until(terminal, lambda: len(fixture.uploads) > attempts, "explicit r retry did not retry the upload", timeout=30)
        terminal.read(0.8)
        # Let the retry acknowledgement arrive before checking the new failure. An error still
        # painted from the first attempt must not hide a late optimistic 'queued' overwrite.
        check.wait(ERROR)
        check.wait("failed")
        attempts = len(fixture.uploads)
        if fixture.message_sends:
            raise AssertionError("retrying a rejected attachment sent a Matrix message")
        check.wait(draft)
        print("PASS: keyboard r explicitly retries the failed attachment and retains its failure and unsent draft")
        terminal.send(b"\x0b")
        check.wait("r retry")
        terminal.send(b"x")
        wait_until(terminal, lambda: path.name not in terminal.screen.text(), "x did not remove the failed local attachment")
        terminal.read(1)
        if path.name in terminal.screen.text() or len(fixture.uploads) != attempts or fixture.message_sends:
            raise AssertionError("cancelled attachment reappeared, retried, or reached message send")
        check.wait(draft)
        quit_cleanly(terminal, check)
        print("PASS: keyboard x cancels only the local failed send without uploading or sending, preserving the draft and terminal")
    finally:
        if terminal is not None:
            terminal.close()
        fixture.close()


def unblocked_queue(executable, root, password):
    """Permanent upload failures stay visible while unrelated sends make progress."""
    terminal = None
    fixture = login.MockMatrix(reject_uploads=True, echo_sent_messages=True)
    gate = None
    try:
        root.mkdir(parents=True)
        paths = [root / name for name in (
            "permanent-one.png", "later-valid-one.txt", "permanent-two.png", "later-valid-two.txt")]
        for path in paths:
            path.write_bytes(login.fixture_png() if path.suffix == ".png" else b"Small valid attachment fixture\n")
        terminal, check = launch(executable, root, fixture, password, rows=52)

        def rejected():
            return sum(item["rejected"] for item in fixture.uploads)

        def bodies():
            return [item["content"].get("body") for item in fixture.message_contents]

        def attach(path):
            terminal.send(b"\x0c\x0f")
            check.wait("Attach a file")
            terminal.paste(str(path))
            terminal.send(b"\r")

        def fail(path, expected):
            before = rejected()
            attach(path)
            wait_until(terminal, lambda: rejected() > before, "later permanent upload was blocked behind a failed head", timeout=30)
            terminal.read(0.5)
            check.wait(path.name)
            wait_until(terminal, lambda: terminal.screen.text().count(ERROR) >= expected,
                       "permanent upload failures did not remain visible")

        def text(value):
            terminal.send(b"\x0c")
            terminal.paste(value)
            terminal.send(b"\r")

        fail(paths[0], 1)
        initial_rejected = rejected()
        fixture.reject_uploads = False
        attach(paths[1])
        text("Text after first permanent upload")
        wait_until(terminal, lambda: bodies() == [paths[1].name, "Text after first permanent upload"],
                   "valid attachment and text did not send in order behind a permanent failed upload", timeout=30)
        check.wait(paths[0].name)
        check.wait(ERROR)
        terminal.read(0.8)
        if rejected() != initial_rejected:
            raise AssertionError("sending later messages automatically retried the rejected upload")
        print("PASS: permanent failed upload stays retained while a later valid attachment and text send in order without retry or cancellation")

        fixture.reject_uploads = True
        fail(paths[2], 2)
        failed_count = rejected()
        fixture.reject_uploads = False
        gate = threading.Event()
        fixture.upload_gate = gate
        baseline_uploads = len(fixture.uploads)
        attach(paths[3])
        wait_until(terminal, lambda: len(fixture.uploads) > baseline_uploads,
                   "later valid upload did not start behind multiple permanent failures", timeout=30)
        text("Text queued across restart")
        check.wait("Text queued across restart")
        if paths[3].name in bodies() or "Text queued across restart" in bodies():
            raise AssertionError("restart fixture did not hold the later valid attachment and text in the queue")
        quit_cleanly(terminal, check)
        terminal.close()
        terminal = None
        fixture.upload_gate = None
        gate.set()
        logins = dict(fixture.logins)
        terminal, check = launch(executable, root, fixture, password, restore=True, rows=52)
        expected = [paths[1].name, "Text after first permanent upload", paths[3].name, "Text queued across restart"]
        wait_until(terminal, lambda: bodies() == expected,
                   "restored failed head blocked later valid attachment or text", timeout=30)
        terminal.read(0.8)
        if rejected() != failed_count or fixture.logins != logins:
            raise AssertionError("restart automatically retried a permanent failure or required another password login")
        check.wait(paths[0].name)
        check.wait(paths[2].name)
        wait_until(terminal, lambda: terminal.screen.text().count(ERROR) >= 2,
                   "restart did not retain both permanent failed uploads")
        if not all(fixture.message_sends) or not all(item["authorized"] for item in fixture.uploads):
            raise AssertionError("queue progress bypassed Matrix authentication")
        print("PASS: multiple failed uploads survive restart without automatic retry while the later queued valid attachment and text finish in order")

        fixture.reject_uploads = True
        terminal.send(b"\x0b")
        for _ in range(10):
            terminal.read(0.1)
            if "r retry" in terminal.screen.text():
                break
            terminal.send(b"k")
        check.wait("r retry")
        terminal.send(b"r")
        wait_until(terminal, lambda: rejected() > failed_count, "retained failure was no longer explicitly retryable", timeout=30)
        terminal.read(0.8)
        wait_until(terminal, lambda: terminal.screen.text().count(ERROR) >= 2,
                   "explicit retry lost its new permanent failure")
        terminal.send(b"\x0b")
        for _ in range(10):
            terminal.read(0.1)
            if "r retry" in terminal.screen.text():
                break
            terminal.send(b"k")
        check.wait("r retry")
        terminal.send(b"x")
        wait_until(terminal, lambda: terminal.screen.text().count(ERROR) == 1,
                   "retained failure could not be cancelled after later queue progress")
        terminal.read(0.8)
        if terminal.screen.text().count(ERROR) != 1 or bodies() != expected:
            raise AssertionError("retry/cancel changed or duplicated the later successful sends")
        quit_cleanly(terminal, check)
        print("PASS: retained permanent failures remain explicitly retryable and cancellable after later sends and restart")
    except AssertionError as error:
        raise AssertionError(str(error) + "\nSynthetic media HTTP diagnostics: "
                             + repr(fixture.media_transactions) + "\nSynthetic upload attempts: "
                             + repr(fixture.uploads) + "\nAccepted synthetic message bodies: "
                             + repr([item["content"].get("body") for item in fixture.message_contents])
                             + "\nSynthetic stored queue wedge reasons: " + repr(synthetic_queue_errors(root))) from None
    finally:
        if gate is not None:
            gate.set()
        if terminal is not None:
            terminal.close()
        fixture.close()


def progress_card(terminal, filename):
    """Read this attachment's caption and its own next-row byte detail."""
    rows = terminal.screen.text().splitlines()
    index = next((index for index, row in enumerate(rows) if filename in row), None)
    if index is None:
        return "", None
    state = rows[index]
    if not re.search(r"uploading|waiting for server|sending|queued|failed", state, re.I) and index:
        state = rows[index - 1]
    detail = None
    if index + 1 < len(rows):
        detail = re.search(r"(\d+(?:\.\d+)?)\s*(B|KiB|MiB|GiB)?\s*/\s*(\d+(?:\.\d+)?)\s*(B|KiB|MiB|GiB)", rows[index + 1])
    return state.lower(), detail


def upload_progress(executable, root, password):
    terminal = None
    fixture = login.MockMatrix(echo_sent_messages=True)
    upload_gate, message_gate, failure_gate = threading.Event(), threading.Event(), threading.Event()
    try:
        root.mkdir(parents=True)
        first, second, failure = (root / name for name in ("slow-one.bin", "queued-two.txt", "progress-failure.bin"))
        first.write_bytes(b"P" * (16 * 1024 * 1024))
        second.write_text("Small attachment queued after the slow upload\n")
        failure.write_bytes(b"F" * (2 * 1024 * 1024))
        terminal, check = launch(executable, root, fixture, password, rows=52)
        terminal.send(b"\x0c")
        draft = "Keep upload progress draft"
        terminal.paste(draft)
        fixture.upload_read_delay = 0.015
        fixture.upload_gate = upload_gate
        fixture.message_gate = message_gate

        def attach(path):
            terminal.send(b"\x0c\x0f")
            check.wait("Attach a file")
            terminal.paste(str(path))
            terminal.send(b"\r")

        def partial():
            state, detail = progress_card(terminal, first.name)
            percent = re.search(r"uploading (\d+)%", state)
            if not percent or not 0 < int(percent[1]) < 100 or not detail:
                return False
            units = {"B": 1, "KiB": 1024, "MiB": 1024 ** 2, "GiB": 1024 ** 3}
            current = float(detail[1]) * units[detail[2] or detail[4]]
            total = float(detail[3]) * units[detail[4]]
            return 0 < current <= total

        attach(first)
        wait_until(terminal, partial, "slow upload never displayed partial percentage and transferred/total bytes", timeout=30)
        print("PASS: throttled 16 MiB upload shows genuine partial percentage and byte progress on its attachment")
        attach(second)
        check.wait(second.name)
        state, detail = progress_card(terminal, second.name)
        if "queued" not in state or "uploading" in state or detail is not None:
            raise AssertionError("queued second attachment borrowed the first upload's progress")
        print("PASS: next queued attachment keeps its own queued state without another file's progress")
        wait_until(terminal, lambda: fixture.upload_reads and fixture.upload_reads[0]["done"],
                   "slow fixture did not finish receiving the bounded upload body", timeout=45)
        wait_until(terminal, lambda: "waiting for server" in progress_card(terminal, first.name)[0],
                   "fully transferred attachment stopped showing waiting-for-server state before response")
        if progress_card(terminal, first.name)[1] is None or fixture.message_requests:
            raise AssertionError("waiting-for-server state lost byte detail or prematurely sent the event")
        print("PASS: fully transferred bytes remain waiting for the held server response")
        fixture.upload_read_delay = 0
        fixture.upload_gate = None
        upload_gate.set()
        wait_until(terminal, lambda: any(item["body"] == first.name for item in fixture.message_requests),
                   "accepted media did not advance to message-event sending")
        wait_until(terminal, lambda: "sending" in progress_card(terminal, first.name)[0]
                   and progress_card(terminal, first.name)[1] is None,
                   "accepted media did not clear byte progress while sending its event")
        fixture.message_gate = None
        message_gate.set()
        wait_until(terminal, lambda: [item["content"].get("body") for item in fixture.message_contents] == [first.name, second.name],
                   "successful uploads did not finish their message events", timeout=30)
        terminal.read(0.5)
        for path in (first, second):
            state, detail = progress_card(terminal, path.name)
            if any(label in state for label in ("uploading", "waiting for server", "sending")) or detail is not None:
                raise AssertionError("completed attachment retained stale upload progress")
        check.wait(draft)
        print("PASS: server acceptance transitions to sending without byte detail, then completed events clear progress and retain the draft")

        fixture.reject_uploads = True
        fixture.upload_gate = failure_gate
        attach(failure)
        wait_until(terminal, lambda: "waiting for server" in progress_card(terminal, failure.name)[0],
                   "failure fixture did not first show transferred upload progress")
        fixture.upload_gate = None
        failure_gate.set()
        check.wait(ERROR, timeout=30)
        wait_until(terminal, lambda: "failed" in progress_card(terminal, failure.name)[0]
                   and progress_card(terminal, failure.name)[1] is None,
                   "permanent upload failure retained active progress")
        attempts = len(fixture.uploads)
        terminal.read(1)
        if len(fixture.uploads) != attempts or len(fixture.message_contents) != 2:
            raise AssertionError("failed progress automatically retried or sent an event")
        check.wait(draft)
        quit_cleanly(terminal, check)
        print("PASS: permanent failure clears progress without automatic retry, preserves the draft, and restores the terminal")
    except AssertionError as error:
        raise AssertionError(str(error) + "\nSynthetic upload reads: " + repr(fixture.upload_reads)
                             + "\nSynthetic media HTTP diagnostics: " + repr(fixture.media_transactions)
                             + "\nSynthetic queue errors: " + repr(synthetic_queue_errors(root))) from None
    finally:
        for gate in (upload_gate, message_gate, failure_gate):
            gate.set()
        if terminal is not None:
            terminal.close()
        fixture.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", nargs="?", type=Path,
                        default=Path(__file__).resolve().parent.parent / "target/debug/ode")
    parser.add_argument("--progress-only", action="store_true", help="only run throttled upload progress and phase checks")
    args = parser.parse_args()
    password = secrets.token_urlsafe(20)
    try:
        with tempfile.TemporaryDirectory(prefix="ode-upload-queue-smoke-") as directory:
            if not args.progress_only:
                preflight(args.executable.resolve(), Path(directory) / "preflight", password)
                failed_queue(args.executable.resolve(), Path(directory) / "queue", password)
                unblocked_queue(args.executable.resolve(), Path(directory) / "unblocked", password)
            upload_progress(args.executable.resolve(), Path(directory) / "progress", password)
    except (OSError, AssertionError, ValueError) as error:
        print("FAIL: " + str(error).replace(password, "[redacted]"), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
