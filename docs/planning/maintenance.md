---
kind: plan
status: active
---

# Maintenance and platform validation

This queue extracts unresolved maintenance work from the completed
[backend hardening record](../history/results/backend-hardening-plan.md#remaining-validation-and-maintenance).
It does not establish new runtime results. Platform proofs remain tied to their
source revisions; prior Linux40 results are not latest-source coverage.

## Platform work

- [ ] Run the standalone post-converter-removal Linux store profile (16 unit
  tests and one integration test). The recorded attempt stopped during SDK
  compilation. Remeasure current source and record the exact binary/revision.
- [ ] Execute native Windows Credential Manager, workspace/build, headless, ACL
  and directory-durability checks on a suitable runner. Verify current runner
  availability; earlier billing failures are historical, not a presumed current
  blocker. Configured CI is not execution evidence.
- [ ] Implement and validate Windows process/descendant ownership before enabling
  Windows PTY cases. Cover exit, failure, timeout, cancellation, detached children
  and pipe ownership; then expand from account/storage and text to supported media.

## Reliability and maintenance

- [ ] Improve bounded, sanitized diagnostics for transient fixture failures, and
  recheck the recorded `VERGEN_GIT_SHA` build-watch issue before changing it.
  See the [review debt](../history/reviews/hardening-review.md#other-remaining-work).
  Earlier Docker-control failures are historical; S6's server retry passed.
- [ ] Optional: remeasure current-source steady-idle CPU before investigating the
  earlier encrypted-cache increase on `92c346f`. That historical target miss is
  not a failed functional test or evidence of a current-source regression.
- [ ] Ongoing: maintain behavioral regressions for Matrix SDK and OpenTUI patches;
  review dependency upgrades separately and retire patches only after equivalent
  upstream behavior is verified.

The converter removal and personal macOS rollout are complete. No one-time
conversion cleanup remains. Keep product work in the
[message presentation queue](message-presentation.md#remaining-work), and preserve
historical measurements when closing an item. Resource-intensive builds and
native suites remain serialized, with synthetic profiles and owned cleanup.
