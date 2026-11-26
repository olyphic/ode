---
kind: plan
status: accepted
---

# Configurable keyboard foundation

This plan owns the action, context and binding migration. It records the design
agreed with the user on 2026-11-24, against source checkpoint `c6a75ea`. No
implementation or test acceptance is implied by this document. The earlier
[keyboard navigation plan](keyboard-navigation.md) preserves its delivered
behavior and separately scoped feature proposals; its general keymap and
generated-help follow-ups are now owned here.

Current follow-up: [keyboard configuration](keyboard-configuration.md) implements
TOML/JSON version 1 over this foundation; final configuration acceptance is tracked
separately. The original scope and evidence below preserve the foundation's
format-independent checkpoint. For current syntax, use the
[keyboard configuration guide](../guides/keyboard-configuration.md).

## Agreed scope

- Use the vendored `opentui::keymap` engine for mappings, layers and sequences.
- Build the format-independent foundation first, with Rust-supplied defaults.
  TOML, JSON, Lua and other providers remain undecided. Prior chat examples were
  illustrative, not an accepted schema or public API.
- Cover all keyboard surfaces in slices: authenticated chat, ordinary editors,
  dialogs and completion, login/account access, secret fields and media.
- Implement contextual remapping, explicit conditions, typed action arguments,
  key sequences/chords and an action registration extension point. A scripting
  runtime and multi-action sequences/macros are deferred.
- Correct inconsistencies during migration. Record known cases up front and
  apply the [agent guidance](../guides/keyboard-migration.md) to newly found cases.
- A binding whose context/conditions do not match is skipped. Once a binding
  wins, an unavailable action consumes the event and explains why; it does not
  invoke a lower-priority command or insert text. Ordinary boundary no-ops, such
  as moving above the first item, remain quiet.
- Fine-grained contexts need neither unique defaults nor a binding for every
  action. All keyboard operations must be addressable through the foundation.

## Architecture to establish

The flow is: action registry + semantic surface declarations + reusable binding
sets + provider rules -> context composer -> effective OpenTUI layers. These are
responsibilities, not mandatory Rust module/type names.

### Actions and invocation

Actions have stable names, validated typed arguments, target requirements,
discovery metadata, availability with reasons, and handlers. Keep string IDs at
the external boundary and typed values inside Rust. Keys, menus, buttons and the
palette converge on the same semantic invocation path for migrated operations.
Availability is rechecked at execution, including direct invocation; it is not
merely a filter that hides unavailable commands from the palette.

An invocation records its origin and either resolves a target from the current
interaction or carries an explicit captured target. Resolve before opening a
palette/dialog that takes focus. Preserve identity-based message resolution,
current permissions and content revision checks where applicable; account/view
changes must invalidate stale targets. Never substitute an unrelated current
selection when a captured target disappears. UI actions continue to emit backend
`Intent`s where needed; this work does not merge the two layers.

Distinguish entity actions (`message.react`, `composer.send`) from focused-control
operations (`selection.next`, `editor.undo`, `control.activate`). Surface adapters
implement the latter using the actual native controls. Register supported secret
editing operations separately, preserving the existing secret-storage contract.

The extension point accepts named actions, argument validation, metadata,
availability and invocation handlers with explicit registration lifetime. It
does not require Lua, raw widget access, arbitrary async macros or key simulation.

### Contexts, capabilities and facts

Use a finite, documented registry of semantic contexts. The interaction path
follows focus without mirroring decorative widget containers. A message instance
shares the `message` context with other messages; it has a separate entity target.
Contexts compose, e.g. `app -> chat -> timeline -> message`. A room picker instead
creates `app -> room_picker -> room_picker.query`, with an input boundary that
excludes underlying chat bindings. Explicit application commands may cross a
boundary according to declared policy.

Semantic context names are selectors, not interaction-instance IDs. Track the
focused instance and a focus/session generation separately: moving between two
messages with identical contexts/capabilities still changes the interaction.
Replacing an entity under a surviving control must also invalidate pending input.
Use instance IDs, generations or an equivalent contract; persistent IDs for every
decorative widget are not required. The paths above are conceptual root-first
paths; the adapter must translate to OpenTUI's leaf-first focus path rather than
passing the examples through unchanged.

The starting inventory is:

