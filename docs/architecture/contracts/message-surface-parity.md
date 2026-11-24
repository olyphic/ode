---
kind: contract
status: accepted
---

# Message surface parity: S6 acceptance map

This map makes the S6 contract testable without claiming the entire audit is implemented.
Rows describe required behavior; executed evidence is recorded separately in
[the implementation results](../../history/results/message-context-results.md). The [S6 acceptance manifest](../../history/baselines/2026-11-23-message-presentation-s6.json)
now identifies a passing source/binary and exact runtime checks for this scope.

| Content / transition | Timeline / thread | Message context | Readers / Reactions | Search / notifications | Required evidence |
| --- | --- | --- | --- | --- | --- |
| Accepted edit, edit removal | Keep current body; restrained edited indication if applicable | Current edited status and metadata, no fabricated edit history | Same anchored event; no retarget on selection | Current visible body in loaded search; concealed notification body | Backend accepted-author/edit-redaction tests; live received edit |
| Gallery with more than four mixed entries | Retain compact four-preview bound and truthful item count | Every ordered item and safe type/metadata; supported image action only | Preserve parent event when returning from participant pages | Loaded search remains a message search; notification uses controlled counts/kinds | All entries keyboard-reachable; stale same-index image descriptor rejected before fetch |
| Reactions, duplicate names, removed child | Compact chips; own toggle remains separate | Applicable Reactions link | Filter by emoji/name/stable Matrix ID; live removals; parent Back | No raw custom-image URI used as a friendly label or arbitrary payload dump | Received participants/update; forged retained target/widget checks |
| Public receipts | Existing public marker semantics | Readers link for stable remote event | Here/Further-ahead/filter semantics retained; no delivery/unread claim inferred from absence | No new search or notification meaning | Existing native receipt suite plus parent/resize/filter cases |
| Bundle-only thread summaries | No invented authoritative count | Retained remote children labeled N loaded replies | Exact room/thread scope; no cross-thread stale target | Thread notification context stays controlled | Pinned SDK snapshot/observer probe and received child/reset overlap checks |
| Unknown/custom content | Existing controlled fallback, not blank | Bounded technical facts only under More details | Safe unavailable/empty states | No Debug/raw payload notification | Protocol/widget checks; unsupported mixed item beyond fourth |
| Edit/redact/view/account change | Preserve active conversation/draft; remove erased content | Re-resolve anchor and current descriptors | Reset wrong-scope pages/actions; retain correct same-view parent | S5 spoiler/hidden-surface cleanup remains in force | Existing S4/S5 regressions plus S6 lifecycle cases |
| Close/hide/resize/focus | Measured viewport and current draft retained | One Close; saved page/scroll; narrow/short dialog parity | Back changes page; close returns to opener; filter clear/leave/close | Shared theme/action controls in all modes | Wide/narrow/short-height widgets and native transitions; Light/Dark/Auto Rex review |

## Scope still deferred

- Server-history search remains separate; loaded-message search is not advertised as all history.
- Pinned fetching has protocol coverage, but there is no pinned-message UI in this slice (S8).
- Custom-image emoji keep a safe text fallback; their image renderer needs separate scope.
- Authoritative server thread totals require query, freshness and invalidation ownership.
- Non-image gallery playback/location/download expansion belongs to S7; merely listing an item
  does not grant that capability. Polls/calls/live location/gallery composition remain S8.
- Native terminal fixtures do not independently establish host notification payloads, hard
  parser bounds, every platform or detached callback safety. Use the corresponding unit/widget
  proofs and record platform limits.
