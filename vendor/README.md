# Matrix SDK patch

`matrix-sdk/` is the published `matrix-sdk` 0.19.1 crate, from
https://github.com/matrix-org/matrix-rust-sdk/tree/matrix-sdk-0.19.1/crates/matrix-sdk.
It retains the upstream Apache-2.0 license. Cargo uses this copy through
`[patch.crates-io]`; the other Matrix crates remain registry dependencies.

The opt-in `ode-skip-failed-uploads` feature classifies file rejections at the
actual upload response in `src/client/futures.rs`, then changes two queue decisions
in `src/send_queue/mod.rs`:

- After a file-specific media upload failure, keep the room queue enabled once the
  failure has been durably recorded. If persisting it fails, pause as usual.
- When selecting the next request, pass over those failed media uploads.
  Retain their cached media, dependent message, transaction IDs, failure reason,
  and explicit retry/cancel handles. An idle queue waits for new work rather
  than retrying a failed upload. This also applies after restoring a session.

The allowlist covers missing media, invalid MIME types, the SDK's canonical
oversized-file error (including older persisted errors), and HTTP 413/415/422
upload rejections. Those HTTP rejections use an explicit marker in the stored
generic error so their classification survives a restart. Arbitrary generic
errors, authentication, encryption, storage, and configuration errors keep the
normal blocking policy.

Transient errors still pause the room after the SDK's normal retries. Failed
event sends still block later requests, preserving event ordering and encryption
checks. Independent requests retain their relative order; explicitly retrying an
old failed attachment may deliver it after messages that passed it.

The separate opt-in `ode-upload-progress` feature forwards media progress to
the global send-queue subscription when the client enables upload reporting.
It emits an initial preparing/known-size update, coalesces incremental updates
at 200 ms, and sends completion only after the media response. Each progress
observer is owned and stopped before terminal queue updates, so delayed progress
cannot overwrite a failure, cancellation, or completed send. Thumbnail progress
is combined with its file using the SDK's existing original-size estimates.
The application enables reporting before restoring queued sends and snapshots
only the matching local attachment's state.

Upstream behavior is unchanged without these features. When updating the SDK,
reapply these decisions (or replace them with an upstream policy API), then run
the app's Rust tests and `python3 scripts/smoke-upload-queue.py`.

`matrix-sdk.patch` alongside this directory records the changes relative to the
published crate, for review and rebasing.

`matrix-sdk-sqlite/` is the published 0.19.1 SQLite backend, with a small
encrypted-only opening guard. See its [patch notes](matrix-sdk-sqlite/ODE_PATCH.md).
Both vendored components retain their upstream licenses and copyright notices.
