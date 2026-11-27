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

The opt-in `ode-owned-refresh` feature makes native Matrix refresh exchanges
survive cancellation of their caller, matching the OAuth exchange's existing
ownership behavior. The refresh-status mutex is acquired before detaching, and
covers token installation and the synchronous save-session callback.
`Client::wait_for_pending_refresh()` is a nonterminal barrier;
`Client::close_refresh_admission()` is a permanent retirement seal that waits for
admitted exchanges and prevents later Matrix/OAuth rotations. Queued callers
recheck the seal before reporting success, so they cannot use stale refresh
success to replay a request after retirement. Applications must retain their
credential/profile owner through the barrier and final checkpoint; the SDK does
not own application credential storage. A sealed Client must not be reused for
refreshing a new session.

Under the same feature, `Client::sync_once_with_cancelled()` adds a narrow sync
transport cancellation seam. It returns `Ok(None)` when the caller's stop future
wins the sync HTTP await, including an authenticated retry after refresh. Both
outgoing crypto phases and entered sync-response processing remain owned. The
ordinary `sync_once()` API retains its behavior. Cancellation is not applied to
all GET requests: member/configuration reads can be prerequisites of admitted
encrypted sends and uploads. Callers still retain credential ownership through
refresh sealing, final checkpoint, and any storage repair. This permits prompt
idle long-poll retirement without promising a deadline for writes or crypto work.

The opt-in `ode-send-queue-drain` feature adds
`SendQueue::disable_and_wait()`. It disables global admission, then waits for
already admitted room operations and their durable results. Each room checks the
global flag under its activity guard, including before dependent edits and
redactions, and releases the guard before idle waits. New rooms inherit the same
global gate. The queue-map lock is never held across asynchronous waiting.
Pending sends stay in durable storage; explicit user upload cancellation retains
its existing semantics. A caller must stop other queue producers and keep its
Client alive until drain finishes.

The opt-in `ode-memory-retention` feature adds refusal-based in-memory cache
release, live-cache compaction from existing durable chunks, and structural cache
counts. It also lets focused operations issue HTTP outside the global cache lock,
serialize each focus independently, reject stale page commits, and receive live
edits, redactions, and decryption updates. The latest-event helper uses temporary
room-cache handles so idle rooms can actually be released. Delayed shrink notices
do not recreate an already released cache. These operations retain durable data.

Focused thread pagination uses the room `/messages` continuation associated with
its `/context` cursor and filters by an explicit known thread root. It does not
assume a server's `/relations` accepts another endpoint's opaque cursor. See
[the real-server protocol checks](../docs/history/results/focused-thread-protocol-validation.md).
Thread latest views refresh through a genuine newest `/relations` page, and a
limited room sync invalidates cached threads even when its aggregator omits
them. Generation checks reject concurrent stale refreshes. Explicit SDK room
focus keeps raw thread/reaction-only room windows navigable without inferring
a different thread scope.

Local redaction hints retain only known relation kind and target event ID in the
existing encrypted event-cache record. Network `/sync`, `/context`, `/messages`,
`/event`, and `/relations` results strip the reserved unsigned field before cache
use. No original body or reaction emoji survives in the hint; unknown cold
redactions stay unknown. Focused network-only windows have distinct offline
limits documented in [the projection/retention contract](../docs/architecture/projection-retention-contract.md).

Upstream behavior is preserved without these opt-in features. When updating the
SDK, reapply these decisions (or replace them with upstream APIs), then run:

```sh
cargo test --workspace --locked
cargo test --locked --bin ode refresh_ownership_tests
cargo test --locked --bin ode worker::teardown_tests
cargo build --locked --bin ode
cargo run -p ode-test-driver --locked -- terminal \
  --binary "$PWD/target/debug/ode" --artifacts "$PWD/target/sdk-patch-terminal"
```

These Rust regressions cover real refresh responses, cancellation, encrypted
persistence, profile-lock retention/release, and send-queue quiescence. Terminal
coverage includes upload policy/progress/retry/cancel and account lifecycle.

