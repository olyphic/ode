# Space avatar terminal parity

Source: all behaviors in the former `scripts/smoke-space-avatars.py`.
Its five PASS print sites execute six times because the row/disclosure navigation
checkpoint runs in both graphics and text modes. The two Rust cases cover those
six runtime checkpoints separately:

- `space_avatars::kitty_space_avatars_share_sources_clip_through_navigation_and_survive_restart`
- `space_avatars::text_space_rows_keep_initials_and_drafts_without_loading_avatar_media`

```sh
ODE_TEST_BINARY="$PWD/target/debug/ode" cargo test -p ode-terminal-harness --locked \
  --test space_avatars -- --ignored --test-threads=1
```

The fixture supplies real joined `m.space` rooms with `m.room.avatar` and
`m.space.child` state, forty joined Gallery children, three stable receipt anchor
messages, public scoped/unthreaded reader positions, and shared Bob/Carol avatar
URIs. Only Bob's authenticated thumbnail succeeds; Carol's thumbnail returns
404, and Cedar has no avatar URL. All profiles, passphrases and media belong to
local disposable fixtures. No existing accounts or OS credential store is used.

| Python runtime checkpoint | Rust assertion |
| --- | --- |
| Graphics: a real Space PNG aligns with disclosure/name; missing/failed initials remain; read/sidebar consumers share one request | Kitty case: decoded circular avatar pixels/alpha on Atlas's actual sidebar row, 2-column × 1-row placement before its name, another real reader placement in the chat, Broken/Cedar initials; exactly one Bob (HTTP 200) request and one Carol (HTTP 404) request, both authenticated `64×64` `crop` thumbnail routes |
| Graphics: Space row/disclosure activation toggles exactly once; child navigation restores the draft | Kitty case: alternating row/disclosure clicks close/open Atlas twice, checking actual child-row presence after each activation; open Atlas chat, return to 00 Lobby, and recover the composer-scoped unsent draft |
| Graphics: long rows scroll/filter/resize/collapse with clipped graphics and modal cleanup without refetch | Kitty case: End actually scrolls forty children out and reveals Zenith's real avatar; Home restores Atlas; Cedar filtering removes hidden placements; resize to 76×28 and back; collapse Gallery and require both Atlas/Zenith avatar placements; collapse/reopen Spaces; palette explicitly deletes all sidebar/reader placements and Escape restores real cached pixels. Every visible sidebar placement stays inside bounds derived from the current sidebar, search field and Join action; shared request counts stay one per source |
| Graphics: shared cache survives restart with unavailable source and no re-login | Kitty case: quit/drop the process, keep the same profile/server, disable Bob HTTP and stop new receipt events; ordinary saved-session startup must restore both sidebar and reader avatars with clipped placements, no extra Bob request/password login/logout/message, and at most one extra Carol failure |
| Text: row/disclosure activation and child navigation preserve the draft | Text case independently repeats the same close/open cycle and real child-room navigation, then verifies the original composer draft |
| Text: initials remain without avatar HTTP and the terminal restores cleanly | Text case uses graphics disabled with Blocks protocol; Broken/Cedar initials and Atlas children remain; before/after navigation there are zero avatar requests and zero message sends; Ctrl+Q restores terminal state |

Every process uses `Terminal::quit_cleanly` for exit status, registered-secret
masking, alternate-screen restoration and Unix termios. Exact sidebar labels and
actual viewport bounds scope assertions so chat headers, offscreen rows or old
image IDs cannot satisfy the tests. Restart uses a new PTY/parser and the same
saved profile; cached graphics cannot be inherited from the first terminal.

The full Space graphics case explicitly sets `unknown_pixel_size: true`, matching
the old Python terminal's absent pixel-size report: the PTY reports zero pixels
and answers no pixel-size query. This preserves the strict 64×64 PNG/circular-alpha
check while still observing actual cell positions and clipping. The text case
uses normal geometry with graphics disabled. Default known 8×16 cell rendering can
legitimately downsample 64×64 source avatars to 16×16 RGBA; that separate native
resampling check is
`read_receipts::receipt_avatars_with_known_cell_geometry_render_real_downsampled_rgba`
and belongs to the read-receipt coverage map.

Both Space cases passed against the rebuilt native application on macOS:
2 passed, 0 failed, in 16.05 seconds. Final
workspace and cross-platform validation is coordinated separately. Decoded
pixel/alpha assertions remain explicit; native resampling is not inferred from
a filename or a successful HTTP response alone.
