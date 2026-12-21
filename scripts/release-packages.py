#!/usr/bin/env python3
"""Assemble an Ode download from a native build and validate a complete release set."""

import argparse
import hashlib
import json
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import tempfile
import tomllib
import zipfile

ROOT = Path(__file__).resolve().parents[1]
NOTICE_SUPPLEMENTS = ROOT / "tools" / "release-notices"
TARGETS = {
    "x86_64-unknown-linux-gnu": "ubuntu-24.04",
    "aarch64-unknown-linux-gnu": "ubuntu-24.04-arm",
    "x86_64-apple-darwin": "macos-15-intel",
    "aarch64-apple-darwin": "macos-15",
    "x86_64-pc-windows-msvc": "windows-latest",
}


def version():
    return tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def revision():
    return subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()


def names(target):
    stem = f"ode-v{version()}-{target}"
    return [
        stem + (".zip" if "windows" in target else ".tar.gz"),
        stem + "-audio-source.tar.gz",
    ]


def cargo_notices(target, dest):
    """Record license expressions and upstream notice files for the build graph."""
    dest.mkdir()
    supplements = json.loads((NOTICE_SUPPLEMENTS / "upstream.json").read_text(encoding="utf-8"))
    records = []
    mpl_sources = set()
    for manifest, package in [("Cargo.toml", "ode"), ("tools/ode-audio/Cargo.toml", "ode-audio")]:
        data = json.loads(subprocess.check_output(
            ["cargo", "metadata", "--locked", "--format-version", "1",
             "--filter-platform", target, "--manifest-path", manifest], cwd=ROOT,
        ))
        # The metadata resolve graph can include inactive features or dependencies
        # selected by other workspace members. Use the actual package's build tree.
        tree = subprocess.check_output(
            ["cargo", "tree", "--locked", "--target", target, "--manifest-path", manifest,
             "--package", package, "--edges", "normal,build", "--prefix", "none", "--format", "{p}"],
            cwd=ROOT, text=True,
        )
        selected = {tuple(line.split(maxsplit=2)[:2]) for line in tree.splitlines()}
        for entry in data["packages"]:
            if (entry["name"], f'v{entry["version"]}') not in selected:
                continue
            if entry["source"] is None and entry["name"] in {package, "ode-matrix-store", "ode-credential-store"}:
                continue
            folder = Path(entry["manifest_path"]).parent
            label = f'{entry["name"]}-{entry["version"]}'
            files = sorted(p for p in folder.iterdir()
                           if p.is_file() and p.name.upper().startswith(
                               ("LICENSE", "LICENCE", "NOTICE", "COPYING", "COPYRIGHT")))
            if entry["license_file"]:
                declared = (folder / entry["license_file"]).resolve()
                if declared.is_file() and declared not in files:
                    files.append(declared)
            upstream = supplements.get(label)
            if not files and upstream:
                vcs = json.loads((folder / ".cargo_vcs_info.json").read_text(encoding="utf-8"))
                assert vcs["git"]["sha1"] == upstream["revision"], f"Unexpected source for {label}"
                files = [NOTICE_SUPPLEMENTS / name for name in upstream["files"]]
            if not files and folder == ROOT / "vendor/opentui/packages/rust/crates/opentui":
                files = [ROOT / "vendor" / "opentui" / "LICENSE"]
            assert files, f"Missing license or attribution files for {label}"
            target_dir = dest / package / label
            target_dir.mkdir(parents=True, exist_ok=True)
            for path in files:
                shutil.copyfile(path, target_dir / path.name)
            records.append({
                "graph": package, "name": entry["name"], "version": entry["version"],
                "license": entry["license"], "files": [p.name for p in files],
            })
            if upstream:
                records[-1]["upstream"] = upstream
            if "MPL-2.0" in (entry["license"] or ""):
                assert entry["source"] == "registry+https://github.com/rust-lang/crates.io-index", label
                url = f'https://static.crates.io/crates/{entry["name"]}/{label}.crate'
                mpl_sources.add(f"{label}  {url}")
    (dest / "inventory.json").write_text(json.dumps(sorted(
        records, key=lambda entry: (entry["graph"], entry["name"], entry["version"])
    ), indent=2) + "\n", encoding="utf-8")
    if mpl_sources:
        (dest / "MPL-SOURCES.txt").write_text(
            "Source code for the following components is available in the exact crate "
            "archives below under the Mozilla Public License, version 2.0.\n\n"
            + "\n".join(sorted(mpl_sources)) + "\n",
            encoding="utf-8",
        )


def verify_archive(path, stage):
    expected = {p.relative_to(stage).as_posix(): digest(p)
                for p in stage.rglob("*") if p.is_file()}
    if path.suffix == ".zip":
        with zipfile.ZipFile(path) as archive:
            assert sorted(archive.namelist()) == sorted(expected), "Unexpected ZIP contents"
            for name, checksum in expected.items():
                with archive.open(name) as stream:
                    assert hashlib.file_digest(stream, "sha256").hexdigest() == checksum, name
    else:
        with tarfile.open(path) as archive:
            members = archive.getmembers()
            assert all(m.isfile() for m in members), "Unexpected tar entry type"
            assert sorted(m.name for m in members) == sorted(expected), "Unexpected tar contents"
            for member in members:
                with archive.extractfile(member) as stream:
                    assert hashlib.file_digest(stream, "sha256").hexdigest() == expected[member.name]


