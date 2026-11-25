# Image terminal parity

This checklist covers all seven checkpoints from the former
`smoke-login.py --images` path and all eight from `smoke-kitty-images.py`.
The replacement tests use isolated passphrase-protected profiles and a localhost
Matrix fixture. They register synthetic passwords, passphrases and tokens before
authentication; no OS credential store or personal account is accessed.

The seven Blocks rows below map to
`images_blocks::blocks_retry_original_controls_and_offline_cache_survive_a_fresh_process`
([source](tests/images_blocks.rs)). The eight Kitty rows map to
`images_kitty::kitty_image_retry_original_pan_modal_cleanup_and_cached_restore`
([source](tests/images_kitty.rs)). Run each against the same freshly built binary:

```sh
ODE_TEST_BINARY="$PWD/target/debug/ode" cargo test -p ode-terminal-harness --locked \
  --test images_blocks -- --ignored --test-threads=1
ODE_TEST_BINARY="$PWD/target/debug/ode" cargo test -p ode-terminal-harness --locked \
  --test images_kitty -- --ignored --test-threads=1
```

The Blocks and Kitty targets exercise separate output paths. Blocks assertions
inspect image glyphs and fixture RGB cell colors through `vt100`; Kitty assertions
inspect decoded RGBA pixels, upload events, placement geometry and deletions
through the bounded shared graphics inspector. Seeing a filename or terminal
escape sequence alone does not prove that an image rendered.

| Python checkpoint | Concrete Rust assertion |
| --- | --- |
| Blocks: corrupt inline image shows an actionable fallback without crashing | Initial corrupt thumbnail yields Retry image; exactly one authenticated thumbnail request, no original request |
| Blocks: Retry image paints real PNG colors through native Blocks | One explicit retry gives exactly two authenticated thumbnail requests; real fixture RGB colors and block glyphs appear; error fallback disappears; supplied thumbnail does not fetch original |
| Blocks: clicking the picture fetches the distinct full original | Click a rendered image cell; exactly one authenticated original request; viewer paints more than twelve image rows and more rows than the thumbnail, from the 1600×1200 original |
| Blocks: keyboard zoom, pan, fit and Escape preserve the draft | Enhanced Ctrl+= followed by legacy `+` gives exactly 2× fit (the modified key does not zoom), arrows/PageDown change the visible pixel crop while remaining in the viewer, `0` resets fit, Escape closes; composer-scoped draft remains; original count stays one |
| Blocks: normal exit restores the terminal | Successful Ctrl+Q, registered-secret masking, alternate-screen restoration and Unix termios checks |
| Blocks: a fresh process restores the saved session and cached thumbnail | Quit/drop first process, retain same profile/server/source; a new terminal paints both exact fixture colors even with media HTTP disabled; no additional media request, password login or logout |
| Blocks: original cache survives restart and supports zoom | Click newly rendered cached thumbnail; full-sized original paints, enhanced Shift+plus zooms, Escape restores new draft; thumbnail/original request counts remain unchanged |
| Kitty: native output uploads and places inline thumbnail | Retry corrupt source; decoded thumbnail pixels and a live placement are present; exactly two authenticated thumbnail requests |
| Kitty: opening a cell overlay deletes inline graphics | Record existing image IDs and event boundary; opening palette leaves no active placement and explicitly deletes prior inline IDs |
| Kitty: closing overlay restores cached inline placement | Escape palette; inline thumbnail pixels/placement return without another download |
| Kitty: original viewer removes inline placements despite ID reuse | Open contextual View image; a larger native raster carrying the distinct original-only RGB palette becomes placed after exactly one authenticated original fetch; nonempty prior inline IDs captured before message selection are explicitly deleted, no thumbnail remains active |
| Kitty: raw SGR wheel/drag/release affect crop without activating Close | Wheel-up zooms; raw drag changes actual source rectangle fields or the visible RGBA fingerprint, excluding placement location, IDs and repaint generations; release over Close leaves viewer open; motion after release cannot pan; wheel-down returns to fit |
| Kitty: zoom, pan, fit and resize never restore inline graphics behind viewer | Exercise keys and resize; no thumbnail placement or thumbnail upload from immediately before viewer opening onward; full viewer placement remains |
| Kitty: closing viewer removes original and restores cached inline graphics | Escape restores only thumbnail placements and composer draft; exact authenticated thumbnail/original counts stay two/one |
| Kitty: normal exit restores terminal settings | Successful Ctrl+Q, masking, alternate screen and Unix termios checks |

The pinned native renderer may downsample a large source at fit zoom when its
pixel area is at least four times the drawable area. Therefore, the Kitty test
identifies the original by its distinct fixture-only RGB palette, larger rendered
raster and exact authenticated source request, rather than requiring the transmitted
fit raster to retain the source's 1600×1200 dimensions. Pan must change actual
source geometry or visible RGBA pixels, not merely an image ID or repaint count.

Validation on the freshly rebuilt macOS application: the final complete terminal
run passed all 21 cases, including Blocks in 8.34 seconds and Kitty in 7.56 seconds.
Workspace tests passed 537 unit tests (518 application and 19 harness), including
one-shot corrupt media/disabled HTTP observations and chunked graphics retention.
Strict workspace Clippy and the Windows GNU harness cross-compilation check
passed. All 20 exact Linux CI case registrations were verified from Cargo's
ignored-test lists; macOS additionally registers the native configuration-layer
case. The Windows check compiles the harness without running a Windows terminal.

The Kitty case waits for completed native images after every key transition;
it does not assume a large raw graphics transfer finishes within a fixed sleep.
Graphics parsers receive the complete raw stream, while retained failure
transcripts exclude APC image payloads. Text and cumulative raw-stream budgets
remain independently bounded. The earlier
`graphics_stream::native_kitty_pixels_and_modal_cleanup_are_observed_without_refetching`
case remains a foundation check, rather than a substitute for this full image
interaction and persistence coverage.
