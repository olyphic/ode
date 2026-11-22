# Independent hardening review

Review date: 2026-11-22. Reviewers inspect the final integrated implementation,
including later corrections, rather than treating an intermediate defect as
still present. The review covers Waves 0, 1, 1.5, 2, 3, and 4. Review findings
are distinct from execution evidence in each wave's validation record.

The pre-review Wave 4 checkpoint passed 780 workspace tests, all 39 applicable
macOS terminal scenarios, real Tuwunel, strict Clippy, formatting, and the
headless build. Frozen source `7d8763f` subsequently passed all 38 applicable
Linux terminal scenarios, including native video controls and live trust/account
transitions; every case exited successfully without leftover descendants. These
results do not automatically validate subsequent review fixes or gallery work.

## Findings and follow-ups

| Finding | Provenance | Response |
| --- | --- | --- |
| Cross-author replacements can change another participant's displayed message or poll. Deferred edits lose the author's identity. | Inherited, retained through the authoritative timeline refactor. | Retain replacement author/room metadata and validate both arrival orders. Message fix `f795bb8`; stable/unstable polls `674304f`. |
| Plaintext replacements of encrypted originals become indistinguishable after decoding. | Inherited projection boundary. | Carry SDK decryption provenance through hydration and validate replacements; never infer it from incoming JSON. Message/poll fixes above; actual crypto regression `93ab26e`. |
| Poll closure accepts unauthorized or later end events, changing the effective results cutoff. | Inherited poll aggregation. | Validate creator/moderator authority and select the earliest valid closure, retaining evidence needed for redaction fallback (`674304f`). |
| Effective history limits and their origins are omitted by configuration inspection. | New Wave 3 settings added after the Wave 1.5 inspection schema. | Include global/profile effective history values and inheritance regression coverage (`42d17f9`). |
| Reauthentication waits silently when credential repair is still pending. | New Wave 4 transition. | Share observable draining between exit and reauthentication; preserve leases and durability ordering (`5be4c88`). |
| New relations appended after a full historical corridor can be truncated before projection. | Wave 3 bounded focused history. | Keep navigation anchors bounded while applying a separately bounded relation overlay. In progress. |
| Generic editing converts media/gallery content into text and discards its attachment metadata. | Inherited media editing, also applicable to newly supported galleries. | Guard unsupported editing in both projected UI capabilities and backend admission. In progress. |

Focused and integrated validation for these changes will be recorded after
integration. Review has not found additional actionable defects in notification
filtering, session persistence/generation gates, active-worker retirement,
command admission, configuration loading/selection, the backend extraction, or
the private Linux audio fixture. Static review is not proof that every runtime
interleaving is covered.

## Separate resource-limit follow-up

The worker's inherited receipt channel is unbounded while a receipt HTTP request
is pending. Its per-account `sent`/`outstanding` maps also retain receipt keys for
visited rooms/threads. This is not evidence that Wave 3's measured memory growth
has returned. A later change should bound admission/coalescing across this final
worker boundary while preserving accepted reads, per-thread identity, ordering,
retry, and shutdown ownership. Evicting pending reads without an explicit outcome
would violate the Wave 1 contract.
