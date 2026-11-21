# Timeline ownership contract

Wave 2 implementation contract, 2026-11-21.

The SDK room event cache is authoritative for remote event order and content.
Sync handlers may retain independent effects such as verification, typing,
presence, and room metadata; they must not separately insert remote messages.
History requests update the SDK cache, and the same projection owner consumes
their results. Display timestamps do not determine room or thread order.

An event ID identifies one remote event across pagination overlap, edits,
redaction, decryption, and reconnect. Transaction IDs identify pending sends;
replacement by the matching remote echo must not duplicate or discard another
pending send. Pending send status and cancellation retain their current behavior.

Each subscribed room starts from an atomic cache snapshot/subscription pair.
Ordered updates are consumed in sequence. Broadcast lag, reset, or invalidated
state requires a fresh authoritative snapshot and subscription; it must not
silently continue applying indices to stale state. A gap must not be interpreted
as end of history. Backward pagination retains the bounded page budget and
shutdown checks established by the worker lifecycle changes.

Thread replies use the same remote order, projected into their thread. Hidden
events retain their ordering positions so receipts can resolve to the correct
visible predecessor. Public and private receipt boundaries remain unchanged.
Delayed keys replace the existing encrypted placeholder at the same event
position. Edits and reactions update their targets even when the target arrives
later through pagination. Redactions remove the affected relation or redact the
target consistently after a rebuild.

SDK requests, decryption, and receipt reads happen outside the application store
lock. Issued authenticated work and refresh exchanges retain their lifecycle
owner during shutdown. A projection replacement preserves unrelated room state
and pending sends. Frontend selection and scroll anchors use stable event
identity rather than assuming timestamps or temporary sequence numbers are
stable across pagination and resets.

Validation combines production model/SDK tests for exact reconciliation and
thread/decryption behavior, compiled-app terminal scenarios for visible sync,
ordering, gaps and pagination, and the disposable Tuwunel integration scenario.
Existing account/storage, upload, media, receipt, and shutdown checks remain
required. Performance checks use the recorded Wave 0 fixtures; projection caching
and retention limits belong to Wave 3.

The source review included upstream iamb's [room cache PR](https://github.com/ulyssa/iamb/pull/871)
and [thread cache PR](https://github.com/ulyssa/iamb/pull/858). The room implementation
at [f1c62ae](https://github.com/ulyssa/iamb/blob/f1c62ae/src/worker.rs) is useful
subscription guidance, but its changed-item collection discards removal operations
and its receive loop exits on errors. Ode must preserve ordered removals/resets
and explicitly recover from lag rather than copying that behavior. The pinned
SDK's room cache includes thread events; enabled-threading regressions protect
that assumption without introducing a second writer for the same events.

Redaction preserves routing and hidden-relation identity when either raw relation
metadata or the existing projection supplies evidence. A canonical redacted
message loaded without that evidence cannot reveal whether it was originally an
edit or a thread reply. This can happen on cold start or after the original
classification has left the loaded cache. Ode does not fabricate a relation;
durable classification metadata is a follow-up consideration, rather than a
claim that the server can reconstruct erased content. This limitation also
applies to historical data first received after it was already redacted.
