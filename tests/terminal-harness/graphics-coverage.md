# Kitty graphics inspection

`src/kitty.rs` consumes raw PTY chunks and uses `vt100` to track cursor position.
It decodes direct RGB, RGBA and PNG transmissions, including Kitty chunking and
zlib compression. Tests can inspect actual RGBA pixels, upload generations,
source rectangles, cell geometry, active placements, deletions, and query replies.
Debug output and event history contain metadata, never image bytes.

Buffers, decoded dimensions, stored images, placements and event history are
bounded. Malformed data, decompression overflow, invalid dimensions, unknown
image placements, and unsupported external-file/shared-memory transports fail
explicitly. This is an inspector for the direct-transfer subset used by ode,
not a general terminal graphics implementation.

The ordinary library tests cover split escape/header/base64 boundaries, native
RGB/RGBA/PNG colors and alpha, compression, reused image IDs, chunk interruption,
placement/deletion semantics, query replies, and malformed/oversized input:

```sh
cargo test -p ode-terminal-harness --locked --lib
```

These tests need neither a built ode executable nor the OpenTUI native library.

The ignored `graphics_stream` scenario runs the actual application against a
synthetic localhost Matrix fixture and forces native Kitty output. It requires a
placed image with the fixture's exact red/blue pixels, one authenticated media
download, explicit removal while a command palette covers the chat, and cached
restoration after closing the palette. The composer draft remains unsent.

```sh
ODE_TEST_BINARY="$PWD/target/debug/ode" cargo test -p ode-terminal-harness --locked \
  --test graphics_stream -- --ignored --test-threads=1
```

The full `images_blocks` and `images_kitty` scenarios now cover the retired
Python image retry/original/viewer/zoom/pan/restart assertions. Their complete
[parity map](images-coverage.md) records pixel and HTTP evidence. Large originals
may be downsampled by the pinned native renderer at fit size, so distinct
original-only colors identify the source without freezing a raster optimization.
Panning must change actual source geometry or decoded pixels; IDs and redraw
generation changes alone cannot satisfy that assertion. Multi-chunk frame
transitions use bounded readiness waits, with historical events still checking
that inline thumbnails were never retransmitted behind the viewer.

The [read receipt](read-receipts-coverage.md) and
[Space avatar](space-avatars-coverage.md) suites also inspect circular avatar
pixels, clipped placements, modal deletion, shared requests and persistent cache
reuse. Explicit unknown pixel geometry retains the former emulator's strict
64×64 PNG checks; a known 8×16-cell case checks OpenTUI's downsampled 16×16 RGBA.

[Video playback](videos-coverage.md) and [video uploads](video-uploads-coverage.md)
now also use this inspector: playback requires changing decoded RGBA content,
paused pixels/clocks, and native poster restoration; upload checks compare real
placed pixels with the uploaded PNG. The former Python graphics/Matrix/PTY
helpers have been retired after their final video consumers reached parity.
