---
kind: index
status: current
---

# Architecture

Read the ownership contracts before changing backend or storage behavior:

1. [Timeline ownership](timeline-contract.md): the SDK's timeline authority and
   application boundaries.
2. [Projection and retention](projection-retention-contract.md): bounded memory,
   snapshots and history retention.
3. [Cache-first focused history](offline-focused-history.md): local resolution,
   offline pagination and honest availability limits.
4. [Backend library boundaries](backend-library-boundaries.md): reusable libraries
   and command/publication seams.
5. [Cache privacy policy](cache-privacy-policy.md): accepted encryption decisions
   and remaining metadata/export/temp boundaries.

## Message contracts

- [Rich text](contracts/message-rich-text-contract.md): explicit formatting,
  spoiler disclosure and shared visible text semantics.
- [Context surfaces](contracts/message-surfaces-contract.md): Message, Readers,
  Reactions, metadata, gallery details and target validation.
- [Surface parity map](contracts/message-surface-parity.md): accepted scope,
  evidence layers and deferred capabilities.
- [Matrix event catalog](matrix-event-catalog.json): machine-readable protocol
  inventory and feature gates; catalog coverage is not interactive support.

Contracts alone are not runtime evidence. Follow their acceptance links into
[History](../history/README.md), or choose new work from [Planning](../planning/README.md).
