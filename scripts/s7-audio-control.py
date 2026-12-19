#!/usr/bin/env python3
"""A0 native helper protocol/lifecycle checks. Run playback checks only in a test VM.

This validates control and decoder behavior, not audible output. Pair its report
with the separate output-loopback probe before accepting native playback.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import queue
import subprocess
import sys
import tempfile
import threading
import time


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


class Player:
    def __init__(self, helper, source):
        self.process = subprocess.Popen(
            [str(helper), "--input", str(source), "--generation", "71"],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
            text=True, encoding="utf-8", bufsize=1,
        )
        self.events = queue.Queue(maxsize=256)
        self.history = []
        self.overflow = False
        self.peak_rss_bytes = None
        def read():
            for line in self.process.stdout:
                try:
                    self.events.put_nowait(json.loads(line))
                except (ValueError, queue.Full):
                    self.overflow = True
                    return
        self.reader = threading.Thread(target=read, daemon=True)
        self.reader.start()

    def wait(self, predicate, timeout=10):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            if self.overflow:
                raise AssertionError("invalid or excessive helper output")
            try:
                event = self.events.get(timeout=min(0.1, max(0.001, deadline-time.monotonic())))
            except queue.Empty:
                continue
            self.history.append(event)
            assert len(self.history) <= 256, "excessive helper event history"
            assert event.get("generation") == 71, event
            assert event.get("event") != "error", event
            if predicate(event):
                return event
        raise AssertionError("helper event deadline exceeded")

    def send(self, op, **fields):
        self.process.stdin.write(json.dumps({"op": op, **fields}) + "\n")
        self.process.stdin.flush()

    def wait_exit(self, timeout=2):
        if not hasattr(os, "wait4"):
            return self.process.wait(timeout=timeout)
        deadline = time.monotonic()+timeout
        while time.monotonic() < deadline:
            pid, status, usage = os.wait4(self.process.pid, os.WNOHANG)
            if pid:
                self.process.returncode = os.waitstatus_to_exitcode(status)
                self.peak_rss_bytes = usage.ru_maxrss * (1 if sys.platform == "darwin" else 1024)
                return self.process.returncode
            time.sleep(0.01)
        raise subprocess.TimeoutExpired(self.process.args, timeout)

    def close(self):
        if self.process.poll() is None:
            self.process.kill()
        self.process.wait(timeout=2)
        self.process.stdin.close()
        self.reader.join(timeout=2)
        self.process.stdout.close()


def controls(helper, source):
    player = Player(helper, source)
    try:
        ready = player.wait(lambda e: e.get("event") == "ready")
        assert ready["sample_rate"] == 48000 and ready["channels"] == 2
        paused = player.wait(lambda e: e.get("event") == "progress")
        assert paused["position_ms"] == 0 and paused["consumed_frames"] == 0
        player.send("play")
        player.wait(lambda e: e.get("event") == "state" and e.get("state") == "playing")
        playing = player.wait(lambda e: e.get("event") == "progress" and e["position_ms"] >= 500)
        assert playing["consumed_frames"] > 0
        player.send("pause")
        player.wait(lambda e: e.get("event") == "state" and e.get("state") == "paused")
        first = player.wait(lambda e: e.get("event") == "progress")
        second = player.wait(lambda e: e.get("event") == "progress")
        assert first["position_ms"] == second["position_ms"], (first, second)
        player.send("seek", position_ms=8000)
        sought = player.wait(lambda e: e.get("event") == "state" and e.get("state") == "paused")
        assert sought["position_ms"] == 8000, sought
        player.send("play")
        player.wait(lambda e: e.get("event") == "progress" and e["position_ms"] >= 8250)
        player.send("mute", muted=True)
        player.wait(lambda e: e.get("event") == "progress" and e["position_ms"] >= 8500)
        player.send("mute", muted=False)
        player.send("seek", position_ms=19000)
        player.wait(lambda e: e.get("event") == "state" and e.get("state") == "ended", timeout=4)
        player.send("play")
        restarted = player.wait(lambda e: e.get("event") == "state" and e.get("state") == "playing")
        # The device callback may consume one buffer between reset and the ack.
        assert 0 <= restarted["position_ms"] <= 25, restarted
        advanced = player.wait(lambda e: e.get("event") == "progress" and e["position_ms"] >= 250)
        assert advanced["position_ms"] < 2000, advanced
        start = time.monotonic()
        player.send("stop")
        player.wait(lambda e: e.get("event") == "state" and e.get("state") == "stopped", timeout=2)
        assert player.wait_exit(timeout=2) == 0
        elapsed = time.monotonic() - start
        assert elapsed <= 2, elapsed
        return {"passed": True, "stop_seconds": elapsed,
                "helper_peak_rss_bytes": player.peak_rss_bytes, "events": player.history}
    finally:
        player.close()


def probe(helper, source, expect_success):
    result = subprocess.run(
        [str(helper), "--input", str(source), "--generation", "72", "--probe"],
        stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
        timeout=10, text=True, encoding="utf-8",
    )
    assert len(result.stdout) <= 16384, "excessive probe response"
    event = json.loads(result.stdout)
    assert (result.returncode == 0) == expect_success, event
    if expect_success:
        assert event["event"] == "probe", event
        assert abs(event["decoded_frames"] - 960000) <= 480, event
        assert event["nonzero_samples"] > 500000 and 0.1 < event["peak"] < 0.4, event
    else:
        assert event["event"] == "error", event
    return event


def eof(helper, source):
    process = subprocess.Popen(
        [str(helper), "--input", str(source), "--generation", "73"],
        stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    )
    try:
        start = time.monotonic()
        process.stdin.close()
        assert process.wait(timeout=2) == 0
        return {"passed": True, "seconds": time.monotonic()-start}
    finally:
        if process.poll() is None:
            process.kill()
        process.wait(timeout=2)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--helper", type=Path, required=True)
    parser.add_argument("--fixtures", type=Path, required=True)
    parser.add_argument("--report", type=Path, required=True)
    args = parser.parse_args()
    helper, fixtures = args.helper.resolve(), args.fixtures.resolve()
    report = {"helper_sha256": digest(helper), "audible_output_proven": False, "cases": {}}
    for extension in ["wav", "ogg", "mp3"]:
        source = fixtures / ("tone."+extension)
        report["cases"]["decode_"+extension] = probe(helper, source, True)
        report["cases"]["control_"+extension] = controls(helper, source)
    for name in ["corrupt.ogg", "playlist.m3u"]:
        report["cases"][name] = probe(helper, fixtures / name, False)
    with tempfile.TemporaryDirectory(prefix="ode-a0-") as folder:
        folder = Path(folder)
        oversized = folder / "oversized.wav"
        with oversized.open("wb") as output:
            output.truncate(32*1024*1024+1)
        report["cases"]["oversized"] = probe(helper, oversized, False)
        report["cases"]["parent_eof"] = eof(helper, fixtures / "tone.wav")
        if hasattr(os, "mkfifo"):
            blocked = folder / "blocked.wav"
            os.mkfifo(blocked)
            report["cases"]["blocked_open_eof"] = eof(helper, blocked)
    args.report.parent.mkdir(parents=True, exist_ok=True)
    with args.report.open("x") as output:
        json.dump(report, output, indent=2)
        output.write("\n")
    print(json.dumps({"passed": True, "cases": len(report["cases"]),
                      "audible_output_proven": False, "report": str(args.report)}))


if __name__ == "__main__":
    main()
