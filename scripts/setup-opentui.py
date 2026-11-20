#!/usr/bin/env python3
"""Install the native artifacts matching this checkout's pinned OpenTUI bindings."""

import argparse
import hashlib
import json
import os
import platform
import shutil
import stat
import sys
import tempfile
import urllib.request
import zipfile
from pathlib import Path, PurePosixPath

VERSION = "0.9.2"
HEADER_FNV1A64 = 0x99DD2D0018A6CAA3
# GitHub's digest values for the native ZIP assets of anomalyco/opentui v0.9.2.
SHA256 = {
    "darwin-arm64": "2f8cc1ddd48f17f1878523574881c160a51e779f95bc29fbc81ec05ba8ceb72d",
    "darwin-x64": "7dd0a02cc4f5ae06052dd89766431f5dffba33cd23b9076b54b8bcd29a770254",
    "linux-arm64-musl": "b09374b593029276c3cf902bdbfcf99522b96f6bbd6993e21dfd7887ef9ab10b",
    "linux-arm64": "01d5cb1bd095584de23a29b2759761f34f06948b644959145e017076f96cbc1b",
    "linux-x64-musl": "007a9dac96ecba2587623634e39bda4c0402ed803c781ee2c5c18b26e78dcf9b",
    "linux-x64": "d4b39a430722f94d9f31e92b23d498c514d27c4e18a2d48d97bbbdd319fd8dd7",
    "windows-arm64": "9bcadc331b1fc6dda07ad46f8cd94dd98a517dcba0ea39b93046c41bd09c5ba9",
    "windows-x64": "7ba03ec89a61831ae3464f64c1544e59c25b389fd1741e5197ac2258a1f192c0",
}
TARGETS = {
    "aarch64-apple-darwin": "darwin-arm64",
    "x86_64-apple-darwin": "darwin-x64",
    "aarch64-unknown-linux-gnu": "linux-arm64",
    "x86_64-unknown-linux-gnu": "linux-x64",
    "aarch64-unknown-linux-musl": "linux-arm64-musl",
    "x86_64-unknown-linux-musl": "linux-x64-musl",
    "aarch64-pc-windows-msvc": "windows-arm64",
    "aarch64-pc-windows-gnullvm": "windows-arm64",
    "x86_64-pc-windows-msvc": "windows-x64",
    "x86_64-pc-windows-gnu": "windows-x64",
}
ROOT = Path(__file__).resolve().parent.parent
MARKER = ".ode-opentui.json"


def detect_target():
    machine = platform.machine().lower()
    arch = {"aarch64": "arm64", "arm64": "arm64", "x86_64": "x64", "amd64": "x64"}.get(machine)
    system = {"Darwin": "darwin", "Linux": "linux", "Windows": "windows"}.get(platform.system())
    if arch is None or system is None:
        raise ValueError("unsupported host; select a supported platform with --target")
    suffix = ""
    if system == "linux":
        if platform.libc_ver()[0] == "musl" or any(Path("/lib").glob("ld-musl-*.so*")):
            suffix = "-musl"
    return f"{system}-{arch}{suffix}"


def sha256(path):
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def header_hash(path):
    value = 0xCBF29CE484222325
    for byte in path.read_bytes():
        value = ((value ^ byte) * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return value


def required_files(target):
    if target.startswith("windows-"):
        return ("opentui.h", "opentui-static.lib", "opentui.dll", "opentui.lib")
    return ("opentui.h", "libopentui.a")


def installed(destination, target):
    try:
        metadata = json.loads((destination / MARKER).read_text())
        return (
            metadata["version"] == VERSION
            and metadata["target"] == target
            and header_hash(destination / "opentui.h") == HEADER_FNV1A64
            and all(
                sha256(destination / name) == metadata["files"][name]
                for name in required_files(target)
            )
        )
    except (OSError, KeyError, ValueError):
        return False


def extract_archive(archive, destination):
    """Extract only ordinary relative files; reject links and path traversal."""
    with zipfile.ZipFile(archive) as source:
        for item in source.infolist():
            name = PurePosixPath(item.filename)
            mode = item.external_attr >> 16
            if (
                name.is_absolute()
                or ".." in name.parts
                or "\\" in item.filename
                or ":" in item.filename
                or stat.S_ISLNK(mode)
                or (stat.S_IFMT(mode) not in (0, stat.S_IFREG, stat.S_IFDIR))
            ):
                raise ValueError(f"unsafe archive entry: {item.filename!r}")
            target = destination.joinpath(*name.parts)
            if item.is_dir():
                target.mkdir(parents=True, exist_ok=True)
                continue
            target.parent.mkdir(parents=True, exist_ok=True)
            with source.open(item) as data, target.open("wb") as output:
                shutil.copyfileobj(data, output)
            target.chmod(0o755 if mode & 0o111 else 0o644)


def install(archive, destination, target):
    expected = SHA256[target]
    if sha256(archive) != expected:
        raise ValueError(f"SHA256 mismatch for {archive.name}; refusing to install")
    destination.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="opentui-", dir=destination.parent) as temp:
        staging = Path(temp) / "native"
        staging.mkdir()
        extract_archive(archive, staging)
        files = required_files(target)
        if not all((staging / name).is_file() for name in files):
            raise ValueError("archive is missing required native artifacts")
        if header_hash(staging / "opentui.h") != HEADER_FNV1A64:
            raise ValueError("native header does not match the pinned Rust bindings")
        (staging / MARKER).write_text(json.dumps({
            "version": VERSION,
            "target": target,
            "archive_sha256": expected,
            "files": {name: sha256(staging / name) for name in files},
        }, indent=2) + "\n")
        backup = Path(temp) / "previous"
        if destination.exists():
            destination.rename(backup)
        try:
            staging.rename(destination)
        except OSError:
            if backup.exists():
                backup.rename(destination)
            raise


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", choices=sorted(set(SHA256) | set(TARGETS)),
                        help="release platform or Rust target (defaults to this host)")
    parser.add_argument("--archive", type=Path, help="use a previously downloaded ZIP")
    parser.add_argument("--force", action="store_true", help="reinstall even when artifacts are valid")
    args = parser.parse_args(argv)
    target = TARGETS.get(args.target, args.target) if args.target else detect_target()
    # Keep Cargo's override useful for custom and cross-compilation setups.
    destination = Path(os.environ.get("OPENTUI_LIB_DIR", ROOT / ".opentui" / "native")).resolve()
    if not args.force and installed(destination, target):
        print(f"OpenTUI {VERSION} ({target}) is ready at {destination}")
        return 0
    name = f"opentui-native-v{VERSION}-{target}.zip"
    if args.archive:
        install(args.archive.resolve(), destination, target)
    else:
        url = f"https://github.com/anomalyco/opentui/releases/download/v{VERSION}/{name}"
        print(f"Downloading {name}...", flush=True)
        request = urllib.request.Request(url, headers={"User-Agent": "ode-opentui-setup"})
        with tempfile.TemporaryDirectory(prefix="ode-opentui-") as temp:
            archive = Path(temp) / name
            with urllib.request.urlopen(request, timeout=120) as response, archive.open("wb") as output:
                shutil.copyfileobj(response, output)
            install(archive, destination, target)
    print(f"Installed OpenTUI {VERSION} ({target}) at {destination}")
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (OSError, ValueError, zipfile.BadZipFile) as error:
        print(f"OpenTUI setup failed: {error}", file=sys.stderr)
        raise SystemExit(1)
