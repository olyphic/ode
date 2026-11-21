# Read receipt terminal migration

The first two ignored tests in `tests/read_receipts.rs` replace the five PASS checkpoints in
the former `scripts/smoke-read-receipts.py`. They use the production `ode` binary, an isolated
passphrase-protected profile, and the authenticated synthetic localhost Matrix fixture.
Validation passed: all three native PTY cases completed against `target/debug/ode`
in 25.34 seconds, with no failures or skipped cases in the explicit ignored-test run.

| Previous checkpoint | Rust coverage |
| --- | --- |
| Count-only large group; private/self exclusion; searchable right panel; Members switch; keyboard room-ID clipboard; draft | `public_receipts_live_filters_context_keyboard_and_restart_preserve_privacy_and_draft`: exact marker-to-anchor association, exactly four public names/IDs inside the bounded right panel, composer `v` stays literal, Bob name filtering, Ctrl+backslash hide/restore retains query, Members lists all six members, raw room ID absent from the panel, Ctrl+L/Ctrl+H focus roundtrip and visible Tab focus on Copy room ID, exact OSC52 payload, unsent composer draft, unchanged receipt POST count. |
| Live exact positions; Here/Further ahead; Matrix-ID search; updates while open; no extra receipts/sends | Same test: Bob moves to the latest anchor, old markers lose Bob, Here precedes Carol and Further ahead precedes Bob, `@bob:` narrows the panel, Carol moves while that query remains active, clearing it exposes updated two-reader groups, latest-anchor Readers includes only Bob/Carol, receipt POST and message-send counters remain unchanged. |
| Compact modal; stored scoped/unthreaded positions and names after restart; no relogin or text-terminal avatar loads | Same test: resize to 80×36, require bounded central Readers fallback and filter Carol, restore draft, clean process exit, stop receipt emission, fresh process using the same profile recovers exact marker positions and contextual Bob/Carol names/IDs from SDK storage, unchanged login count, zero messages and avatar requests, clean terminal restoration. |
| Small groups mix actual authenticated 64×64 RGBA avatars with missing/failed initials; large group downloads nothing | `receipt_avatars_mix_fallbacks_hide_for_modals_and_restore_from_offline_disk_cache`: Kitty placement inspection, count-only group produces no media GET or graphics, live split into small groups, actual PNG encoding/RGBA header, 64×64 decoded dimensions, circular alpha and both fixture colors, Carol/Dave/Erin initials retained, exactly one authenticated 64×64 crop-thumbnail request each for successful Bob and failed Carol. |
| Modal suppresses/restores avatar placements; restart uses persistent avatar cache | Same test: explicit Kitty deletion events for every visible avatar ID, no active placement over command palette, actual normalized PNG returns on close without refetch, draft retained, clean process exit, disable media responses and receipt emission, fresh same-profile process restores real cached graphics without another Bob GET or password login, at most one new failed Carol attempt and no sends. |

Assertions inspect current vt100 cells inside native outlines, server counters, and decoded
Kitty PNG placements. They do not accept old transcript text, color escape substrings,
or an empty graphics set as proof of a displayed avatar. Synthetic credentials are
registered with the shared artifact redactor before authentication.

The complete avatar/cache case explicitly leaves terminal pixel dimensions unknown, matching
the former Python emulator and retaining its strict normalized 64×64 PNG assertion. A third
case, `receipt_avatars_with_known_cell_geometry_render_real_downsampled_rgba`, advertises
8×16-pixel cells and checks OpenTUI's legitimate 16×16 RGBA fit copy instead: circular
alpha, both original fixture colors, authenticated 64×64 crop requests, and missing/failed
initials. This separates normalized source/cache dimensions from native transport sizing.

Run against a prebuilt client:

```sh
ODE_TEST_BINARY="$PWD/target/debug/ode" cargo test -p ode-terminal-harness --locked \
  --test read_receipts -- --ignored --test-threads=1
```
