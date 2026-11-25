---
kind: results
status: active
---

# Keyboard foundation integration record

**Acceptance is pending.** This record is a working evidence sheet for the
[authoritative F0–F5 plan](../../planning/keyboard-foundation.md). Implementation
is present in the sprint worktree; no final suite, native PTY, integration or
platform success is implied by the empty evidence fields below. The
[maintained inventory](../../planning/keyboard-foundation-inventory.md) owns the
surface dispositions, canonical contracts, adapter boundaries and KF findings.

## Source and binary identity

| Item | Final value |
| --- | --- |
| Reviewed planning base | `0e4c245` |
| Inventory/contracts checkpoint | `90575e9` |
| Initial focused core checkpoint | `de5239c` |
| Final integrated source revision / worktree identity | Pending root integration record |
| Built application path and SHA-256 | Pending root integration record |
| Validation date / host platform / toolchain | 2026-11-25; macOS arm64; Rust 1.96.1; rustfmt nightly-2026-11-20 |
| Main commits and push outcomes | Pending root integration record |

The earlier 18-test focused result at `de5239c` is retained in the inventory as
historical evidence. It predates union dispatch, later target/App identity
hardening and full surface integration; it is not the final acceptance count.

## Delivered implementation under validation

| Slice | Integrated implementation | Final acceptance |
| --- | --- | --- |
| F0 | Exhaustive baseline owner/native-default ledger, finite selectors and explicit dispatch/lifetime/removal policies | Pending final source audit |
| F1 | Named actions, typed argument validation, live availability, contextual Rust providers, coherent prepared generations, one OpenTUI sequence engine, extension lifetime | Expanded keyboard contracts: 41 passed; final workspace/native evidence pending |
| F2 | Message/menu/palette invocation, identity/revision checks, composer editing/send/newline, completion | Pending focused and native acceptance |
| F3 | Sidebar/rail, Room/Space picker query/results, finder/source return, dialogs, details/readers/reactions, Help, control activation and focus | Pending wide/narrow/fresh/reopened acceptance |
| F4 | Login/accounts/unlock/recovery, isolated secret operations, image/gallery/video and app defaults | Pending account/secret/media native acceptance |
| F5 | Effective Help/palette/hints, captured discovery origin, live unavailable reasons, inspector, residual source classification and guide updates | Pending independent review and final acceptance |

The foundation uses vendored `opentui::keymap` and Rust-supplied defaults. User
configuration syntax remains undecided. Script runtimes, macros/multi-action
sequences, file watching and hot reload are deferred.

## Behavior and compatibility decisions

- Context/condition mismatch skips selection. A selected unavailable action
  consumes the event and reports the live reason; it does not expose another
  binding or native insertion. Ordinary movement boundaries stay quiet.
- One composed union selects keys and branching chords across native adapters.
  Availability remains separate from OpenTUI command enablement.
- Semantic context identity, focused control transitions, logical session,
  entity revision and native App lifetime are separate descriptors. They prevent
  stale chords and captured invocations from crossing interaction lifetimes.
- Help and palette keep their originating descriptors/targets while their query
  fields use live focus. Removed or changed targets are unavailable rather than
  retargeted to a new selection.
- Native operation defaults are imported into registered bindings; installed
  fallback maps are cleared. Ordinary text/paste remains native. Secret values
  never enter invocation metadata, snapshots or diagnostics.
- Existing pane/editor legacy aliases and local Help scrolling remain explicit.
  The editable reader-filter footer now shows executable `F1 Help` instead of
  the misleading `? Help` hint; `?` remains literal in that filter.
- Physical layouts/enhanced events use terminal-reported metadata and the
  vendored base-layout policy. Identical legacy terminal events remain
  indistinguishable; the foundation does not invent separate aliases.

## Verification commands and outcomes

All Cargo/native builds are serialized. Terminal cases use the bounded Rust
driver with fresh HOME/XDG paths, synthetic credentials and owned cleanup. No
personal account/profile or desktop credential store is a fixture.

