# Shared local Matrix fixture

`ode_terminal_harness::matrix` is a test HTTP fixture, not a homeserver. It keeps the JSON
responses used by the former `MockMatrix` account/storage and upload Python scenarios. The
separate `tests/tuwunel` suite tests a real server and actual E2EE.

```rust,ignore
let server = MatrixFixture::start(MatrixOptions {
    recovery: true,
    echo_sent_messages: true,
    ..Default::default()
})?;
let url: &str = server.url();
let token = server.token_for("@alice:example.invalid"); // register redaction before signing in
let observations = server.snapshot();
```

`MatrixOptions` fields: `recovery: bool`, `upload_limit: u64` (default 128 MiB),
`reject_uploads: bool`, `echo_sent_messages: bool`, `extra_messages: Vec<Value>`,
`media: BTreeMap<String, Media>`, `unavailable_media: BTreeSet<String>`,
`rooms: BTreeMap<String, Room>`. `Media` contains `content_type: String`, `bytes: Vec<u8>`.
`Room` contains `state`, `timeline`, and `ephemeral` event vectors. A nonempty room map replaces
the default joined room; `/sync`, `/members`, and `/joined_members` share that same state and
member profile data. Empty maps preserve the account/upload fixture behavior. Room overrides
are bounded to 256 rooms, 512 state/timeline events and 32 ephemeral events per room.

Authenticated public device-key uploads are retained and served by `/keys/query` by default,
so native sign-in can confirm its persistent encryption identity. Storage remains bounded and
public keys never enter snapshots. `set_coherent_device_keys(false)` explicitly selects legacy
empty key-query responses for failure scenarios.

All snapshots are coherent owned copies. `MatrixSnapshot` contains:

- `logins: BTreeMap<String, usize>`, `logouts: Vec<String>`,
  `server_accounts: BTreeSet<String>`, `account_deactivations: Vec<String>`.
- `sensitive_writes: Vec<(method, path)>`, `recovery_fetches: usize`.
- `uploads: Vec<UploadAttempt>` with `authorized`, `size`, `filename: Option<String>`, `rejected`.
- `upload_reads: Vec<UploadRead>` with `total`, `received`, `done`, for throttled requests.
- `message_requests: Vec<MessageRequest>` with `authorized`, `body: Option<String>`, recorded
  before the response gate. `message_sends: Vec<bool>` records completed sends.
- `message_contents: Vec<SentMessage>` with `sender`, `content: Value`, `event_id`,
  `transaction_id`, `timestamp` (milliseconds); recorded after the message gate.
- `media_configs: Vec<(path, authorized)>`, `media_requests: BTreeMap<media_id, Vec<bool>>`,
  `media_transactions: Vec<MediaTransaction>` (`method`, `path`, `status`, `response_keys`).
- `avatar_requests: Vec<AvatarRequest>` (`id`, `authorized`, `route`, `status`, optional
  `width`, `height`, `method`) observes authenticated thumbnail/download requests, including 404s.
- `receipt_posts: Vec<HttpRequest>` captures receipt and fully-read marker POSTs.
- `requests: Vec<HttpRequest>` with `method`, `path`, `authorized`, `status`, recorded at response.
- `sequence: u64`, incremented for each sync. Sync replies repeat stable baseline events and,
  when enabled, acknowledged message echoes with original transaction IDs, matching Python.

The token formula is `fixture-{full_user_id}`. `tokens()` returns active **synthetic** token
values for redaction and encryption-at-rest assertions. Tokens/passwords/authorization headers
never appear in the snapshot or its Debug representation. No real account/profile is used.

`uploaded_media(mxc_uri)` returns the stored bytes and Content-Type for an owned
numeric `mxc://example.invalid/fixture-upload-N` URI. It rejects foreign,
malformed, rejected or missing upload IDs. Bodies are bounded by the HTTP read
limit. Video tests use this accessor to decode the actual uploaded PNG and compare
its pixels and metadata; diagnostics should report metadata rather than media bytes.

Mutable controls:

- `set_upload_limit(bytes)`, `set_reject_uploads(bool)`.
- `set_upload_read_delay(Duration)`, `set_upload_read_chunk(bytes)` (default 16 KiB).
- `set_upload_gate(Option<Gate>)`, `set_message_gate(Option<Gate>)`.
- `set_logout_failure(bool)` returns a synthetic 500 without revoking a session.
- `revoke_sessions(user_id)` removes that user's active tokens without deleting its account.
- `corrupt_next_media(media_id, bytes)` replaces one response for an existing
  media ID, then returns its normal bytes on subsequent requests. Map keys are
  MXC media IDs, separate from message display filenames.
- `set_media_downloads_unavailable(bool)` returns a non-retryable 404 while
  account/sync endpoints remain available. Every attempted media request still
  records authorization and status, including failures, so a cache-reopen test
  cannot mistake a failed network fallback for zero network access.
- `set_media_available(media_id, bool)` controls a single known media response.
- `set_room_ephemeral(room_id, events)` changes live ephemeral state without changing timeline
  anchors; an empty vector stops receipt emission for stored-receipt restart tests.
- `set_room_state(room_id, events)` updates the same member/profile state used by sync and
  hydration. Unknown rooms and event vectors over the fixture bounds are rejected.

`tests/support/receipt_flow.rs` supplies three own-authored anchors and six named members, mixed
main/unthreaded public receipts, and separate own/private receipts. Its optional avatars provide
a real two-color 64×64 Bob PNG and a missing Carol response. `set_public` moves public readers
with increasing timestamps; `stop_receipts` stops ephemeral emission. Its sign-in/restore helpers
wait for the receipt anchors while handling isolated passphrase storage, rather than expecting
the default account fixture's conversation text.

`tests/support/video_flow.rs` supplies checked-in eight-second MOV/MP4 clips,
synthetic video messages and thumbnails, a joined-room detour, and a launch helper
with explicit Kitty/unknown-pixel geometry. Its encoder-failure mode copies the
test-only native launcher into an owned PATH directory; the launcher records an
invocation marker and exits 127 without producing a PNG. Private playback files
must have owner-only Unix permissions and disappear on normal shutdown. No shell
or Python interpreter is needed for the failure shim.

`Gate::closed()` creates a cloneable gate. Install `Some(gate.clone())`, wait for the corresponding
snapshot observation, change controls for subsequent requests, then `gate.release()`. Setting a
control to `None` does **not** release a gate already captured by a request. Captured rejection
is not changed while that response waits. Gates time out after 15 seconds. Body reads observe
real HTTP-stream consumption, bounded to 128 MiB and 30 seconds, rather than synthetic counters.

The fixture starts a dedicated two-worker Tokio runtime and loopback ephemeral TCP listener.
Callers remain ordinary synchronous `#[test]` PTY tests. Drop stops the server and cancels body
streams/gates and runtime work; it does not wait for graceful HTTP drain. No background server
or client database survives the fixture lifetime. Six unit tests make actual local HTTP
requests to verify auth/logout/recovery, rejection capture, gated echoes,
byte progress/drop, one-shot corrupt/disabled media responses, and coherent room/receipt/profile
overrides with authenticated avatar controls.
