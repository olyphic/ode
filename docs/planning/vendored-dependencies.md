---
kind: plan
status: accepted
---

# Vendored dependency maintenance

Make Matrix SDK/SQLite and OpenTUI maintenance reproducible and approachable
without changing upstream versions or runtime behavior in this work.

| Slice | Scope | Acceptance | Status |
| --- | --- | --- | --- |
| V0 | Inventory source/native inputs and current reproduction checks | Every maintained component distinguished from dependency-managed vendored builds | Complete |
| V1 | Ordered patches by purpose with rationale, upstream tracking, removal conditions and tests | New stacks reproduce the current trees byte for byte | Complete |
| V2 | Unified status, verification, candidate preparation, refresh and import commands | Disposable candidates; failed replacement preserves valid active sources; meaningful fixture tests | Complete |
| V3 | Canonical OpenTUI native metadata and compatibility checks | Installer and checks consume one pin; current release/header/checksums unchanged | Complete |
| V4 | Operator guide and CI using the same commands | No repeated source pins in CI; documented conflict, edit, upstream removal and recovery flows | Complete |
| V5 | Integrated validation and independent review | Source reproduction, focused tooling tests, formatting and strict Clippy pass; limitations recorded | Complete |

The [operator guide](../guides/vendored-dependencies.md) describes the maintained
workflow. Existing runtime patch coverage remains in
[vendor/README](../../vendor/README.md#behavior-regression-coverage). This change
does not perform an SDK/OpenTUI upgrade or claim new platform runtime validation.

Candidate tooling treats upstream sources as data; it does not execute upstream
scripts. Source reproduction is separate from runtime acceptance. Preserve
fixture isolation and serialize shared native builds as required by CONTRIBUTING.

All slices are complete. [Acceptance evidence](../history/results/vendored-dependencies-results.md)
records exact checks, independent review corrections and platform limits.