| Family | Proposed contexts |
| --- | --- |
| Application | `app`, `chat` |
| Sidebar | `space_rail`, `room_list`, `room_search` |
| Conversation | `timeline`, `message`, `message_actions`, `composer` |
| Find | `message_find`, with `query` and `results` children |
| Pickers | `room_picker`, `space_picker`, `command_palette`, with actual query/results children |
| Message information | `message_details`, `message_links`, `reaction_picker`, `reaction_info` |
| Room information | `room_details`, `read_by` |
| Media | `image_viewer`, `video_viewer`, `media_gallery` |
| Other dialogs | `help`, `join_room`, `upload`, `verification`, `recovery`, `logout` |
| Account access | `account_picker`, `sign_in`, `unlock`, `account_removal` |

Finalize names and actual focused children in the inventory slice. Expose body,
query and result contexts only for independently focused interactions that exist.
The inspector keeps its semantic context when moved between a panel and dialog;
placement can be a fact. Define whether each selector matches exact focus or
focus within descendants. A message action control may supply a message target
without inheriting every bare-letter timeline-message binding.

Reusable capabilities include editable, selectable, scrollable, activatable,
dismissible and message-target. Configuration can select supported capabilities;
it cannot grant operations a control does not implement. Ordinary editable
capability defaults do not automatically apply to secret fields.

Typed facts express transient state, e.g. completion open, search has a query,
message send failed and selection has an item. A small boolean condition model
supports providers without selecting a textual condition grammar. Keep binding
eligibility distinct from action availability: `r` on a failed send can explicitly
select retry, while a winning Edit action that is unavailable does not fall back.

### Composition and dispatch

Defaults are reusable sets, such as selection, editing, scrolling and message
operations. Compose those into surfaces rather than copying all bindings into
every fine-grained context. Collect layers within the active input boundary,
apply explicit state conditions, then resolve precedence deterministically.

The implementation contract must specify context specificity, explicit local
bindings over inherited capability defaults, state-specific overrides, provider
order within the same context, and stable tie resolution. User rules override
defaults within the same context; they do not gain unconditional global priority.
Do not use incidental widget construction or registration order as policy.

Represent no match, pending sequence, consumed, and matched-but-unavailable
distinctly. Account for OpenTUI's rejection/fallback behavior: action failure must
not be translated to engine rejection after selection. OpenTUI also filters
disabled commands before selecting bindings, so action availability must not map
to `Command.enabled` or otherwise make a matching binding invisible. Binding
eligibility determines layer participation; a selected binding calls a reachable
invocation adapter that checks live action availability and consumes failures.
Discovery may show an action as unavailable without removing its dispatch entry.
Do not expose the engine's unchecked `run_command` path as the public invocation
API.

Define replacement, addition, removal of a specific inherited binding, removal
of an action's bindings in a context, and explicit key blocking independently.
Unbinding does not unregister the action. Removal includes native defaults, so
there is no hidden second keymap that unexpectedly restores a removed shortcut.
Unmatched ordinary text and paste retain native handling. Validate unknown IDs,
unsupported operations/arguments, ambiguous equal-priority rules and sequence
prefix conflicts with source-aware diagnostics.

### Validated activation

Compile and validate a complete candidate binding generation before installing
its OpenTUI registrations and native widget maps. Do not rely on the engine
skipping invalid entries while installing the rest. Activate a valid generation
coherently between input events, including discovery data, native adapters and
registration lifetimes; partially replaced maps must never receive input. Keep
the previous generation usable until replacement succeeds. On failure retain it
and report source-aware diagnostics; if initial activation has no valid previous
generation, report initialization failure rather than expose partially bound UI.

Context-local removal must suppress the matching inherited binding only where
the removal applies, including overlapping parent/capability defaults. It must
not globally delete the parent's binding or alter sibling contexts. Define the
matching rules for specific-key removals versus action-wide removals in F0.

This is an installation/replacement contract, exercised with Rust providers.
File watching, live configuration reload and a reload settings UI are deferred.

### Sequence lifetime

Sequences need declared timeout, mismatch, cancellation and text handling rules.
Reset pending input on focus/boundary/account changes and layer replacement, with
generation-safe timers. Do not rely solely on OpenTUI's automatic focus reset:
the adapter must notice instance changes even when semantic selectors are equal.
Successful binding-generation replacement cancels old pending input/timers;
failed candidate validation leaves the active generation intact. Handle
press/repeat/release and bracketed paste without
accidental replay. Legacy terminal aliases cannot be distinguished when the
terminal reports identical events; record rather than invent distinctions.

### Discovery

Help, palette shortcut labels and relevant inline hints query effective bindings,
including inherited defaults and active conditions. Include unbound actions in
action discovery where appropriate. An inspector shows the active interaction
path, capabilities/facts, matching and shadowed bindings, source and precedence,
and action availability reasons. Never expose secret values in diagnostics.

