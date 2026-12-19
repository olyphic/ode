#!/usr/bin/env python3
"""Generate non-personal A0 tones; FFmpeg is a fixture tool, never a player dependency."""
import argparse
import hashlib
import json
import math
from pathlib import Path
import struct
import subprocess
import wave


def ogg_page(sequence, granule, flags, packets):
    page = bytearray(b"OggS\x00" + bytes([flags]))
    page.extend(struct.pack("<qIII", granule, 0x0de, sequence, 0))
    page.append(len(packets))
    page.extend(len(packet) for packet in packets)
    for packet in packets:
        page.extend(packet)
    crc = 0
    for value in page:
        crc ^= value << 24
        for _ in range(8):
            crc = ((crc << 1) ^ (0x04c11db7 if crc & 0x80000000 else 0)) & 0xffffffff
    page[22:26] = struct.pack("<I", crc)
    return page


def opus_duration_fixture(seconds, kind):
    # Valid mono Opus 20 ms DTX packets, intentionally unusual duration granules.
    header = b"OpusHead" + bytes([1, 1, 0, 0]) + struct.pack("<I", 48000) + bytes(3)
    data = ogg_page(0, 0, 2, [header])
    data.extend(ogg_page(1, 0, 0, [b"OpusTags" + bytes(8)]))
    for second in range(seconds):
        granule = 0 if kind == "unknown" else 48000
        if kind == "extreme":
            granule = 2**63-1
        flags = 4 if second+1 == seconds and kind != "unknown" else 0
        data.extend(ogg_page(second+2, granule, flags, [b"\xf8\xff\xfe"]*50))
    return data


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, default=Path("target/s7-live/fixtures"))
    parser.add_argument("--ffmpeg", default="ffmpeg")
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    tone = args.output / "tone.wav"
    with wave.open(str(tone), "wb") as output:
        output.setparams((2, 2, 48000, 0, "NONE", "not compressed"))
        for second in range(20):
            frequency = 440 if second < 6 else 880
            block = bytearray()
            for index in range(48000):
                sample = round(7000 * math.sin(2 * math.pi * frequency * index / 48000))
                block.extend(struct.pack("<hh", sample, sample))
            output.writeframesraw(block)
    for suffix, codec, bitrate in [("ogg", "libopus", "48k"), ("mp3", "libmp3lame", "96k")]:
        subprocess.run([
            args.ffmpeg, "-hide_banner", "-loglevel", "error", "-y", "-i", str(tone),
            "-c:a", codec, "-b:a", bitrate, str(args.output / f"tone.{suffix}"),
        ], check=True)
    (args.output / "corrupt.ogg").write_bytes(b"OggS\x00invalid received fixture\x00")
    (args.output / "playlist.m3u").write_text("#EXTM3U\nhttp://127.0.0.1:9/forbidden\n")
    for name, seconds, kind in [("unknown-short", 1, "unknown"),
                               ("unknown-overlimit", 1803, "unknown"),
                               ("lying-overlimit", 1803, "false"),
                               ("extreme-timestamp", 2, "extreme")]:
        (args.output / f"{name}.ogg").write_bytes(opus_duration_fixture(seconds, kind))
    malformed = bytearray(tone.read_bytes()[:64])
    malformed[22:24] = struct.pack("<H", 65535)
    (args.output / "bad-channels.wav").write_bytes(malformed)
    manifest = {"duration_ms": 20000, "rate": 48000, "channels": 2,
                "frequencies_hz": [440, 880], "transition_ms": 6000, "files": {}}
    for path in sorted(args.output.iterdir()):
        if path.suffix in {".wav", ".ogg", ".mp3", ".m3u"}:
            manifest["files"][path.name] = {
                "sha256": hashlib.sha256(path.read_bytes()).hexdigest(),
                "bytes": path.stat().st_size,
            }
    (args.output / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
    print(args.output / "manifest.json")


if __name__ == "__main__":
    main()