`matrix-sdk.patch` alongside this directory records code and manifest changes relative to the
published crate, for review and rebasing.

## Reproducing and reviewing the patches

[`patches.json`](patches.json) pins the exact published `.crate` archive SHA-256,
modified-file inventory, opt-in feature names, and explained packaging exclusions
for both vendored crates. [`matrix-sdk-sqlite.patch`](matrix-sdk-sqlite.patch)
records the SQLite backend changes as well. The Rust verifier applies each patch
to its pinned published archive in a temporary directory, then compares the
complete maintained tree byte for byte, including unchanged files and manifests.
Missing files, unrecorded modifications, stale patches, checksum mismatches, and
missing feature declarations fail the check. It rejects archive links, duplicate
entries, and unsafe paths; extraction, subprocess duration, and file sizes are
bounded. It never executes or builds downloaded crate contents.

Use existing Cargo archive downloads when available:

```sh
cargo run -p ode-test-driver --locked --bin verify-sdk-patches -- \
  --archives "$HOME/.cargo/registry/cache/index.crates.io-1949cf8c6b5b557f"
```

The registry directory name can differ for custom registries or Cargo homes.
Alternatively download the two published archives into a disposable directory;
the verifier does not access the network:

```sh
mkdir -p target/sdk-patch-archives
curl --fail --location --max-time 60 --max-filesize 16777216 \
  https://static.crates.io/crates/matrix-sdk/matrix-sdk-0.19.1.crate \
  --output target/sdk-patch-archives/matrix-sdk-0.19.1.crate
curl --fail --location --max-time 60 --max-filesize 16777216 \
  https://static.crates.io/crates/matrix-sdk-sqlite/matrix-sdk-sqlite-0.19.1.crate \
  --output target/sdk-patch-archives/matrix-sdk-sqlite-0.19.1.crate
cargo run -p ode-test-driver --locked --bin verify-sdk-patches -- \
  --archives "$PWD/target/sdk-patch-archives"
```

The reviewed exclusions are packaging differences only: locally copied upstream
licenses, the omitted SDK crate lockfile, and Ode's SQLite patch notes. Source,
migrations, upstream documentation, and manifests are compared. The workspace
lockfile controls the application's dependencies. The SQLite crate's original
lockfile is retained and compared, since its standalone guard tests use it.

For an SDK update, obtain and checksum the intended published archives, review
upstream changes, port each remaining local behavior, and regenerate the two
unified patches against pristine extracted sources (`a/` to `b/` paths, or
`/dev/null` for new files). Update the versions, hashes, and exact changed-file
lists in the inventory as one reviewed change. Never refresh an inventory merely
to silence a failing verification: first account for every tree difference.
Keep any new exclusions limited to explained packaging files. Then run the
verifier and the behavioral regressions above and below. No SDK upgrade is part
of the current timeline hardening work.

| Opt-in behavior | Production regression coverage |
| --- | --- |
| `ode-owned-refresh` | `src/refresh_ownership_tests.rs`: cancelled successful/failed refreshes, encrypted persistence, and Matrix/OAuth callers queued behind retirement; `src/worker_teardown_tests.rs`: profile ownership through issued sync/member/send/pagination work; `src/retirement_responsiveness_tests.rs`: held sync cancellation, late responses, refresh retries, storage repair, and before/after latency. |
| `ode-send-queue-drain` | `src/worker_teardown_tests.rs`: queued-send refresh settles before profile release; `tests/terminal-harness/tests/upload_queue.rs`: graceful shutdown preserves later queued events across restart. |
| `ode-skip-failed-uploads` | `tests/terminal-harness/tests/upload_queue.rs`: permanent rejection, retry/cancel, multiple failed heads, and later upload/text ordering across restart. |
| `ode-upload-progress` | The same terminal target checks real preparing/queued/waiting/sending/completion/failure transitions; `video_uploads.rs` checks thumbnail-plus-original upload behavior. |
| `ode-memory-retention` | `src/retention_sdk_tests.rs`, controller/terminal history regressions, and `tests/tuwunel/tests/real_server.rs`: held requests, live focused redactions, safe release/compaction and durable reload, explicit-root thread history. |
| `ode-encrypted-store` | `vendor/matrix-sdk-sqlite/src/{crypto_guard.rs,encrypted_cache,state_cache_tests.rs}`, `crates/matrix-store` and account/terminal tests: crypto identity, encrypted initialization/reopen, wrong account/key, plaintext/sidecar refusal, owned initialization crash recovery, lost-vault protection, relocation, and queued media restoration. |

