# Rebuilding the OpenTUI video library used by Ode

Unpack the Ode and OpenTUI source archives. The OpenTUI archive is the exact native release commit recorded in
`opentui-source.pin`. The native archive inventory is in Ode's
`vendor/opentui-native.json`. This companion includes the pinned FFmpeg and zlib
source archives. For the separate audio helper, use the matching target-specific
audio source archive from the same release.

In the OpenTUI tree, follow the prerequisites and target instructions in
`packages/native/README.md`. Use the Zig version in OpenTUI's `.zig-version` and
the Bun version in its `package.json`. Put the supplied FFmpeg and zlib archives
in `packages/native/.cache/ffmpeg/downloads/` under their original names. The
pinned build in `packages/native/scripts/build-ffmpeg.ts` verifies both hashes.
Run `bun run build` from `packages/native` for a host build. Apply any desired
FFmpeg modifications before compilation, then build the matching OpenTUI native
library and header. On Windows the video decoder prefix build requires a POSIX
host, as described in OpenTUI's native build instructions.

Point `OPENTUI_LIB_DIR` at the rebuilt native header and library directory when
building Ode from the supplied source with `cargo build --release --locked`.
Prepare the separate audio helper according to Ode's `PACKAGING.md`. Run Ode with
the same target and exercise video playback to verify the replaced library.
