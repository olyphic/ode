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
`media: BTreeMap<String, Media>`. `Media` contains `content_type: String`, `bytes: Vec<u8>`.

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
- `requests: Vec<HttpRequest>` with `method`, `path`, `authorized`, `status`, recorded at response.
- `sequence: u64`, incremented for each sync. Sync replies repeat stable baseline events and,
  when enabled, acknowledged message echoes with original transaction IDs, matching Python.

The token formula is `fixture-{full_user_id}`. `tokens()` returns active **synthetic** token
values for redaction and encryption-at-rest assertions. Tokens/passwords/authorization headers
never appear in the snapshot or its Debug representation. No real account/profile is used.

Mutable controls:

- `set_upload_limit(bytes)`, `set_reject_uploads(bool)`.
- `set_upload_read_delay(Duration)`, `set_upload_read_chunk(bytes)` (default 16 KiB).
- `set_upload_gate(Option<Gate>)`, `set_message_gate(Option<Gate>)`.
- `set_logout_failure(bool)` returns a synthetic 500 without revoking a session.
- `revoke_sessions(user_id)` removes that user's active tokens without deleting its account.

`Gate::closed()` creates a cloneable gate. Install `Some(gate.clone())`, wait for the corresponding
snapshot observation, change controls for subsequent requests, then `gate.release()`. Setting a
control to `None` does **not** release a gate already captured by a request. Captured rejection
is not changed while that response waits. Gates time out after 15 seconds. Body reads observe
real HTTP-stream consumption, bounded to 128 MiB and 30 seconds, rather than synthetic counters.

The fixture starts a dedicated two-worker Tokio runtime and loopback ephemeral TCP listener.
Callers remain ordinary synchronous `#[test]` PTY tests. Drop stops the server and cancels body
streams/gates and runtime work; it does not wait for graceful HTTP drain. No background server
or client database survives the fixture lifetime. Four unit tests make actual local HTTP
requests to verify auth/logout/recovery, rejection capture, gated echoes and byte progress/drop.
