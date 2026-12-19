# Pinned OpenTUI bootstrap

This standalone Rust tool installs the native OpenTUI release used by this
checkout. Building the tool requires no existing OpenTUI library and does not
build the application, Matrix SDK, or OpenTUI bindings.

[`vendor/opentui-native.json`](../../vendor/opentui-native.json) is the canonical
native release inventory: version, per-platform archive SHA-256 digests and
expected header FNV-1a64. The build script derives the installer's constants from
that inventory; consistency tests compare it with the Rust binding version and
generated header fingerprint. Follow the [vendored dependency operator guide](../../docs/guides/vendored-dependencies.md)
when upgrading OpenTUI, including its separate Git-pinned Rust snapshot and
Rust/native compatibility checks. Serialize installation and native/application
builds when sharing a checkout and target directory.

```sh
cargo run -p ode-opentui-setup --locked --
cargo run -p ode-opentui-setup --locked -- --target x86_64-unknown-linux-musl
OPENTUI_LIB_DIR=/absolute/custom/native cargo run -p ode-opentui-setup --locked -- \
  --target darwin-arm64 --archive /absolute/release.zip --force
```

The default destination is this checkout's `.opentui/native`.
`OPENTUI_LIB_DIR` overrides it, including for cross compilation. `--target`
accepts the eight release platform names or the ten Rust target aliases from
the former Python installer. With no target, the tool detects macOS/Linux/Windows,
ARM64/x64, and musl (compiled target or a `/lib/ld-musl-*.so*` loader).
A validated existing installation is reused unless `--force` is supplied.
An empty override is rejected. Replacement also refuses the filesystem root,
checkout/current directory and their ancestors, Cargo/Git project directories,
and nonempty unrelated directories. An empty output directory is allowed; a
nonempty native directory is recognized by an ordinary `.ode-opentui.json`
marker, or an ordinary header plus native static
library. Damaged markers can therefore be repaired without permitting a valid
release archive to replace unrelated photos or a source checkout.

The inventory pins version `0.9.2`, all eight release SHA-256 digests, and the
Rust bindings' header FNV-1a64 `99dd2d0018a6caa3`. Downloads use HTTPS, at most
five redirects, a 15-second connection deadline, a 120-second total request/body
deadline, and a 256 MiB input bound. Local archives are copied into a private
snapshot and SHA-256 verified before parsing, so replacing the source path after
verification cannot substitute different extracted bytes.

Extraction preflights every entry before writing. It rejects absolute/traversing
paths, backslashes, colons, control/non-ASCII names, Windows device/trailing-dot
aliases, symlinks, special files, duplicate/case-conflicting paths, and file/parent
conflicts. Ordinary single-disk ZIPs are supported; ZIP64 and self-extracting
containers are unnecessary for these pinned releases. Limits are 4,096 entries,
256 MiB per file, 512 MiB total expanded bytes, and a maximum compression ratio
of 256 for files larger than 1 MiB. The original central-directory count is
checked before library parsing and against the parsed count because the ZIP
library otherwise coalesces duplicate raw names. Stream length and CRC errors
also fail the installation.

All native artifacts and license/attribution files are preserved. Windows
requires the header, static library, DLL and import library; Unix requires the
header and static library. The `.ode-opentui.json` schema remains compatible
with Python-generated markers. New markers hash every extracted regular file,
including dynamic libraries and licenses, and cache checks verify all recorded
files. Older markers recording only required artifacts remain readable; their
validation scope is consequently limited to those recorded files. Markers are
local cache metadata, not signatures against deliberate same-user edits to both
an artifact and its manifest.

A nonblocking OS file lock serializes installers in a destination parent.
Verified files are staged in a sibling temporary directory. The previous
installation is renamed to a backup before activation; activation failure
restores it. If restoration itself fails, the backup is retained outside
automatic temporary cleanup and its location is reported. A Windows sharing
violation while moving an in-use native library returns an error without
removing the old installation. If activation succeeds but old-file cleanup is
blocked, the new install remains valid and a cleanup warning reports the retained
staging directory. No force flag bypasses checksums, file validation or locking.

## Parity and regression coverage

| Former Python contract | Rust coverage |
| --- | --- |
| Supported host and musl selection | `detects_supported_hosts_musl_and_all_ten_aliases`, including all release names and ten target aliases. |
| Traversal and symlink rejection | `rejects_traversal_links_special_files_and_windows_path_aliases_before_writing`, with no files written outside or inside staging on preflight rejection. |
| Invalid download preserves existing installation | `invalid_checksum_preserves_existing_install_without_extraction`. |
| Valid install/cache reuse, licenses retained, damaged files rejected | `valid_install_reuses_marker_keeps_licenses_and_detects_all_artifact_tampering`, including legacy marker compatibility and new dynamic-library/license hashes. |
| Additional archive defenses | Duplicate raw names and case/file-parent conflicts; compression bombs; per-file, total expansion and entry-count metadata bounds; special files and portable Windows names. |
| Additional failure preservation | Missing artifacts, header mismatch, CRC failure, activation failure, failed rollback with retained backup, in-use Windows-style rename failure, competing writer and linked destination/artifact. A correctly checksummed fixture cannot replace unrelated/protected directories; empty and recognizable unmarked native directories still install correctly. |
| Network bounds | Local HTTP fixtures exercise unsuccessful status, excessive declared/streamed length, and reqwest's total timeout on a body stalled after successful response headers. |

```sh
cargo test -p ode-opentui-setup --locked
cargo clippy -p ode-opentui-setup --all-targets --locked -- -D warnings
```

Validation in the isolated bootstrap worktree includes a real pinned
`darwin-arm64` GitHub release install into its own `target/pinned-native`,
validated reuse, rejection of a forced invalid archive without changing that
install, and a fresh tool-only build with `OPENTUI_LIB_DIR` unset and no default
native directory. The repository's existing native installation is untouched.
All 19 original unit tests and strict tool Clippy passed on the native macOS
host. The vendor-workflow follow-up adds a native-inventory/Rust-binding
consistency test; it does not change the installed release or its checksums.

## Isolated audio decoder preparation

`--audio-native` uses this same setup entry point to build and verify a separate
minimal FFmpeg prefix for `ode-audio`; it never replaces the OpenTUI video library.
See [audio native preparation](../audio-native/README.md) for target commands,
source provenance, toolchain requirements, verification and pending native gates.

`--audio-helper` additionally builds the standalone locked release player, signs
it on macOS and prepares its verified binary plus matching rebuild/relink inputs.
`--audio-helper --verify` checks all prepared bytes/provenance and the current
source snapshot offline. See the audio guide for the artifact schema and macOS
14.2 helper floor; this does not raise Ode's own minimum version.
