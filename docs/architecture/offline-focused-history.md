---
kind: architecture
status: current
---

# Cache-first focused history

With the `ode-memory-retention` SDK extension, focusing an event first searches
the existing SDK room event-cache store. Ode's configured SQLite cache encrypts
these stored room chunks. A match can initialize a focused view and page older
and newer events while offline, even after the room's loaded SDK memory was
released. Known local redaction metadata retains thread identity without
restoring erased content.

This guarantee covers the latest **contiguous stored room segment**, not every
event ever viewed. The initial tail scan stops at the first stored gap and is
bounded to 128 chunk reads. An anchor beyond that segment or scan bound falls
back to `/context`; an offline failure leaves the installed view available.
History fetched solely into an event-focused `/context` view is not automatically
written into the durable room timeline by this change. There is no second disk
cache or sidecar.

Before/after positions are actual chunk identifiers and item offsets. Omitted
local items keep pagination available even when no HTTP gap exists. Reading a
page or resolving its next chunk has a fixed read budget; exhausting that budget
retains the local position instead of inventing EOF. No growing chunk index or
extra event history is retained by the cursors.

Older local pages stop at a real stored gap and hand its original backward token
to the SDK's `/messages` path. A backward gap token is never invented or reused
as a forward cursor. Newer local pages end at the stored latest edge. An anchor
in an older disconnected segment requires a fresh server context; claiming a
forward corridor across its missing interval would skip unknown history.

`EventFocusedCache::reset_window(count)` reanchors an already registered view to
a bounded context while preserving known thread scope. It prepares disk or
network data before replacing the current view. Store leases and global cache
state locks are released before HTTP requests; the disk scan retains only the
scoped store lease, not the global cache state guard.

Live thread views have a separate freshness boundary. `ThreadEventCache::refresh_latest`
requests a bounded newest `/relations` page without borrowing a room/context
cursor, then uses the SDK's existing limited-timeline ingestion and the returned
relations token. A per-thread revision rejects commits after concurrent sync or
compaction. Limited room sync invalidates existing threads even when their
replies are absent from that sync; observers receive `RefreshNeeded`. A failed
refresh leaves cached history intact. The application can keep that cached view
available while offline instead of claiming cache size proves freshness.

The public-SDK regressions in
[`retention_local_tests.rs`](../../src/retention_local_tests.rs) use the production
encrypted SQLite fixture. They release room memory, stop the server, verify exact
ordered history across multiple chunks in both directions, reset the window,
and preserve the current history after an offline boundary failure. A separate
case verifies that the original stored gap token reaches `/messages`. Together
with the five existing SDK concurrency/redaction tests, all seven passed on
2026-11-21:

```sh
cargo test --locked --bin ode retention_sdk_tests -- --test-threads=1
```
