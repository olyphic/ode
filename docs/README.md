# Documentation guide

Current planning status, reviewed 2026-11-24: **message presentation S0–S6 is
implemented and validated locally; S7 richer media has not started.** The accepted
application checkpoint is `b11d8f0`. Later documentation commits do not change
that tested application identity.

## Start here

| Need | Reference |
| --- | --- |
| Use the app; find current shortcuts, media support and theme behavior | [Interface guide](opentui.md) |
| Choose the next implementation task or check what remains | [Message presentation plan](message-implementation-plan.md#remaining-work) |
| Understand intended presentation and progressive disclosure | [Interaction design](message-disclosure-design.md); its status table separates delivered and future behavior |
| Check executed tests, revisions, failures and platform limits | [Implementation results](message-context-results.md); [S6 acceptance manifest](baselines/2026-11-23-message-presentation-s6.json) |
| Change rich-content or context-surface behavior | [S5 rich-text contract](message-rich-text-contract.md), [S6 surface contract](message-surfaces-contract.md), [surface parity map](message-surface-parity.md) |
| Trace original gaps and stable audit IDs | [2026-11-22 baseline audit](matrix-rendering-audit.md), [protocol catalog](matrix-event-catalog.json) |
| Understand backend architecture and completed hardening waves | [Backend plan and execution record](backend-hardening-plan.md), [independent review](hardening-review.md), [library boundaries](backend-library-boundaries.md) |
| Review binary-size measurements and the decision to retain current settings | [Size investigation](binary-size-audit.md) |

## Document roles

The implementation plan owns the current message-work queue. The interface guide
describes implemented behavior. Design documents may also contain unimplemented
intent; their status sections and the plan identify that boundary. Contracts
specify behavior but do not by themselves prove runtime acceptance.

Audits, dated results and baseline manifests preserve evidence from their stated
revision. A historical failure or missing feature is not automatically present in
the latest app. Read the current status before using an old row as a new task.
Keep those records and stable links; mark them historical rather than rewriting
old results as successes.

S6's latest local acceptance includes 1,057 passing workspace tests and all 55
registered native scenarios. This is not exhaustive Matrix protocol coverage or
evidence of executing the latest source on every platform. Follow the manifests
for exact scope. Local `target/` and `/tmp` logs are disposable; tracked manifests
retain their measurements and dispositions after artifact cleanup.
