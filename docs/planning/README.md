---
kind: index
status: current
---

# Planning

These are the authoritative queues for new work:

| Queue | Status | Next step |
| --- | --- | --- |
| [Desktop notification activation](notification-activation.md) | Banner/history clicks accepted on Apple Terminal, GNOME Terminal and Windows Terminal | Complete broader terminal, cross-account and independent-owner acceptance gates |
| [Vendored dependency maintenance](vendored-dependencies.md) | V0–V5 accepted locally | Use the operator guide for maintenance; no upstream upgrade performed |
| [Lua configuration and application data](lua-configuration.md) | L0–L6 accepted locally on macOS | Linux/Windows runtime validation; scripts, macros and reload remain separate scopes |
| [Keyboard configuration](keyboard-configuration.md) | TOML/JSON v1 accepted locally on macOS | Delivered prerequisite; new configuration work belongs to the Lua plan |
| [Keyboard foundation](keyboard-foundation.md) | F0–F5 accepted locally on macOS | TOML/JSON configuration follows in its separate implementation plan; scripting, macros and reload remain separate scopes |
| [Keyboard navigation](keyboard-navigation.md) | First navigation/action pass implemented | Remaining Back/history and feature proposals; keymap foundation and generated Help now owned by the foundation plan |
| [Seamless bounded timeline scrolling](infinite-scroll.md) | IS01–IS05 accepted locally on macOS | Delivered; Linux/Windows execution and bounded SDK relation-query API remain separate work |
| [Message presentation](message-presentation.md#remaining-work) | S0–S6 accepted locally | Scope S7 audio/voice, static locations and non-image gallery interactions |
| [Maintenance and platform validation](maintenance.md) | Open items have separate scopes | Confirm current runner availability and execute the unverified platform checks |

[Progressive disclosure](progressive-disclosure.md) describes the interaction
model. Its status table separates implemented behavior from future design intent.
Optional calls, live locations, polls, pins and gallery composition need their own
scope; they are not implied by S7.

For a new slice, freeze a contract from current integration before assigning fresh
worktrees. The original branch names and bases in older plans are historical
examples. Reuse the serialized build and validation pattern, not an old checkout.

Completed hardening plans and execution logs live in
[History](../history/README.md). They preserve earlier checklists; this directory
owns current priorities. The binary-size investigation is complete and the user
chose to retain current build settings; it is not an active optimization task.