Discovery has an explicit origin/query context separate from the live context
receiving Help/palette key events. Before opening discovery, capture the semantic
interaction path, capability descriptors, binding-condition facts, instance/session
identity and entity target references. Capture descriptors and identity, not secret
values or ownership of transient widgets. Help opened through the palette carries
the palette's original origin rather than replacing it with the palette context.

Binding matching for contextual discovery uses the captured origin/facts and the
current valid binding generation; typing in Help must not turn that query into
Help's own editing context. Compute displayed action availability from live state
against the captured targets and mark vanished interactions unavailable. Help's
own bindings still dispatch against its live focus path. Execution never treats
the snapshot as authority: revalidate session, target and applicable control
lifetime, without substituting a new focus or target. General action searches may
list other contexts, but must label them separately from origin-effective bindings.

## Initial migration inventory and inconsistencies

These are current source observations, not assertions that historical audit
findings all remain unfixed. Extend the table as implementation uncovers cases.

| ID | Observation and source | Required treatment |
| --- | --- | --- |
| KF01 | `commands.rs` combines actions, static help, shortcuts and Global/Base; `ui.rs` capture order supplies finer routing | Split action metadata, binding definitions and explicit composition; preserve intended ownership rather than incidental order |
| KF02 | Widget help declarations are not executable bindings; editing, lists, cards and panels bind elsewhere | One effective binding inventory for execution and discovery; migrate native defaults too |
| KF03 | `handle_message_key` overloads `r` for reply/retry; some operations call behavior directly; shared/local action enums overlap | Explicit conditional bindings and shared invocation/validation |
| KF04 | `keyboard_ui.rs` captures pane Ctrl+H/J/K/L before editors; legacy linefeed is intentionally handled differently in editors | Document collisions with native editing and actual legacy aliases; select an explicit default and test real bytes before changing it |
| KF05 | `gg` state is separately tracked for lists and messages | Use engine sequence state with consistent reset, cancellation and boundary ownership |
| KF06 | `help_ui.rs` reconstructs focus context; palette already captures origin; panel/dialog layouts share semantics | Central context snapshot, preserve captured targets, generate effective help |
| KF07 | Login has separate capture, secret fields match raw codes, media has local controls, native app/widgets add defaults | Inventory and migrate every owner, retaining restricted secret operations and terminal input handling |
| KF08 | `modal_list.set_keymap` resets native picker defaults on entry | Replace with explicit lifecycle-owned maps; verify fresh/reopened surfaces and no shared-map leakage |
| KF09 | `handle_help_key` intentionally lets Ctrl+U/D scroll Help from its query input | Represent the exception as an explicit scoped binding; do not copy it into ordinary search/editor contexts |
| KF10 | Native scroll actions and ode row/page/half-page wrappers have different units (earlier audit was corrected) | Preserve documented semantic distances through surface adapters; test actual native behavior rather than infer from enum names |

Source entry points: `src/frontend/commands.rs`, `ui.rs`, `keyboard_ui.rs`,
`sidebar_list.rs`, `help_ui.rs`, `message_interaction.rs`, `message_find_ui.rs`,
`room_picker_ui.rs`, `details_focus_ui.rs`, `message_details_ui.rs`,
`read_receipts_ui.rs`, `login.rs`, `unlock_ui.rs`, `secret_field.rs`,
`image_viewer.rs`, `video_viewer.rs`, `components.rs`, `appearance.rs`, and the
vendored OpenTUI input/widget/app defaults. Use the
[historical audit](../history/audits/keyboard-interactions-audit.md) as a search
inventory, not a current bug list.

## Implementation progress

F0–F5 is complete and locally accepted on macOS arm64. Inventory/contracts were
committed as `90575e9`, the initial core checkpoint as `de5239c`, and the integrated
implementation as `0d3a347`; all were pushed to main. The
[maintained inventory](keyboard-foundation-inventory.md) resolves every surface
and baseline source-ledger group to registered operations, native text/paste
handling or explicit adapters. The [execution record](../history/results/keyboard-foundation-results.md)
and [manifest](../history/baselines/2026-11-25-keyboard-foundation.json) record 574
final frontend tests, all 57 native PTY cases, workspace integration, vendor
reproduction, disposable-server validation and closed independent review findings.
They distinguish the workspace checkpoint from final focused/frontend deltas.

