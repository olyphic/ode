<!-- Modified for ode in 2026; derived from iamb. See NOTICE for attribution. -->
# Notes For Package Maintainers

## Native audio preparation

Before application builds, prepare both native installations:

```sh
cargo run -p ode-opentui-setup --locked --
cargo run -p ode-opentui-setup --locked -- --audio-helper
```

The second command builds the pinned, isolated FFmpeg/CPAL helper and records its
target, hashes, source inputs and matching source/relink archive. The application
build consumes verified local artifacts. See [audio preparation](tools/audio-native/README.md)
for POSIX prerequisites and the Windows decoder-prefix transfer step. Linux
helper builds additionally require ALSA development headers. Internal audio has
a macOS 14.2 minimum; this does not change the existing application's macOS floor.
Older-macOS audio fallback remains a validation gate before S7 acceptance.

`ODE_AUDIO_HELPER_DIR` can select an already prepared artifact directory for an
offline package build. It must contain `.ode-audio-helper.json`, the target
executable and matching relink archive. Target, source inventory and every file
hash are still checked. This is a build input, never a runtime executable search.
Nix uses the same canonical preparation tool with a checksum-verified local
FFmpeg archive and vendored Cargo sources.

The matching source/relink archive is retained in every built Ode binary and can
be exported without configuration, credentials, network access or terminal setup:

```sh
ode --export-audio-source matching-audio-source.tar.gz
tar -tzf matching-audio-source.tar.gz
```

The destination must not already exist. Ode verifies the embedded archive's
build-recorded SHA-256, creates the destination without overwriting an existing
file or symbolic link, and removes its partial output if writing fails. The archive
contains the helper source and lockfile, matching FFmpeg source/static libraries,
native provenance and notices, and rebuild/relink instructions. It remains
available after the build workspace and runtime media cache are removed.
Package maintainers may export this archive from the exact packaged executable
and install it alongside their source/license materials. Keep the archive paired
with that executable; do not substitute a later build's source bundle.

Received audio/voice playback and resume have native output evidence on macOS,
Windows and Ubuntu ARM64; see the
[live result record](docs/history/results/message-presentation-s7-audio-live.md).
Broader S7 acceptance and final optimized/package artifacts remain separate gates.
Repository GitHub Actions remain disabled; release automation is not an acceptance
result. Existing x86-64 package targets require their own native builds before
publishing; ARM64 VM tests do not establish x86-64 or KDE support.

## Linking Against System Packages

The default Cargo features for __ode__ will bundle SQLite. Package maintainers
may want to link against the system's native SQLite instead. To do so, you'll
want to build without the default features, and explicitly add back in `desktop`
(assuming you want notifications and native file picking):

```
% cargo build --release --no-default-features --features=desktop
```

## Release Optimization

Standard release builds use optimization level 2, ThinLTO, one codegen unit,
symbol stripping, and panic unwinding:

```
% cargo build --release --locked
```

The `release-lto` profile additionally enables full LTO:

```
% cargo build --profile release-lto
```

Note that this [can fail][ring-lto] in some build environments if both Clang
and GCC are present.

## Automated Packages

The manual **Release packages** workflow builds Ode on native Ubuntu 24.04
runners for x64 and ARM64, macOS 15 runners for Intel and Apple Silicon, and a
Windows x64 MSVC runner. It uses the pinned Rust toolchain and the ThinLTO
`release` profile. It prepares both the OpenTUI library and audio helper and
checks that the resulting archive contains the exact built executable. Linux
uses glibc and includes ALSA development headers for the audio helper build.

Leave the tag input blank for a rehearsal. The jobs verify the archives on their
runners and retain only target manifests. The Windows decoder handoff includes
its matching FFmpeg source and notices. For an approved release, pass an existing
version tag on main that matches the root Cargo version. The assembly job
requires every target, verifies hashes, and prepares the source companions and
`SHA256SUMS`. The final job attaches the set to a draft for maintainer review.
Add optional curated notes at `docs/release-notes/<tag>.md`.

The tag path requires `ODE_BINARY_DISTRIBUTION_READY=true`. Set it after the
native installation and relink verification in the
[release plan](docs/planning/releases.md). Linux tarballs, macOS tarballs and a
Windows ZIP are the initial formats. Debian and RPM installation verification
is tracked separately.

## Documentation

In addition to the compiled binary, there are other files in the repo that
you'll want to install as part of a package:

<!-- Please keep in sync w/ the `deb`/`generate-rpm` sections of `Cargo.toml` -->
| Repository Path         | Installed Path (may vary per OS)                |
| ----------------------- | ----------------------------------------------- |
| /ode.desktop           | /usr/share/applications/ode.desktop            |
| /config.example.toml    | /usr/share/ode/config.example.toml             |
| /config.full.toml       | /usr/share/ode/config.full.toml                |
| /docs/ode.svg          | /usr/share/icons/hicolor/scalable/apps/ode.svg |
| /docs/ode.1            | /usr/share/man/man1/ode.1                      |
| /docs/ode.5            | /usr/share/man/man5/ode.5                      |
| /docs/ode.metainfo.xml | /usr/share/metainfo/ode.metainfo.xml           |

[ring-lto]: https://github.com/briansmith/ring/issues/1444
[rustls]: https://crates.io/crates/rustls

## Third-party notices and corresponding source

Ode credits iamb in NOTICE and distributes its own code under Apache-2.0.
Release packages must also include the applicable third-party license and
attribution files for the exact target. Collect the notices shipped in the
verified OpenTUI native archive, including its FFmpeg source and build notes,
and the notices for the linked Rust dependencies.

OpenTUI's video library and Ode's audio helper each statically link a separate
LGPL FFmpeg build. For each release target, pair the executable with matching
source, configuration, changes, and build instructions sufficient to rebuild
and relink both components. Use the audio export described above for the helper.
For video, start with FFMPEG-SOURCE.md in the pinned OpenTUI native archive and
the corresponding upstream native source. Verify the rebuild and relink against
Ode before distributing a binary. See [FFmpeg's licensing guidance](https://ffmpeg.org/legal.html).
