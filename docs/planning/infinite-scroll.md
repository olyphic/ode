---
kind: plan
status: accepted
---

# Seamless bounded timeline scrolling

Replace explicit page-by-page browsing with automatic bidirectional history
loading. Scrolling should keep the message being read at its measured terminal
row while older/newer data arrives. Explicit loading/retry commands and Jump to
latest remain accessible fallbacks. No new user configuration is required.

The timeline and projection-retention contracts remain authoritative. The SDK
owns event order, encrypted durable history and pagination tokens. Existing
`history.window_events`/`cached_rooms` limits, raw chunk rounding, scoped transition
owners, pending sends, referenced roots and bounded relation overlays remain in
force. Window replacement releases far-away projections/widgets; durable history
can be reloaded. This change introduces no unbounded append list, extra cache,
per-message timer or silent data deletion.

Two independent agent plans reviewed the backend and UI before implementation.
They agree on the following slices:

| Slice | Implementation | Verification |
| --- | --- | --- |
| IS01 | Project exact-view generation, request state and raw edges; admit/dedupe automatic edge requests separately from explicit retry | Duplicate/stale/failed/no-op requests, raw hidden-event progress, thread scope, bounded ownership |
| IS02 | Prefetch near edges on deliberate wheel/pointer/keyboard movement; immediate local latch and correlated acknowledgements | Clamped edges, short content, fast repeated input, queue rejection, room/controller replacement |
| IS03 | Capture visible stable targets/row offsets; restore surviving anchors after layout; distinguish scrolling from explicit latest | Prepend/trim, tall cards, reverse direction, draft/focus/read safety, no layout/resize/reflow request loops |
| IS04 | Natural top/bottom loading/retry affordances and return to live at actual bottom | Failure preserves current view, no stationary retries, forward continuation, explicit latest still snaps |
| IS05 | Registered native scenarios, retention regressions, guides/contracts, independent review and matching release | Exact painted rows/order across windows, held requests and room switching, cache reload, serialized checks |

Automatic requests have exact view, direction, raw boundary and a unique UI
request token. The backend validates the selected room/thread and boundary,
coalesces pending requests and fences failed/no-progress retries. Typed admission
acknowledgements release rejected local requests without confusing them with an
unrelated notice. Explicit retry can bypass the automatic fence. A successful
no-op must settle without pretending a replacement observer committed.

Prefetch threshold is approximately one actual viewport, with one automatic
request outstanding. Layout, anchor restoration, focus changes and resize alone
must not initiate loading. Keyboard handlers explicitly identify user movement
because their native scroll cause can be Program; wheel attempts at a clamped
edge still express user intent. Empty/hidden-only progress is tracked by raw SDK
edges rather than rendered message IDs. No-progress/failure must not become an
unbounded background retry loop.

Forward loading can include the live tail without yet owning a live observer.
Only reaching the actual bottom attaches Latest automatically; loading such a
window must not prematurely snap. Explicit Jump to latest keeps its existing
meaning. Historical windows never acknowledge their last event as the live tail.

Anchor restoration uses a small ordered set of visible stable event identities
and measured offsets, not indices or timestamps. Existing windows overlap at raw
edges; tests must cover sparse/hidden corridors and detect any replacement that
loses all visible anchors. A larger viewport-pin buffer must be considered if
ordinary overlap cannot preserve the reading position; do not claim perfect
continuity from raw overlap alone.

All Cargo/native builds are serialized. Fixtures use isolated HOME/XDG roots,
synthetic credentials and passphrase stores. Do not touch personal accounts or
credential stores. Record actual source/evidence/platform bounds on acceptance.

## Acceptance

IS01–IS05 are locally accepted on macOS arm64. Runtime source `a9b35c5` is pushed,
release-built and installed with unchanged personal config and backed-up prior
binary/config. Fresh evidence: 1,269 workspace tests, 46 focused history checks,
six exact native scenarios against the release, disposable Tuwunel integration,
strict lint/formatting and independent review. The implementation retains up to
128 SDK-authoritative visible targets for sparse corridors, with bounded semantic
and presentation copies; it revalidates edits/redactions and releases offscreen
pins. Raw timeline bounds and durable-cache ownership remain unchanged.

See the [execution record](../history/results/infinite-scroll-results.md) for
review corrections, exact tests/artifact, preserved preferences, and platform /
transient SDK relation-query / offline bounds. No required local feature work
remains; broader platform and SDK API improvements remain separate work.