The accepted foundation uses Rust defaults and vendored `opentui::keymap`.
Configuration syntax, script runtimes, multi-action sequences and hot reload
remain separate subsequent scopes. Linux/Windows runtime and hardware-layout
limits are explicit in the execution record, not implied by local acceptance.

## Implementation slices

| Slice | Work | Exit criteria |
| --- | --- | --- |
| F0: inventory and contracts | Enumerate current keys/actions/owners/native defaults; finalize context names and dispatch/sequence/override policy; classify known inconsistencies | Maintained coverage map includes every surface and a rationale for intentional exceptions; instance identity, origin queries, scoped removal and activation policies have explicit expected outcomes |
| F1: registry and composer | Action/argument/target/availability API, context/fact model, Rust binding provider, OpenTUI adapter, registration lifecycle | Focus/boundary precedence, scoped removal/blocking, consumed unavailable actions without disabled-command filtering, origin queries, coherent activation and sequence lifetime exercised independently of config syntax |
| F2: message and composer slice | Migrate message/menu/palette invocation, composer editing/send, completion and associated targets | Actual-widget parity, contextual reply/retry, unavailable Edit, stale palette targets, typing and completion precedence; no duplicate handlers for migrated keys |
| F3: navigation and dialogs | Sidebar/rail, pickers, search, panels, inspectors, Help, reactions/readers, remaining authenticated dialogs, focus/activation defaults | Wide/narrow and fresh/reopened surfaces agree; list/scroll/editor capability defaults and local exceptions compose correctly |
| F4: account and media surfaces | Login, unlock, account removal, secret editing, image/video/gallery controls and remaining app defaults | All keyboard surfaces inventoried and migrated; supported secret operations remain isolated; terminal aliases and media ownership verified |
| F5: discovery and acceptance | Complete effective Help/hints and context inspector; audit residual key matching; update guides and migration records | No behavior-producing hardcoded shortcut bypasses without an explicit justified adapter boundary; all coverage-map rows resolved; final checks recorded |

Build basic effective-binding inspection during F1 to help debug each later
slice; F5 completes the user-facing discovery work. Temporary old/new routing
coexistence needs one explicit owner per migrated key/context. Each migrated slice
removes the corresponding old handling, including help-only duplicate records.
No new Matrix features, general Back/forward history or Vim editing emulation
are implied by this migration.

## Validation and completion

For each slice, run focused registry/composer tests and actual-widget dispatch
tests. Verify context match versus action failure, same-context user overrides,
capability inheritance, modal isolation, native unbinding, direct invocation,
target mutation, registration disposal and effective Help. Sequence tests cover
timeout/mismatch/focus changes and ordinary text/paste handling. Confirm quiet
boundary no-ops and visible actionable unavailability reasons.

Include these reviewed-contract acceptance cases:

- A context-matching unavailable Edit binding remains the winner despite a
  lower-priority executable binding and native text insertion; neither fallback
  runs, and the unavailable reason is reported. An explicitly nonmatching
  condition does allow selection of the next candidate.
- Starting a chord on one message and focusing another with identical selectors
  cancels it. Replacing the account/entity while retaining the control also
  invalidates pending input; old timeout callbacks cannot affect a new sequence.
- Open Help from composer, picker query, picker results and message. Contextual
  bindings describe each origin while Help keys operate Help. Repeat via the
  palette; mutate/remove the original target and verify live unavailability and
  execution rejection rather than retargeting.
- Invalid initial maps fail initialization coherently. Invalid replacement maps
  retain every prior binding/native map/discovery entry. Valid replacement changes
  them as one generation and invalidates old pending input/timers. Removing an
  inherited binding in one context leaves sibling contexts unchanged.

Add bounded native PTY coverage for changed input paths, including legacy bytes
and enhanced keyboard events, fresh/reopened surfaces, narrow/wide layouts,
completion, login, secret inputs and media. Follow `CONTRIBUTING.md` for isolated
fixtures, test-driver registration, serialized native builds and redacted
artifacts. Do not test against personal profiles or reuse secret values in
diagnostics. Run repository formatting, Clippy and appropriate workspace/native
acceptance checks at a coherent integration checkpoint, recording commands,
revision, results and platform limits. Update user guides for actual changes;
do not claim a user configuration format is available.

Completion requires all F0 inventory rows to resolve to registered operations,
native text/paste handling, or documented input adapters; supported operations
must remain remappable. An extension-point test registers, invokes and disposes
a synthetic action through the same validation path. Rust-provider override and
unbind tests demonstrate future configuration capability without selecting a
serialization format. Leave format choice, script runtime and action sequences
as explicit subsequent work.
