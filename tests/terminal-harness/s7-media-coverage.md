# Received S7 PTY cases

These opt-in tests run the prebuilt application against a real local MatrixFixture
and native PTY. Source registration is not execution evidence. The coordinator
records exact app hashes and actual platform results.

- `received_locations_copy_canonical_values_and_reject_invalid_edits`: a received
  valid static location exposes explicit copy/map controls. Keyboard Copy produces
  exact canonical coordinates and geo URI through actual OSC52 output in wide and
  narrow layouts. Accepted replacement events with out-of-range coordinates and
  an unsupported CRS remove coordinate/map actions from the retained inspector.
  The unsent draft remains unchanged and no Matrix media is fetched. The test
  never opens a browser; the VM matrix owns explicit map destination proof.
- `received_gallery_sixth_audio_keyboard_actions_keep_parent_and_draft`: a received
  image/file/audio/video/unknown/audio gallery has two same-kind items, including
  audio beyond the four-item inline bound. At both 140- and 76-column layouts,
  bounded Tab traversal finds the unique sixth-item Save control; reverse Tab then
  activates its compact Play and Expand controls through the actual ordered focus
  registry. Only the sixth audio source is fetched and its request is authenticated.
  Expand makes no extra media request, Escape restores inspection, and the canary
  draft remains untouched. Only after those preservation assertions does the test
  deliberately send a synthetic Reply and verify its real gallery parent event ID.

Audio bytes are deliberately corrupt and fail decoder probing before an output
device opens. This is authenticated target/keyboard/failure evidence, not positive
codec, speaker-output, playback clock or silence evidence. The three-platform VM
captures own positive WAV/Opus/MP3 output and teardown checks. Both cases are in
`cases.json`; run them only against a fresh, explicitly selected built artifact.

## Executed local acceptance

Both new cases passed through the canonical native driver on macOS ARM64 against
v3 debug app SHA-256
`00e4814e4c3e4981328c543ff7aa37e87c6c079ba15a60ab6da95a3c5927b1da`.
The related existing received mixed-gallery details/stale-target case also passed.
Exact counts are two new passed and one related passed; the driver verified exact
ignored-test listings and rejects zero-test success. Strict all-target harness
Clippy passed with warnings denied.

The local evidence is `target/s7-live/closure/s7-pty-summary.json`. Failed
intermediate attempts and their source snapshots remain preserved: initial tests
incorrectly waited for offscreen labels, and a later status check assumed an
unwrapped phrase. The final tests require actual keyboard scrolling and normalize
only whitespace in status text. These are received PTY interaction proofs, not
speaker-output captures or a substitute for the live encrypted-account VM matrix.
