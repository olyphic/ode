# Audio decoder native preparation

The isolated `ode-audio` helper links its own decode-only FFmpeg. It does not link
OpenTUI's video library into the helper or add FFmpeg to Ode's Rust process.
The existing native setup tool owns preparation and verification:

```sh
cargo run -p ode-opentui-setup --locked -- --audio-native
cargo run -p ode-opentui-setup --locked -- --audio-native --target aarch64-pc-windows-msvc
cargo run -p ode-opentui-setup --locked -- --audio-native --verify
```

Build prefixes are `.opentui/audio-native/<Rust target>`. Pass that absolute path
as `ODE_AUDIO_FFMPEG_DIR` when building the helper. Source preparation requires a
POSIX host, `make` and a C compiler. macOS targets use Apple's SDK and clang;
Linux and Windows targets use Zig. Windows prefixes are cross-built on a POSIX
host, copied to the equivalent location in Windows, then checked with
`--audio-native --verify`. Final MSVC linking and real native output remain
required gates; a cross-built static archive is not evidence that those gates pass.

FFmpeg's build-time tools also require a host C compiler. Preparation passes
`--host-cc=cc` explicitly instead of relying on FFmpeg's `gcc` default. Set
`HOST_CC` when the host compiler has another name or an absolute path (as in a
strict Nix build); an empty override fails. This is independent of the target
decoder compiler and is recorded in the actual configuration arguments.

[`ffmpeg.json`](ffmpeg.json) pins the same FFmpeg 9.0.2 source archive and SHA-256
as OpenTUI 0.9.2's existing native video provenance. Audio uses its own configuration
and prefix: static avformat, avcodec, avutil and swresample, Ogg/WAV/MP3 demuxers,
Opus/MP3 float and little-endian PCM decoders. Network, external-library detection,
programs, shared libraries, video, encoders, GPL and nonfree components are disabled.
Assembly is disabled initially to avoid introducing a second assembler bootstrap;
A0 records measured performance before support is accepted. There is no runtime
compiler, download or PATH-selected FFmpeg executable.

Offline builders can set `ODE_AUDIO_SOURCE_ARCHIVE` to a regular local copy of
the pinned FFmpeg source archive. Preparation copies it with the same size limit
and verifies the same SHA-256 before extraction; linked, oversized or changed
inputs fail. This selects build input only and never changes runtime behavior or
the decoder configuration. Verification of an existing prefix remains offline.

Linux applies the existing OpenTUI recipe's `HAVE_SYSCTL=0` configuration fix:
Zig's compatibility detection otherwise selects a removed `sys/sysctl.h` header.
The generated configuration is included and hashed in each prefix, and recipe
revision changes invalidate older preparation markers.

Windows uses the UCRT declarations and disables MinGW ANSI stdio wrappers so
the static decoder can link into the native MSVC helper without a separate MinGW
runtime. The target prefix retains the toolchain's MinGW header license. Native
MSVC linking and dependency inspection must still prove the resulting closure;
successful cross-compilation alone is insufficient.

The tool verifies source bytes before extraction and records configure arguments,
compiler/version, target, exact source archive, generated configuration, every
installed file's SHA-256 and `LICENSE-FFMPEG` in the prefix. Source and notice are
retained for redistribution/relinking alongside the static decoder. The local
`.ode-audio-ffmpeg.json` marker is cache metadata, not a signature against edits by
its owner. `--verify` performs no build or download and rejects missing/changed
artifacts and linked files. Cache validation does not prove native output.

Preparation has a separate nonblocking OS lock and stages beside its target
prefix. It never modifies `.opentui/native` or the pinned OpenTUI video inventory.
An existing recognized audio prefix is replaced only after the new one verifies;
activation failure restores it, and restoration failure preserves the backup.
Unrecognized directories are never replaced, including with `--force`.

Helper packaging must preserve this source, license, configuration and build recipe
and verify the target-specific helper and static dependency closure. A0 still
requires audible native play/pause/seek/stop, peak-memory measurement, Windows
runtime closure, and signing/installer checks before implementation can depend on
this architecture.

## Prepared helper artifact

On each native build host, one explicit command prepares/reuses the native prefix,
then invokes the standalone locked release helper build and stages its artifact:

```sh
cargo run -p ode-opentui-setup --locked -- --audio-helper
cargo run -p ode-opentui-setup --locked -- --audio-helper --verify
```

Windows first needs its verified POSIX-prepared native decoder prefix copied into
place. Helper preparation is native-host only; `--verify` can inspect a prepared
cross-target artifact without building or downloading. The Cargo invocation is in
the setup CLI, never a Cargo build script. `--force` rebuilds/repackages only the
helper; decoder preparation remains independently verified.

The result is `.opentui/audio-helper/<Rust target>/`, containing `bin/ode-audio`
(`.exe` on Windows), `relink-source.tar.gz`, licenses and `.ode-audio-helper.json`.
The marker records target, protocol, helper hash, every artifact hash, matching
workspace source hashes, complete native provenance and its marker hash. Offline
verification rejects changed helper/bundle/native bytes and stale source snapshots.
This is local cache verification; markers are not release signatures. A lock,
sibling staging and rollback protect a previous recognized installation. Neither
`--force` nor verification treats unrelated/linked directories as disposable.

The relink bundle contains the standalone helper source, Cargo.lock, matching
native libraries/headers, pinned FFmpeg source archive, configuration, notices and
exact preparation sources. Its optional Python 3.12+ rebuild utility reproduces the
native prefix for relinking without relying on a release server; normal setup and
runtime require no Python. Keep this bundle with the distributed helper. Dependency
notice/distribution review remains part of final release packaging.

CPAL 0.18.2 documents macOS 14.2 as its CoreAudio minimum. Helper preparation sets
`MACOSX_DEPLOYMENT_TARGET=14.2`, signs the resulting executable ad hoc and verifies
its signature. Decoder objects compiled for macOS 13 are compatible with that
higher final helper floor. This does not change Ode's own deployment floor;
older systems must receive a truthful unavailable-audio fallback. Loopback test
capture needs macOS 14.6+. Host proc-macro dylibs are left unstripped to avoid the
current linker’s LINKEDIT alignment fault; the shipped helper retains its release
strip setting. Windows uses its no-console subsystem and standard system/runtime
libraries; native dependency inspection remains mandatory.

Preparing these assets does not implement Matrix admission, playback UI or the
application's verified helper consumption. Those are separate integration gates.
