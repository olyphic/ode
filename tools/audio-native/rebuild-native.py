#!/usr/bin/env python3
"""Rebuild the bundled FFmpeg prefix for relinking; never used at runtime.

Run from an unpacked relink-source bundle: python3 recipe/rebuild-native.py NEW_PREFIX
Requires the original POSIX C toolchain, make and tar described in native provenance.
"""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile


def digest(path):
    value = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(65536), b""):
            value.update(chunk)
    return value.hexdigest()


def main():
    if len(sys.argv) != 2:
        raise SystemExit("Usage: python3 recipe/rebuild-native.py NEW_EMPTY_PREFIX")
    root = Path(__file__).resolve().parent.parent
    original = root / "native"
    metadata = json.loads((original / ".ode-audio-ffmpeg.json").read_text())
    archive = original / "ffmpeg-source.tar.xz"
    if digest(archive) != metadata["source"]["sha256"]:
        raise SystemExit("Bundled source archive hash mismatch")
    destination = Path(sys.argv[1]).absolute()
    if destination.exists():
        raise SystemExit("Choose a nonexistent destination; existing directories are never replaced")
    arguments = [item for item in metadata["actual_configure"] if not item.startswith("--prefix=")]
    arguments.append(f"--prefix={destination}")
    with tempfile.TemporaryDirectory(prefix="ode-ffmpeg-relink-") as temporary:
        work = Path(temporary)
        with tarfile.open(archive) as source:
            source.extractall(work, filter="data")
        build = work / "objects"
        build.mkdir()
        configure = work / f'ffmpeg-{metadata["source"]["version"]}' / "configure"
        if metadata["target"] == "x86_64-pc-windows-msvc" and metadata["revision"] >= 7:
            contents = configure.read_text()
            old_flag = "-Wl,--pic-executable,-e,mainCRTStartup"
            if contents.count(old_flag) != 1:
                raise SystemExit("Unexpected FFmpeg linker probe")
            configure.write_text(contents.replace(old_flag, "-Wl,-e,mainCRTStartup"))
        subprocess.run([str(configure), *arguments], cwd=build, check=True)
        configuration = build / "config.h"
        text = configuration.read_text()
        if "linux" in metadata["target"]:
            text = text.replace("#define HAVE_SYSCTL 1", "#define HAVE_SYSCTL 0")
        if "windows" in metadata["target"]:
            for name in ["GETTIMEOFDAY", "CLOCK_GETTIME", "NANOSLEEP", "USLEEP", "MKSTEMP"]:
                text = text.replace(f"#define HAVE_{name} 1", f"#define HAVE_{name} 0")
        configuration.write_text(text)
        subprocess.run(["make", f'-j{min(4, os.cpu_count() or 2)}'], cwd=build, check=True)
        subprocess.run(["make", "install"], cwd=build, check=True)
        for name in ["LICENSE-FFMPEG", "ffmpeg-source.tar.xz"]:
            shutil.copy2(original / name, destination / name)
        if "windows" in metadata["target"]:
            # The bundled notice corresponds to the recorded Zig toolchain.
            # If changing toolchains, update notices together with provenance.
            shutil.copy2(original / "LICENSE-MINGW-W64", destination / "LICENSE-MINGW-W64")
        shutil.copy2(configuration, destination / "config.h")
    compiler = ["xcrun", "clang", "--version"] if "apple" in metadata["target"] else ["zig", "version"]
    metadata["compiler_version"] = subprocess.check_output(compiler, text=True)
    metadata["actual_configure"] = arguments
    metadata["files"] = {str(path.relative_to(destination)).replace("\\", "/"): digest(path)
                         for path in sorted(destination.rglob("*")) if path.is_file()}
    (destination / ".ode-audio-ffmpeg.json").write_text(json.dumps(metadata, indent=2) + "\n")
    print(f"Rebuilt prefix: {destination}")
    print("Set ODE_AUDIO_FFMPEG_DIR to this path and rebuild the bundled helper with Cargo --locked.")


if __name__ == "__main__":
    main()