def pack(target, binary, output):
    output.mkdir(parents=True, exist_ok=True)
    binary = binary.resolve(strict=True)
    archive_name, source_name = names(target)
    source = (output / source_name).resolve()
    with tempfile.TemporaryDirectory(prefix="ode-release-") as temp:
        stage = Path(temp)
        executable = stage / ("ode.exe" if "windows" in target else "ode")
        shutil.copy2(binary, executable)
        reported = subprocess.check_output([str(executable), "--version"], text=True, timeout=30)
        assert re.match(rf"^ode {re.escape(version())}(?:\s|$)", reported), reported
        subprocess.run([str(executable), "config", "schema"], stdout=subprocess.DEVNULL,
                       check=True, timeout=30)
        subprocess.run([str(executable), "--export-audio-source", str(source)], check=True, timeout=60)
        with tarfile.open(source) as audio:
            entries = audio.getnames()
            for suffix in ("native/ffmpeg-source.tar.xz", "native/LICENSE-FFMPEG", "helper/Cargo.lock"):
                assert any(name == suffix or name.endswith("/" + suffix) for name in entries), suffix
        for name in ("LICENSE", "NOTICE"):
            shutil.copyfile(ROOT / name, stage / name)
        native = ROOT / ".opentui/native"
        notices = stage / "licenses" / "opentui"
        notices.mkdir(parents=True)
        for name in ("LICENSE", "LICENSE-FFMPEG", "FFMPEG-SOURCE.md"):
            assert (native / name).is_file(), f"Missing OpenTUI {name}"
        for file in native.iterdir():
            if file.is_file() and file.name.startswith(("LICENSE", "AUTHORS-", "PATENTS-", "FFMPEG-SOURCE")):
                shutil.copyfile(file, notices / file.name)
        cargo_notices(target, stage / "licenses" / "rust")
        (stage / "INSTALL.txt").write_text(
            "Extract the archive and run ode (ode.exe on Windows) from a terminal.\n"
            "For installation instructions and platform notes, see https://github.com/olyphic/ode/releases.\n"
            "Ode uses FFmpeg under the LGPL version 2.1 or later.\n"
            f"Matching audio-helper source and relink inputs: {source_name}\n"
            f"Matching OpenTUI video source and relink inputs: ode-v{version()}-video-source.tar.gz\n",
            encoding="utf-8",
        )
        package = output / archive_name
        files = sorted(path for path in stage.rglob("*") if path.is_file())
        if package.suffix == ".zip":
            with zipfile.ZipFile(package, "x", compression=zipfile.ZIP_DEFLATED) as archive:
                for path in files:
                    archive.write(path, path.relative_to(stage).as_posix())
        else:
            with tarfile.open(package, "x:gz") as archive:
                for path in files:
                    archive.add(path, arcname=path.relative_to(stage).as_posix())
        verify_archive(package, stage)
        assert digest(binary) == digest(executable), "Staged binary differs from the build"
    (output / "manifest.json").write_text(json.dumps({
        "target": target, "revision": revision(), "version": version(),
        "binary_sha256": digest(binary),
        "files": {name: digest(output / name) for name in names(target)},
    }, indent=2) + "\n", encoding="utf-8")


def collect(inputs, output, expected_revision):
    assert {p.name for p in inputs.iterdir()} == {f"package-{target}" for target in TARGETS}
    output.mkdir()
    for target in TARGETS:
        folder = inputs / f"package-{target}"
        manifest = json.loads((folder / "manifest.json").read_text(encoding="utf-8"))
        assert manifest["target"] == target and manifest["revision"] == expected_revision
        assert manifest["version"] == version() and set(manifest["files"]) == set(names(target))
        assert {p.name for p in folder.iterdir()} == {"manifest.json", *names(target)}
        for name, checksum in manifest["files"].items():
            assert digest(folder / name) == checksum, name
            shutil.copyfile(folder / name, output / name)
        shutil.copyfile(folder / "manifest.json", output / f"manifest-{target}.json")
    write_checksums(output)


def write_checksums(output):
    (output / "SHA256SUMS").write_text("".join(
        f"{digest(path)}  {path.name}\n" for path in sorted(output.iterdir())
        if path.is_file() and path.name != "SHA256SUMS"
    ), encoding="utf-8")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("matrix")
    commands.add_parser("version")
    package = commands.add_parser("pack")
    package.add_argument("target", choices=TARGETS)
    package.add_argument("binary", type=Path)
    package.add_argument("output", type=Path)
    assembly = commands.add_parser("collect")
    assembly.add_argument("inputs", type=Path)
    assembly.add_argument("output", type=Path)
    assembly.add_argument("revision")
    checksums = commands.add_parser("checksums")
    checksums.add_argument("output", type=Path)
    args = parser.parse_args()
    if args.command == "matrix":
        print(json.dumps({"include": [{"target": t, "runner": r} for t, r in TARGETS.items()]}))
    elif args.command == "version":
        print(version())
    elif args.command == "pack":
        pack(args.target, args.binary, args.output)
    elif args.command == "collect":
        collect(args.inputs, args.output, args.revision)
    elif args.command == "checksums":
        write_checksums(args.output)


if __name__ == "__main__":
    main()