Patch reproduction is a source-integrity check; it does not replace these runtime
regressions or prove behavior for every feature combination. In particular, the
application regression suite exercises the enabled Ode features. Review disabled
branches against upstream when changing a patch.

Verifier fixture regressions run without network access:

```sh
cargo test -p ode-test-driver --locked --bin verify-sdk-patches
```

`matrix-sdk-sqlite/` is the published 0.19.1 SQLite backend, with a small
encrypted-store guards and encrypted cache initialization. See its [patch notes](matrix-sdk-sqlite/ODE_PATCH.md).
Both vendored components retain their upstream licenses and copyright notices.

## Pinned OpenTUI Rust bindings

`opentui/` contains the Rust workspace and its required fixtures from
[anomalyco/opentui](https://github.com/anomalyco/opentui), pinned to commit
`3a7a56cbfac57de0fa302d2379ea09ed3ae5fe80` (bindings 0.9.2). The upstream MIT
license is retained. The native OpenTUI library remains the same pinned 0.9.2
artifact; the Rust patches change no native ABI and require no native rebuild.

`opentui.patch` adds typed `WeakView`, `WeakText`, `WeakInput`, `WeakSelect` and
`WeakScrollBox` handles so widget callbacks can update their owners without
creating reference cycles. `WeakApp` likewise lets discovery and inline hints
query live application state without retaining an application or its callbacks.
The App patch exposes a unique application-lifetime identity and synchronous
focus-transition generation for stale invocation/chord rejection. UI-local
`defer_message` delivers generation notifications after coherent activation even
when the cross-thread proxy mailbox is full.
The read-only `ScrollBox::viewport_rect()` accessor exposes the actual clipped
viewport geometry, so automatic row scrolling excludes borders and padding.
Existing generic weak handles remain unchanged. `opentui-pin.json` records the sparse source
inventory and explains omitted upstream fixture generators. Generated fixtures
are retained; the generators are unnecessary to build or test these bindings.
The existing session patch also exposes the last accepted image resolution,
shared by session clones, for correctly proportioned terminal image placement.

The color-query patch uses OSC string terminators (`ESC \\`) for startup theme
queries and live palette refresh. Rex can otherwise answer BEL-terminated OSC 4
from a fallback palette without reporting its active default/cursor colors.
Startup and refresh share one bounded query builder. A fake-terminal regression
requires correctly terminated requests and returns distinct palette/cursor
colors through the actual reply parser, including split reads and an early
capabilities reply. Color queries wait for their expected colors (or the existing
deadline), rather than stopping at that capabilities reply. Live refresh queues
only these generated, bounded ST queries through the existing session output
API: the pinned native palette-control validator accepts BEL only. No arbitrary
application input enters that query builder. Response parsing continues to accept
both terminators, and the native artifact/ABI is unchanged.

Verify against a clean checkout at the pinned commit:

```sh
cargo run -p ode-test-driver --locked --bin verify-opentui-patch -- \
  --source /path/to/pinned/opentui
cargo test -p ode-test-driver --locked --bin verify-opentui-patch
```

The verifier reads committed Git objects, applies the patch in a disposable
directory, and compares the complete maintained tree. It does not run upstream
code or trust dirty checkout contents. CI runs this alongside the Matrix patch
checks. When changing the bindings, update the patch and exact inventory together
and rerun the widget collectability regressions in the application tests.

Palette queries reset the application cursor override (OSC 112) before OSC 12. The native
renderer sets the editor cursor via OSC 12; without resetting it, a later refresh would
read that application override back as the terminal accent. The ST-only protocol regression
requires the reset to precede the cursor query.
