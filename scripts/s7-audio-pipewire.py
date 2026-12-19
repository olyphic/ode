#!/usr/bin/env python3
"""Measure A0 helper output through an explicit PipeWire sink monitor in a test VM."""
import argparse
from array import array
import json
import math
from pathlib import Path
import runpy
import subprocess
import sys
import time


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--helper", type=Path, required=True)
    parser.add_argument("--input", type=Path, required=True)
    parser.add_argument("--sink", required=True, help="Exact verified Audio/Sink node.name")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    nodes = json.loads(subprocess.check_output(["pw-dump"], text=True))
    assert any(node.get("info", {}).get("props", {}).get("node.name") == args.sink
               and node.get("info", {}).get("props", {}).get("media.class") == "Audio/Sink"
               for node in nodes), "target must be an actual PipeWire output sink"
    args.output.mkdir(parents=True, exist_ok=False)
    raw = args.output / "capture.f32le"
    capture = subprocess.Popen([
        "pw-record", "--target", args.sink, "--properties", "{ stream.capture.sink = true }",
        "--rate", "48000", "--channels", "2", "--format", "f32", "--raw", str(raw),
    ], stdout=subprocess.DEVNULL, stderr=(args.output / "capture.log").open("w"))
    Player = runpy.run_path(str(Path(__file__).with_name("s7-audio-control.py")))["Player"]
    player = None
    phases = []
    def measure(name, action=None):
        if action:
            action()
        # Exclude queued audio at transitions and recorder block flush latency.
        time.sleep(0.4)
        start = raw.stat().st_size
        time.sleep(0.65)
        phases.append({"name": name, "start_byte": start, "end_byte": raw.stat().st_size})
    try:
        deadline = time.monotonic() + 5
        while not raw.exists() or raw.stat().st_size < 19200:
            assert capture.poll() is None, "sink monitor failed"
            assert time.monotonic() < deadline, "sink monitor produced no samples"
            time.sleep(0.05)
        player = Player(args.helper.resolve(), args.input.resolve())
        player.wait(lambda e: e.get("event") == "ready")
        measure("initial_paused")
        measure("playing_440", lambda: player.send("play"))
        measure("paused", lambda: player.send("pause"))
        player.send("seek", position_ms=8000)
        player.wait(lambda e: e.get("event") == "state" and e.get("state") == "paused" and e["position_ms"] == 8000)
        measure("seeked_880", lambda: player.send("play"))
        measure("muted", lambda: player.send("mute", muted=True))
        measure("unmuted_880", lambda: player.send("mute", muted=False))
        player.send("seek", position_ms=19000)
        player.wait(lambda e: e.get("event") == "state" and e.get("state") == "ended", timeout=4)
        measure("restarted_440", lambda: player.send("play"))
        stop = time.monotonic()
        player.send("stop")
        assert player.wait_exit(timeout=2) == 0
        stop_seconds = time.monotonic()-stop
        measure("stopped")
    finally:
        if player:
            player.close()
        capture.terminate()
        capture.wait(timeout=2)
    assert raw.stat().st_size < 16*1024*1024, "capture exceeds scenario budget"
    samples = array("f")
    samples.frombytes(raw.read_bytes())
    if sys.byteorder != "little":
        samples.byteswap()
    for phase in phases:
        data = samples[phase["start_byte"]//4:phase["end_byte"]//4:2]
        assert len(data) >= 12000 and all(math.isfinite(x) for x in data), phase
        phase["rms"] = math.sqrt(sum(x*x for x in data)/len(data))
        for frequency in [440, 880]:
            real = sum(x*math.cos(2*math.pi*frequency*i/48000) for i,x in enumerate(data))
            imag = sum(x*math.sin(2*math.pi*frequency*i/48000) for i,x in enumerate(data))
            phase[f"amplitude_{frequency}"] = 2*math.hypot(real, imag)/len(data)
        if phase["name"] in {"initial_paused", "paused", "muted", "stopped"}:
            assert phase["rms"] < 0.0001, phase
        else:
            wanted = 440 if phase["name"] in {"playing_440", "restarted_440"} else 880
            other = 880 if wanted == 440 else 440
            assert phase["rms"] > 0.001, phase
            assert phase[f"amplitude_{wanted}"] > 0.005, phase
            assert phase[f"amplitude_{wanted}"] > 5*phase[f"amplitude_{other}"], phase
    report = {"passed": True, "output_signal_proven": True, "sink": args.sink,
              "helper_peak_rss_bytes": player.peak_rss_bytes,
              "stop_seconds": stop_seconds, "raw_bytes": raw.stat().st_size, "phases": phases}
    (args.output / "report.json").write_text(json.dumps(report, indent=2)+"\n")
    print(json.dumps(report))


if __name__ == "__main__":
    main()
