---
kind: guide
status: current
---

# Keyboard migration guidance for agents

Read the [foundation plan](../planning/keyboard-foundation.md) before changing
keyboard actions, context composition or binding ownership. The user authorized
fixing inconsistencies during migration, including cases not listed initially.
This guide is a decision procedure, not evidence that migration is implemented.

## Identify the actual behavior

1. Trace the event from app capture through local handlers, native widget maps
   and app defaults. Record the focused control, semantic context, overlay/input
   boundary and actual terminal event. A raw key alias is not a separate key
   merely because two shortcut strings differ.
2. Trace the action from key/menu/button/palette to target resolution, eligibility
   and execution. Determine whether the problem is wrong context, wrong target,
   inconsistent implementation, stale discovery, or an intentional local default.
3. Compare with current guides, tests and related surfaces. Historical audit
   findings must be checked against current source; some were already corrected.
   Inspect native behavior before inferring scrolling or editing units from names.

## Decide whether and how to fix it

Fix within the migration when behavior violates an agreed foundation rule,
disagrees with current documented intent, bypasses configurability/validation,
leaks bindings across an input boundary, or differs accidentally between entry
points for the same operation. An established test can characterize an existing
bug; update it with a documented behavior rationale rather than preserving the
bug solely to keep the test unchanged.

Different local defaults are not inherently inconsistencies. Editors may own
letters that navigate lists elsewhere. Secret fields expose fewer editing
operations. Help may deliberately scroll from its query input. Full-page and
half-page operations are different actions. A closed pane may legitimately make
directional movement a quiet no-op. Encode supported exceptions explicitly.

For a collision, prefer the narrowest semantic context that expresses the
intended interaction, reusable capability sets for shared behavior, and a
condition for temporary state. Do not invent a new context for every combination
of permissions/state, bind based on stale selection, or add another earlier
hardcoded key check. New context names need a distinct user-facing interaction
and documented exact-focus/focus-within semantics. Layout-only changes should not
rename a semantic context.

Do not treat a condition mismatch as action failure. Nonmatching bindings are
skipped before selecting a winner. Once selected, unavailable or stale actions
consume the key and explain the reason; they never silently invoke another
command. Intentional conditional alternatives, such as reply versus failed-send
retry, belong in binding conditions. Ordinary edge movement remains quiet.

When adapting OpenTUI, do not use action availability as `Command.enabled`:
disabled commands can hide bindings before selection. Keep matching invocation
entries reachable and consume unavailable actions inside the invocation adapter.
Test a competing lower binding and native text insertion, not only the error text.

Distinguish semantic selectors from focused instances. Two messages can share
all context facts while a focus change still cancels a chord. Explicitly track
focus/session lifetime rather than relying solely on the engine's reset behavior.
For discovery, use the captured origin path/facts while dispatching Help/palette
keys against live focus; retain the original origin through nested discovery.
Recheck availability and target lifetime live and never retarget stale invocations.

Validate complete binding generations before installing OpenTUI/native maps.
Failed replacement must retain the last valid generation, and local removals
must not change siblings. Coherent installation and Rust-provider replacement
tests are in scope; file watching and a hot-reload feature are not required.

Choose and document a reasonable default when the source provides enough
evidence. The user's authorization covers routine inconsistency fixes; this guide
does not add an approval requirement. Record genuinely unresolved product choices
and continue independent migration work. Unimplemented Matrix features, a script
runtime, macro execution and unrelated navigation redesigns remain outside scope.

## Record and verify the change

Add a KF entry to the foundation plan (or its linked maintained inventory once
created) containing:

- Source checkpoint and relevant handlers/defaults.
- Reproduction context, terminal event and before/after behavior.
- Classification: defect, explicit exception, terminal limitation or deferred
  feature/choice, with the reason.
- Canonical action, target/capability, owning context, conditions and precedence.
- Changed discovery/user documentation and test evidence or remaining limits.

Use focused tests for the corrected contract, actual-widget dispatch for focus
and native-default interactions, and native PTY coverage when raw input or
surface lifecycle changes. Include neighboring contexts to show the fix did not
capture ordinary typing or leak through a modal. Test removal as well as adding
a shortcut; inherited native behavior must not reappear unexpectedly. Verify
menu/palette parity and stale targets when changing entity actions.

Remove superseded binding/handler/help paths as each slice migrates. Residual
`key.matches`, `.bind`, raw `KeyCode` matches and app defaults must be classified;
some are legitimate input adapters, but no alternate shortcut dispatcher should
remain hidden behind the new system. Follow contribution checks and fixture
isolation requirements. Runtime migrations require the focused, actual-widget and isolated native
acceptance evidence described above. Documentation-only corrections need link/diff
checks; they do not independently establish runtime acceptance.
