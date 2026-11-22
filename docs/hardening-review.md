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
| Effective history limits and their origins are omitted by configuration inspection. | New Wave 3 settings added after the Wave 1.5 inspection schema. | Include global/profile effective history values and inheritance regression coverage (`4dc4b79`). |
| Reauthentication waits silently when credential repair is still pending. | New Wave 4 transition. | Share observable draining between exit and reauthentication; preserve leases and durability ordering (`5be4c88`). |
| New relations appended after a full historical corridor can be truncated before projection. | Wave 3 bounded focused history. | Apply a bounded relation overlay; an atomic SDK snapshot keeps live relations separate from navigation anchors (`f57e79a`, `2c77942`, `3551b64`). |
| Generic editing converts media/gallery content into text and discards its attachment metadata. | Inherited media editing, also applicable to newly supported galleries. | Guard unsupported editing in both projected UI capabilities and backend admission, including effective content changed under a stale edit draft (`a79e2f9`, `b20c468`). |

All listed corrective changes are implemented. The integrated workspace run
passed **800 tests**, with zero failures and 57 intentionally ignored opt-in
scenarios. Strict workspace Clippy, the no-desktop build, fresh debug build,
both complete SDK patch reproductions, and the pinned OpenTUI sparse-tree
reproduction pass. Real Tuwunel integration passed in 5.844 seconds with cleanup.
Final Linux source `77c8004` passed all **39** applicable terminal scenarios,
including gallery pixels/cache, live permission grants, reauthentication, and
native video controls; all cases exited successfully without leftover descendants.
The same source passed all **40** macOS terminal scenarios with the same clean
exit/descendant checks, including the additional native configuration-layer case.
The stripped, ThinLTO release build also passes three focused native terminal
scenarios: gallery pixels/viewer/parent reply/offline cache, live read-only room
permissions, and expired-session reauthentication. It reports
`ode 0.14.0-alpha.1 (77c8004)` and occupies 53,813,584 bytes. Its SHA-256 is
`7b162fb4b07ff8600094f405248660425f62a51d03a139f851cecc7f08d6b476`.
The [platform record](wave4-platform-validation.md) retains source/build identity,
the earlier 38-case checkpoint, and interrupted attempts separately.

The first integrated run exposed two useful follow-ups. The history regression
initially revealed that splitting a flattened cache still treated live relations
as navigation anchors; the atomic SDK snapshot fixed that without relaxing the
anchor assertion. The delayed-decryption fixture previously expected a plaintext
edit of an encrypted message to succeed; it now rejects that forgery, then
exercises a genuine encrypted edit and redaction. One old media action-order
expectation was updated to reflect intentionally unsupported editing. Strict
Clippy also caught a projection wrapper used only by tests; it is now test-only.

Review has not found additional actionable defects in notification
filtering, session persistence/generation gates, active-worker retirement,
command admission, configuration loading/selection, the backend extraction, or
the private Linux audio fixture. Static review is not proof that every runtime
interleaving is covered.

## Separate resource-limit follow-up

**Resolved in Wave 5 (`7527578`).** The inherited unbounded worker channel and
receipt maps are replaced by bounded admission/coalescing: 256 outstanding scoped
keys, one issued request, and 512 successful deduplication keys. Captured read
observations prevent delayed reads from acknowledging unseen messages, and
rejected admission has no local read/notification effects. Caller retries are
also bounded. Retirement seals admission while issued refresh-capable work keeps
its credential/profile lease ownership.

Contract, slice, and integration reviews closed delayed-boundary, notification
coverage, obstruction-close retry, and selected-room visibility findings. The
[Wave 5 results](backend-hardening-plan.md#wave-5-results-and-review) record final
independent re-review, 827 workspace passes, 41 macOS and 40 Linux terminal
passes, real Tuwunel, and release smoke tests. No additional vendor patch was
needed. This follow-up was preventative bounding of an inherited path, not proof
that Wave 3's previously measured memory growth had returned.

## Retirement responsiveness follow-up

Wave 6 resolves ordinary sync long-poll waiting through a typed SDK transport
cancellation seam, preserving crypto/response processing and refresh ownership.
The controlled held-sync drain measurement falls from 1,582 ms to 10 ms; vault
unlock remains a separate cost. Guard retirement stops background work even
while an issued logout command is pending. Contract and final integration review
are clear, with nine independent adversarial regressions, 836 workspace passes,
41 macOS and 40 Linux terminal passes, and real Tuwunel. The
[Wave 6 record](backend-hardening-plan.md#wave-6-results-and-review) distinguishes
warm Linux validation from interrupted cold Docker attempts.

## Other remaining work

The [Wave 5+ execution plan](backend-hardening-plan.md#waves-5-onward) sequences
these items and defines ownership, acceptance checks, and decision gates.

- **Windows validation and terminal ownership:** hosted jobs cannot start while
  GitHub's account billing/spending restriction is active. Native Windows
  Credential Manager and application checks remain unverified. The terminal
  harness also needs Windows process/descendant ownership and cleanup before
  Windows PTY smoke tests can be enabled; it currently fails closed.
- **Intentional retirement waits:** Wave 6 interrupts ordinary sync long-polls,
  while issued writes, member/history reads, send preflights, entered crypto
  processing, refresh exchanges, and credential repair retain their ownership.
  These can still keep an account busy. Any further cancellation seam requires evidence
  that it preserves durable results and account-lock ownership.
- **Local Linux build infrastructure:** two cold Docker builds became
  unresponsive to container control despite bounded resources and serialized
  compilation. Verified warm-source/binary execution passes all 40 terminal
  cases. Neither CPU affinity, a native source volume, nor the requested pipeline
  setting is established as a root-cause fix. Hosted cold/native Windows checks
  remain blocked separately by billing.
- **Residual idle CPU:** the last quiet Wave 3 measurement was 0.865% of one core
  after activity, above the 0.75% target. The former 109% feedback loop was fixed.
  This is a tuning follow-up; those measurements have not been repeated after
  Wave 4 and its review fixes.
- **Dependency maintenance:** the Matrix SDK and OpenTUI patches remain an
  ongoing rebase/review obligation. Reproduction checks and behavioral
  regressions now make that work explicit; they do not eliminate it.
- **Cache privacy policy:** credentials and private crypto records are encrypted,
  while state/event/media caches retain the existing unencrypted policy.
  Changing that boundary is a separate product/security decision.

Gallery sending, embedded video/audio/file controls, and media-caption editing
are feature gaps rather than unfinished hardening waves. Unsupported editing is
blocked to preserve attachments. Malformed known gallery items can still fail
the SDK's typed deserialization, as documented in the gallery record.