| Check | Command / exact evidence | Final outcome |
| --- | --- | --- |
| Focused core, activation and actual-widget contracts | `cargo test --locked --bin ode frontend::keyboard -- --test-threads=1`; `target/keyboard-sprint-foundation.log` | 41 passed, including late-registration rollback, retained pending chords, initial-map rejection and direct native lifetimes |
| Full workspace unit/doc tests | `cargo test --workspace --locked -- --test-threads=1`; `target/keyboard-sprint-workspace.log` | Passed 1,128 tests across 51 target/doc-test groups; 81 intentional ignored scenarios. Main application: 1,007 passed, 6 ignored. Final captured-origin delta checked separately below |
| Final captured-origin delta | `cargo test --locked --bin ode captured_ -- --test-threads=1`; `cargo test --locked --bin ode media_discovery_rejects_replaced_dialog_and_session_origins -- --test-threads=1` | Passed 6 captured-origin tests and 1 media discovery test, including same-dialog image/video replacement |
| Login/controller delta | `cargo test --locked --bin ode frontend::login -- --test-threads=1`; `target/keyboard-sprint-login.log` | Passed 41 tests, including rebuilt-controller capture and direct invocation |
| Authenticated client/controller delta | `cargo test --locked --bin ode frontend::ui::keyboard_client::tests -- --test-threads=1`; `target/keyboard-sprint-client-final.log` | Passed 6 actual-client cases, including rebuilt-scene capture/direct origins, Help media identity, typed arguments, overrides/unbinds and stale message targets |
| Pinned formatting | `cargo +nightly-2026-11-20 fmt --all -- --check` | Passed |
| Strict workspace Clippy | `cargo clippy --workspace --all-targets --locked -- -D warnings` | Passed after final controller and media changes |
| Fresh application build | `cargo build --locked --bin ode` | Pending |
| Native terminal inventory | `cargo run -p ode-test-driver --locked -- terminal --binary "$PWD/target/debug/ode" --artifacts <absolute-results-path>` | Pending |
| Disposable Matrix integration | `cargo run -p ode-test-driver --locked -- tuwunel --artifacts "$PWD/target/keyboard-sprint-tuwunel"` | Passed exact real-server scenario; cleanup verified; `tests.json` and sanitized artifacts retained |
| Vendored focus transition | `CARGO_TARGET_DIR="$PWD/target" cargo test --manifest-path vendor/opentui/packages/rust/Cargo.toml --locked -p opentui --test widgets focus_generation_tracks_transitions_before_deferred_notifications -- --exact --test-threads=1` | Passed 1 actual-widget test against pinned native library |
| Vendored patch reproduction | `cargo run -p ode-test-driver --locked --bin verify-opentui-patch -- --source "$PWD/target/keyboard-sprint-opentui-source.git"` | Passed exact sparse-tree reproduction from pinned upstream source; reviewed Rust-only allowlist updated |
| Test-driver safety and verifier tests | `cargo test -p ode-test-driver --locked` | Passed 38 tests; 2 opt-in lifecycle tests ignored |
| Residual shortcut search / documentation links / diff | Exact final revision and search/link/diff commands recorded by root | Pending |

The new registered native case is
`widget_client/demo_foundation_chords_and_help_origins_preserve_native_input_and_the_draft`.
It covers timeout/mismatch/cancellation, focus reset, enhanced event kinds,
successful `gg`, unavailable Edit, and captured Help origins for message,
composer and fresh/reopened Room picker query/results at wide/narrow widths.
Existing registered completion, form/account, media and terminal-state cases
supply neighboring native input/lifecycle coverage. The precise mapping is in
[widget coverage](../../../tests/terminal-harness/widget-coverage.md).

## Review findings and resolution

| Review area | Implementation disposition | Final reviewer/check outcome |
| --- | --- | --- |
| Disabled-command filtering / selected unavailability | Invocation entries remain reachable; live registry reports consumed failure (KF16) | Pending |
| Cross-adapter priority and branching sequences | Single composed OpenTUI engine; no key simulation or prefix replay (KF15) | Pending |
| Focus/session/App identity | Synchronous focus transitions and distinct App lifetime identity (KF19/KF18) | Pending |
| Specific action adapter ownership | Deepest semantic implementation owns selected invocation; coarse availability cannot mask its failure (KF20) | Pending |
| Complete initial/replacement generations | Eager canonical catalogue plus prepared all-surface validation before commit | Pending |
| Native defaults and lifecycle | Imported maps are cleared; late-created controls inherit active providers | Pending |
| Origin discovery and stale targets | Captured descriptors/current generation, actual registry availability, live target/session/revision checks | Pending |
| Fine-grained contexts and input boundaries | Explicit query/results/body selectors and eligibility facts prevent editor/secret leaks | Pending |
| Residual source paths and documentation | Every baseline ledger group has a current registered/native-text/adapter disposition | Pending |

The integrated frontend checkpoint passed 561 tests with no failures before final
review hardening. A preceding full-workspace attempt reported 992 passed and five
frontend failures: palette empty-query curation, an outdated editable-filter Help
expectation, and reader-modal/wide focus ownership. Those were corrected, and all
five pass in the later frontend run. The later full-workspace run passed after staged-admission and login-lifetime
hardening. The final same-dialog media tests and Help identity comparison were
added after that executable compiled and are checked separately.

Independent review additionally found late-registration generation rollback and
captured login/media lifetime gaps. Staged admission and login lifetime pass workspace regressions. The independent
reviewer re-read the final guarded source and closed both findings with no new
blocker; final media/native runtime acceptance is recorded below. Plain Escape chord continuations now fail validation because
Escape is reserved for pending-chord cancellation. Root will replace pending
outcomes with concrete evidence and name any unresolved findings. A source-level resolution alone is
not a passing review or runtime acceptance result.

## Platform limits and remaining scope

Final host/platform results and any unavailable external prerequisites remain to
be recorded. macOS results cannot establish native Windows behavior; Linux and
Windows checks must be identified separately. Hardware keyboard layout and
terminal capabilities beyond exercised fixtures remain explicit limits.

A final acceptance decision is pending the evidence above. Subsequent product
work remains configuration-format selection, script runtimes, multi-action
sequences and hot reload; these were deliberately outside F0–F5.
