---
kind: review
status: historical
---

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
The [platform record](../results/wave4-platform-validation.md) retains source/build identity,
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
[Wave 5 results](../results/backend-hardening-plan.md#wave-5-results-and-review) record final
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
[Wave 6 record](../results/backend-hardening-plan.md#wave-6-results-and-review) distinguishes
warm Linux validation from interrupted cold Docker attempts.

## Other remaining work

The [Wave 5+ execution plan](../results/backend-hardening-plan.md#waves-5-onward) sequences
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
- **Idle CPU measurement limits:** Wave 7 corrects an opt-in mock device-key
  response and shares notification settings within each housekeeping pass.
  All 24 primary release windows and six fresh-process confirmation windows are
  below the observed 0.75% target. The 100-room text/PNG aggregates fall from
  0.829/0.763% to 0.684/0.663%; small text is essentially unchanged. Three values
  near 0.729% retain counter-resolution uncertainty, so this is a confirmed
  observed pass, not an uncertainty-free bound. The wave explicitly stops here;
  [all raw data and the disposition](../results/backend-hardening-plan.md#wave-7-implementation-and-results)
  remain available. No broader SDK optimization is implied.
- **Test/build infrastructure:** the history-window smoke failed on the first
  macOS/Linux runs, then passed unchanged in isolated macOS checks and the final
  full Linux run. Startup hydration moving the first pointer target is a source-
  identified hypothesis; the original assertion was not retained, so the cause
  is unconfirmed. Preserve bounded sanitized phase/assertion diagnostics on a
  future reproduction. Cargo's generated Vergen metadata also lacks a watch for
  `VERGEN_GIT_SHA`; Linux validation refreshed it through an already-watched
  variable and verified the actual final version/hash. Add that missing watch
  separately. Neither workaround establishes a Docker-control-stall fix.
- **Dependency maintenance:** the Matrix SDK and OpenTUI patches remain an
  ongoing rebase/review obligation. Reproduction checks and behavioral
  regressions now make that work explicit; they do not eliminate it.
- **Cache privacy:** state/event/media encryption is implemented and the sole
  retained profile was converted and verified after restart with build
  `92c346f`. The temporary converter is removed; replacement `303be28` is installed,
  passes macOS release checks and reopened the existing encrypted profile.
  The native macOS SDK Tuwunel retry passes with owned cleanup verified.
  Linux `303be28` app/SDK and headless builds pass; its first normal attempt was capped
  during a separate SDK test-profile rebuild. A subsequent single runtime-only
  lane passed all 40 current `303be28` terminal cases using the same verified binary,
  without an app/SDK/store rebuild, and completed owned cleanup. Standalone
  Linux16+1 store and optional 36 driver-unit profiles remain unexecuted. Both
  attempts remain separate from historical `92c346f` results. Record encryption leaves
  documented metadata,
  exports/playback temp files and active memory outside its boundary. The
  [measurements](../../architecture/cache-privacy-policy.md#measured-8b-result-and-operational-cutover)
  expose a modest idle CPU increase and a measured miss of the old 0.75% target;
  they do not claim a performance gain. Full startup authentication reads each
  protected payload, so cost scales with retained cache size. Native Windows ACL
  and directory-durability coverage remain outstanding.


Gallery sending, embedded video/audio/file controls, and media-caption editing
are feature gaps rather than unfinished hardening waves. Unsupported editing is
blocked to preserve attachments. Malformed known gallery items can still fail
the SDK's typed deserialization, as documented in the gallery record.
