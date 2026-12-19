#!/usr/bin/env python3
"""Measure each actual helper probe's peak RSS on macOS/Linux, with a deadline.

The reported peak is measured evidence for named fixtures, not a hard memory cap.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import time


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--helper", type=Path, required=True)
    parser.add_argument("--fixtures", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    assert hasattr(os, "wait4"), "This probe requires the native Unix wait4 RSS result"
    args.output.mkdir(parents=True, exist_ok=False)
    cases = []
    expected = {"tone.wav": True, "tone.ogg": True, "tone.mp3": True,
                "unknown-short.ogg": True, "unknown-overlimit.ogg": False,
                "lying-overlimit.ogg": False, "extreme-timestamp.ogg": False,
                "bad-channels.wav": False, "corrupt.ogg": False, "playlist.m3u": False}
    for name, success in expected.items():
        source = args.fixtures / name
        response = args.output / (name+".json")
        with response.open("xb") as output:
            child = subprocess.Popen([str(args.helper.resolve()), "--input", str(source.resolve()), "--probe"],
                                     stdin=subprocess.DEVNULL, stdout=output, stderr=subprocess.DEVNULL)
            start = time.monotonic()
            timed_out = False
            while True:
                pid, status, usage = os.wait4(child.pid, os.WNOHANG)
                if pid:
                    child.returncode = os.waitstatus_to_exitcode(status)
                    break
                if time.monotonic()-start > 15:
                    timed_out = True
                    child.kill()
                    deadline = time.monotonic()+2
                    while not pid and time.monotonic() < deadline:
                        pid, status, usage = os.wait4(child.pid, os.WNOHANG)
                        time.sleep(0.01)
                    assert pid, f"Owned helper {child.pid} could not be reaped"
                    child.returncode = os.waitstatus_to_exitcode(status)
                    break
                time.sleep(0.01)
        assert response.stat().st_size <= 16384, "excessive probe response"
        event = json.loads(response.read_text()) if response.stat().st_size else None
        peak_bytes = usage.ru_maxrss * (1 if sys.platform == "darwin" else 1024)
        case = {"fixture": name, "sha256": hashlib.sha256(source.read_bytes()).hexdigest(),
                "peak_rss_bytes": peak_bytes, "elapsed_seconds": time.monotonic()-start,
                "timed_out": timed_out, "exit_code": child.returncode, "result": event}
        cases.append(case)
        (args.output / "report.json").write_text(json.dumps({"hard_memory_cap_proven": False, "cases": cases}, indent=2)+"\n")
        assert not timed_out and ((child.returncode == 0) == success), case
        if name == "unknown-short.ogg":
            assert event["duration_ms"] is None and event["decoded_frames"] == 48000, case
        if name in {"lying-overlimit.ogg", "unknown-overlimit.ogg"}:
            assert event["message"] == "decoded audio work exceeds limit", case
    print(json.dumps({"passed": True, "cases": len(cases), "peak_rss_bytes": max(c["peak_rss_bytes"] for c in cases), "hard_memory_cap_proven": False}))


if __name__ == "__main__":
    main()
