---
kind: index
status: current
---

# Documentation

Start with the section that matches your task:

| Section | What you will find | Read first |
| --- | --- | --- |
| [Guides](guides/README.md) | Using and configuring the app | [Interface and shortcuts](guides/interface.md) |
| [Architecture](architecture/README.md) | Current ownership, storage, protocol and UI contracts | [Timeline ownership](architecture/timeline-contract.md) |
| [Planning](planning/README.md) | Active queues and intended interactions | [Remaining message work](planning/message-presentation.md#remaining-work) |
| [History](history/README.md) | Dated audits, reviews, measurements and execution evidence | [Latest message acceptance](history/results/message-context-results.md) |

Current milestone: **S0–S6 is implemented and validated locally; S7 richer media
has not started.** The full S6 acceptance checkpoint is `b11d8f0`. Later
incremental UI changes have focused checks recorded separately; they do not
replace that full acceptance identity. The [S6 manifest](history/baselines/2026-11-23-message-presentation-s6.json) records
actual checks and platform limits; it does not imply exhaustive Matrix coverage.

Keyboard foundation F0–F5 is accepted locally at `0d3a347`. Its
[results](history/results/keyboard-foundation-results.md) and
[manifest](history/baselines/2026-11-25-keyboard-foundation.json) record final
frontend/native validation and limits. The follow-up
[keyboard configuration guide](guides/keyboard-configuration.md) documents
the delivered TOML/JSON binding model, now an import format; its [execution record](history/results/keyboard-configuration-results.md)
tracks validation. Scripts, macros and hot reload remain deferred.

Lua configuration L0–L6 is accepted locally at `f9873af`: an application account
registry, modular values, selectable preference profiles, composed keymaps and
navigation counts. Use the [Lua guide](guides/lua-configuration.md) and
[execution record](history/results/lua-configuration-results.md). TOML/JSON is
retained for inspection and explicit migration, rather than runtime overlays.

## Reading paths

- **Using ode:** interface guide → [account security](guides/accounts-and-security.md).
- **Refining keyboard behavior:** [binding and interaction audit](history/audits/keyboard-interactions-audit.md)
  → [foundation plan](planning/keyboard-foundation.md)
  → [agent migration guidance](guides/keyboard-migration.md).
  The [earlier navigation plan](planning/keyboard-navigation.md) records delivered
  behavior and separate remaining feature proposals.
- **Building a feature:** planning queue → relevant architecture contract → prior
  results and fixture coverage → [contribution workflow](../CONTRIBUTING.md).
- **Investigating a decision or regression:** history index → dated record →
  baseline manifest. Old failures remain evidence, not automatically current bugs.

The planning documents own active queues. Guides describe implemented behavior;
designs may also describe future intent. Historical records preserve original
revisions and outcomes instead of being rewritten as current plans.

## Metadata and maintenance

Markdown documents use small YAML frontmatter blocks:

- `kind`: index, guide, architecture, contract, decision, plan, design, audit,
  review, results or measurement.
- `status`: current (maintained reference), active (work queue), accepted
  (implemented contract/decision), partial (design with delivered and future
  portions), or historical (evidence at a stated revision).

Metadata is navigation help, not test evidence. Dates and source revisions stay
in the body where their meaning can be explained. Each section index should link
to new documents; historical documents should point to the current queue rather
than acquire a second active backlog.

Man pages and packaged assets remain at `ode.1`, `ode.5`, `ode.svg` and
`ode.metainfo.xml` to preserve packaging paths. The protocol catalog lives in
[architecture](architecture/matrix-event-catalog.json); immutable numeric evidence
lives in [history/baselines](history/baselines/README.md).

The folder migration updated repository links and code references. External
bookmarks to old file paths need the new paths; document headings and explicit
legacy anchors were retained. Historical JSON provenance paths remain unchanged.
