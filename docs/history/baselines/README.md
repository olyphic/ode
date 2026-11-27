---
kind: index
status: current
---

# Baseline manifests

JSON files here preserve measured results, exact source/binary identities,
platforms, failures and limitations. The 2026-11-24 folder migration moved them
without changing their bytes. Original provenance paths inside JSON remain
historical; they are not live navigation links.

The [keyboard foundation manifest](2026-11-25-keyboard-foundation.json) records
F0–F5 acceptance, final source/binary identity, all 57 native case outcomes and
platform limits.

The [Lua cutover manifest](2026-11-27-lua-configuration.json) records L0–L6
acceptance, all 59 terminal outcomes, registry/migration/profile/count evidence and
local platform limits.

Start with the [S6 acceptance manifest](2026-11-23-message-presentation-s6.json)
for the latest accepted message-presentation application, or the
[size investigation](2026-11-23-binary-size-audit.json) for completed optimization
experiments. Follow the corresponding [history record](../README.md) for context.

Do not rewrite old failures into successes or imply that an earlier platform run
validated later source. Record a new measurement separately. Local artifact paths
may no longer exist after cleanup; the tracked typed results remain evidence.
