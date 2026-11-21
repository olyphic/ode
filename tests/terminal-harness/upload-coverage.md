# Upload queue terminal coverage

`tests/upload_queue.rs` replaces every scenario from the removed Python
`scripts/smoke-upload-queue.py`.
It drives the actual prebuilt application through `portable-pty`/`vt100`, shares
the Rust localhost Matrix fixture, and creates temporary explicit-passphrase
accounts. These are opt-in ignored tests, never real-server/account tests.

| Former Python scenario | Rust ignored test | Preserved proof |
| --- | --- | --- |
| `preflight` | `preflight_limit_blocks_upload_and_send_without_losing_the_draft` | Server advertises a one-byte limit; actual PNG metadata exceeds it; Enter keeps review open; config endpoint was read; zero uploads/message sends; Escape keeps the draft and leaves no queued filename. |
| `failed_queue` | `permanent_failure_restores_without_resend_and_keyboard_retry_cancel_preserve_draft` | Authenticated HTTP413 reaches the upload endpoint; filename/error/failed state survive a new app process using the same profile; no new password login/automatic upload/message send; keyboard `r` causes another actual upload and preserves error/draft; `x` removes the local failed attachment without any upload/send and it stays absent. |
| `unblocked_queue` | `multiple_failed_heads_allow_later_uploads_and_text_in_order_across_restart` | One permanent failure permits a valid attachment then text in server-observed order without retry; two permanent failures permit another upload to start; held response proves attachment/text remain queued before exit; restart completes the later sends in order with both failures still visible and no password login/rejected-upload retry; all actual requests are authorized; retained failures remain retryable/cancellable without duplicate successful messages. |
| `upload_progress` | `genuine_upload_progress_covers_queued_waiting_sending_completion_and_failure` | Actual16MiB HTTP body is consumed in throttled16KiB chunks; this attachment paints1–99% and valid transferred/total bytes while the server has only a partial body; the next card says queued and has no borrowed byte progress; a held upload response keeps waiting-for-server plus byte detail and no event request; releasing media advances to sending with no byte detail; a held event response separates sending from completion; ordered successful events clear active progress; a later held/rejected upload first transfers bytes then fails with cleared progress, no automatic retry/event, and retained draft. |

Each terminal is bounded to180seconds; individual waits are bounded, including
the45second throttled body-read wait. Response gates have release-on-drop guards,
and the fixture owns/cancels its server runtime. Every process exits through
`quit_cleanly`, checking successful exit, alternate-screen restoration, termios,
and masked registered credentials. Restart cases explicitly drop the old terminal
before launching the new one.

Failure artifacts use the shared sanitizer; tests never print passwords, vault
passphrases, session tokens, request bodies, or environment dumps. Old optional
SQLite wedge-reason diagnostics are replaced by observable UI states, actual
authenticated upload attempts, and the exact ordered accepted message bodies.
The failed-head scenario also counts attempts for the permanent PNG payloads
independently of the rejection setting, catching an automatic retry even if the
server would now accept it.

Run after building ode:

```sh
ODE_TEST_BINARY="$PWD/target/debug/ode" \
  cargo test -p ode-terminal-harness --locked --test upload_queue -- --ignored --test-threads=1
```

All four Rust scenarios passed against the built application before the Python
script was removed. The retained-failure scenario also passed its stronger
attempt-count assertion in a focused rerun.

The multiple-failed-head restart scenario requests graceful quit while a later
upload response is held. It waits for the finishing-account-requests notice,
releases that issued response, and checks that dependent message/text requests
remain unsent until restart. This preserves queue-resumption coverage without
requiring a clean shutdown to discard an issued authenticated operation.
