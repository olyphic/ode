---
kind: results
status: historical
---

# Focused thread pagination against a real server

The disposable Tuwunel integration scenario in
[`real_server.rs`](../../../tests/tuwunel/tests/real_server.rs) creates fifteen replies
in one plaintext thread, interleaved with unrelated room events and a reply to a
different thread. It focuses a middle reply with two context events, then pages
backward and forward in batches of three. The final IDs must be the root and all
fifteen replies exactly once, in send order, with neither unrelated events nor
missing history. Both directions must reach their respective boundaries within
twenty requests. A second focus repeats the check after redacting the root, and
requires that its body remain absent in the loaded placeholder.

The final phase redacts a different middle reply and confirms its wire content
has lost the thread relation. It passes the already-known root through the
SDK's `event_focused_in_thread` extension, then requires the same complete
ordered history and a redacted anchor placeholder without a body. This covers
caller-supplied thread evidence; the test does not infer scope from stripped
content.

The existing registered scenario runs this coverage along with account creation,
sync delivery, media transfer, Spaces, real encrypted messages, and encrypted
store restart. Accounts, server storage, and client stores remain disposable;
the test only accepts the driver's explicit loopback homeserver. No personal
account or credential provider is involved.

## Inherited SDK baseline

On 2026-11-21, the test passed against the inherited focused-cache implementation
in the pinned Matrix SDK 0.19.1 snapshot, before the memory-retention changes.
The server was the existing official Tuwunel v2.0.0 OCI pin. Both ordinary
focused-thread pagination and pagination with a redacted root returned the exact
expected ordered set. The entire registered scenario passed in about six
seconds, and the bounded driver removed its container and temporary profiles.

The complete scenario also passed against the opt-in retention SDK stage
`b897ebe`, including the known-redacted-anchor phase, in about six seconds. That
implementation continues the focused room corridor through `/messages` and
filters thread membership locally. Direct diagnostic `/relations` requests
remain observations of Tuwunel compatibility, independent of that safe path.

Direct diagnostic requests also showed that this server accepted `/context`
`start` and `end` tokens as `/relations` continuation tokens in both directions.
The test records only static accepted/rejected observations, never token values
or assumptions about their representation. Acceptance is deliberately not an
asserted cross-server contract.

## Token contract boundary

The Matrix specification describes `/context` tokens as directional pagination
positions around room events. The inherited SDK's room paginator consumes these
through `/messages`. The `/relations` parameter documentation enumerates prior relations
tokens, a `/messages` `start` token, and a `/sync` `next_batch` token; it does not
explicitly name `/context` responses. The context response itself does not
enumerate every accepting endpoint. See the
[`/context` response definition](https://spec.matrix.org/v1.17/client-server-api/#get_matrixclientv3roomsroomidcontexteventid)
and [`/relations` pagination parameters](https://spec.matrix.org/v1.17/client-server-api/#get_matrixclientv1roomsroomidrelationseventid).

The inherited SDK forwards context tokens directly into relations requests when
the focus belongs to a thread. The successful Tuwunel run establishes compatibility
with that pinned server, rather than portability of this token handoff. Tokens
must remain opaque; clients must not parse, synthesize, or compare their numeric
representations. A portable implementation should continue a context-derived
history corridor through `/messages`, or establish pagination positions using
the receiving endpoint's documented token sources. Real-server acceptance does
not replace an endpoint-distinct mock regression for that boundary.
