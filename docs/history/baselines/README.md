---
kind: index
status: current
---

# Baseline manifests

JSON files here preserve measured results, exact source/binary identities,
platforms, failures and limitations. The 2026-11-24 folder migration moved them
without changing their bytes. Original provenance paths inside JSON remain
historical; they are not live navigation links.

Start with the [S6 acceptance manifest](2026-11-23-message-presentation-s6.json)
for the latest accepted message-presentation application, or the
[size investigation](2026-11-23-binary-size-audit.json) for completed optimization
experiments. Follow the corresponding [history record](../README.md) for context.

Do not rewrite old failures into successes or imply that an earlier platform run
validated later source. Record a new measurement separately. Local artifact paths
may no longer exist after cleanup; the tracked typed results remain evidence.
