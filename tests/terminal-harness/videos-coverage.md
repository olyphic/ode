# Video playback terminal migration

`tests/videos.rs` ports all sixteen PASS checkpoints emitted by
`scripts/smoke-videos.py`, including both branches of its dynamic inline-preview
checkpoint. Tests run the fixed production binary in isolated passphrase profiles
against authenticated synthetic Matrix media. The checked-in eight-second MOV/MP4
clips contain H.264 video and AAC audio; no real accounts or external player are used.

| Former scenario / checkpoint | Rust assertion |
| --- | --- |
| MP4: Matrix thumbnail avoids downloading original; inline never autoplays | `mp4_matrix_thumbnail_and_native_playback_controls_preserve_the_draft` requires actual 32×16 thumbnail red/blue pixels and zero original requests before Play; decoded native pixels and frame uploads remain unchanged over 800 ms. |
| MOV: small no-thumbnail preview is authenticated and paused | `mov_generated_poster_and_native_playback_controls_preserve_the_draft` requires real generated PNG first-frame pixels, exactly one authenticated original fetch, and no advancing frames over 800 ms. Positive encoder coverage requires working `ffmpeg`; it never silently skips. |
| MP4 and MOV: modal removes/restores inline graphics (two checkpoints) | Both playback cases start with nonempty decoded poster placements, require explicit Kitty deletion events for each prior ID and zero active placements over the command palette, then require actual poster pixels after Escape. |
| MP4 and MOV: native advancement/pause/resume/seek/start/mute (two checkpoints) | Both cases require actual 63/64×32 opaque nonuniform decoded video pixels with all three color primaries. RGBA-content hashes must change during playback and resume; Space must freeze hashes, frame uploads, and the elapsed/duration clock. Right/Left seek at least five seconds forward/back, another forward seek precedes 0 resetting to zero, and mute visibly changes state. MP4 thumbnail cannot remain over the viewer. |
| MP4 and MOV: Escape restores poster and draft (two checkpoints) | Both cases require the viewer to close, actual inline poster pixels to return, scoped unsent draft retention, exactly one authenticated original fetch, and no outgoing message. |
| MP4 and MOV: terminal/private-file cleanup (two checkpoints) | Both cases assert private playback files exist and exclude group/other access on Unix, then verify clean exit, restored terminal state and no remaining playback files. |
| Unsupported video: explicit external fallback without GUI activation | `unsupported_video_offers_external_fallback_without_activating_it` requires the decoder error plus Open externally, exactly one authenticated original fetch, no false graphics, private files, Escape closure, no message send, clean terminal exit and tempfile removal. It never activates the external action. |
| Declared 15 MiB MOV: generated PNG before Play without autoplay | `fifteen_mib_generated_poster_persists_and_supports_pointer_and_enter_playback` requires decoded PNG first-frame pixels, stable upload count and exactly one authenticated fetch; declared size is 15 MiB even though the synthetic valid clip is tiny. |
| Room detour/return restores PNG and draft without download | Same case switches through actual sidebar room coordinates, requires no placements in the detour, actual PNG pixels on return, scoped draft retention and unchanged original request count. |
| Fresh-process restart restores PNG without original/tempfile/relogin | Same case exits and destroys the terminal, disables media endpoints, starts a new client on the same profile and requires actual cached PNG pixels, unchanged media/login counters and no private playback file. |
| Cached PNG pointer/Enter playback and cleanup | Same case restores the media endpoint, clicks the actual PNG placement rectangle, requires changing decoded native pixels, closes to actual PNG pixels, then presses Enter on the restored preview focus and again requires changing video pixels. Both activations share exactly one new authenticated original fetch, retain the scoped draft, and clean up files/terminal. |
| Failed optional encoder still yields paused native poster | `failed_optional_encoder_retains_a_paused_native_video_poster` selects the checked-in failing encoder launcher, requires its invocation marker plus actual decoded native pixels, then proves no autoplay through stable hashes/upload count and exactly one authenticated fetch. It checks private-file permissions, no message sends and cleanup. |

Graphics checks use decoded current Kitty placements and RGBA content, not labels,
image IDs, or upload counts alone. Unknown terminal pixel dimensions intentionally
match the former Python emulator, retaining source-sized 64×32 video/PNG observations.
Synthetic passwords, storage passphrases and tokens are registered before authentication.
All process/session and eventual-condition waits are bounded.

Run from this worktree against the fixed baseline:

```sh
ODE_TEST_BINARY=/Users/robb/Code/ode-worktrees/baseline/ode \
ODE_TEST_ARTIFACTS="$PWD/target/terminal-artifacts" \
CARGO_TARGET_DIR="$PWD/target" CARGO_BUILD_JOBS=2 \
rustup run 1.96 cargo test -p ode-terminal-harness --locked --test videos \
  -- --ignored --test-threads=1
```

The baseline SHA-256 is
`d28ef87e4085626f7af6dad4677e485e320ff38347762f90328471cf2fb74c6e`.

Validation: all five ignored native PTY cases passed against that baseline in 36.81 seconds.
