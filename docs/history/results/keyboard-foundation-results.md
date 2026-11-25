---
kind: results
status: historical
---

# Keyboard foundation integration record

**F0–F5 is accepted locally on macOS arm64.** The integrated implementation
is committed and pushed as `0d3a347`. The final committed source passed 574
frontend tests and all 57 registered native PTY cases. Workspace, focused contract,
Clippy, formatting, vendor reproduction and disposable-server checks also passed,
with their exact source/checkpoint distinctions recorded below. Independent review
closed its findings with no remaining source blocker.

The [validation manifest](../baselines/2026-11-25-keyboard-foundation.json) preserves
source/binary identities and typed terminal outcomes. The
[maintained inventory](../../planning/keyboard-foundation-inventory.md) owns the
surface dispositions, canonical contracts and KF01–KF23 findings. The
[authoritative plan](../../planning/keyboard-foundation.md) remains the scope
reference; configuration syntax and the other deferred work are separate scopes.

## Source and binary identity

| Item | Final value |
| --- | --- |
| Reviewed planning base | `0e4c245` |
| Inventory/contracts checkpoint | `90575e9` |
| Initial focused core checkpoint | `de5239c` |
| Final integrated source revision / worktree identity | `0d3a347648b8ff57194e865130cee13dfa874274`; clean worktree when application built |
| Built application path and SHA-256 | `target/debug/ode`; `74d57f664450b32b09982c01d40c89f4ad8543a00157f93451f84db35972b2cd` |
| Validation date / host platform / toolchain | 2026-11-25; macOS arm64; Rust 1.96.1; rustfmt nightly-2026-11-20 |
| Main commits and push outcomes | `90575e9`, `de5239c`, `0d3a347` pushed successfully to `origin/main`; final evidence is committed separately after acceptance |

The earlier 18-test focused result at `de5239c` is retained in the inventory as
historical evidence. It predates union dispatch, later target/App identity
hardening and full surface integration; it is not the final acceptance count.

## Delivered implementation

| Slice | Integrated implementation | Final acceptance |
| --- | --- | --- |
| F0 | Exhaustive baseline owner/native-default ledger, finite selectors and explicit dispatch/lifetime/removal policies | Accepted: complete residual source and independent ownership audit |
| F1 | Named actions, typed argument validation, live availability, contextual Rust providers, coherent prepared generations, one OpenTUI sequence engine, extension lifetime | Accepted: 41 focused contracts; current frontend and native coverage |
| F2 | Message/menu/palette invocation, identity/revision checks, composer editing/send/newline, completion | Accepted: actual-client, frontend and native scenarios |
| F3 | Sidebar/rail, Room/Space picker query/results, finder/source return, dialogs, details/readers/reactions, Help, control activation and focus | Accepted: wide/narrow, fresh/reopened actual-widget and native cases |
| F4 | Login/accounts/unlock/recovery, isolated secret operations, image/gallery/video and app defaults | Accepted: login/secret and all registered account/media native cases |
| F5 | Effective Help/palette/hints, captured discovery origin, live unavailable reasons, inspector, residual source classification and guide updates | Accepted: effective discovery, residual audit and independent review closed |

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
| Final committed-source frontend suite | `cargo test --locked --bin ode frontend:: -- --test-threads=1`; `target/keyboard-sprint-frontend-final.log` | 574 passed, zero failures, on clean `0d3a347`; covers all final media/controller deltas |
| Final captured-origin delta | `cargo test --locked --bin ode captured_ -- --test-threads=1`; `cargo test --locked --bin ode media_discovery_rejects_replaced_dialog_and_session_origins -- --test-threads=1` | Passed 6 captured-origin tests and 1 media discovery test, including same-dialog image/video replacement |
| Login/controller delta | `cargo test --locked --bin ode frontend::login -- --test-threads=1`; `target/keyboard-sprint-login.log` | Passed 41 tests, including rebuilt-controller capture and direct invocation |
| Authenticated client/controller delta | `cargo test --locked --bin ode frontend::ui::keyboard_client::tests -- --test-threads=1`; `target/keyboard-sprint-client-final.log` | Passed 6 actual-client cases, including rebuilt-scene capture/direct origins, Help media identity, typed arguments, overrides/unbinds and stale message targets |
| Pinned formatting | `cargo +nightly-2026-11-20 fmt --all -- --check` | Passed |
| Strict workspace Clippy | `cargo clippy --workspace --all-targets --locked -- -D warnings` | Passed after final controller and media changes |
| Fresh application build | `cargo build --locked --bin ode`; `target/keyboard-sprint-build.log` | Passed from clean `0d3a347` |
| Native terminal inventory | `cargo run -p ode-test-driver --locked -- terminal --binary "$PWD/target/debug/ode" --artifacts "$PWD/target/keyboard-sprint-terminal"` | All 57 exact registered cases passed; driver exit 0; per-case typed results and sanitized captures retained |
| Disposable Matrix integration | `cargo run -p ode-test-driver --locked -- tuwunel --artifacts "$PWD/target/keyboard-sprint-tuwunel"` | Passed exact real-server scenario; cleanup verified; `tests.json` and sanitized artifacts retained |
| Vendored focus transition | `CARGO_TARGET_DIR="$PWD/target" cargo test --manifest-path vendor/opentui/packages/rust/Cargo.toml --locked -p opentui --test widgets focus_generation_tracks_transitions_before_deferred_notifications -- --exact --test-threads=1` | Passed 1 actual-widget test against pinned native library |
| Vendored patch reproduction | `cargo run -p ode-test-driver --locked --bin verify-opentui-patch -- --source "$PWD/target/keyboard-sprint-opentui-source.git"` | Passed exact sparse-tree reproduction from pinned upstream source; reviewed Rust-only allowlist updated |
| Test-driver safety and verifier tests | `cargo test -p ode-test-driver --locked` | Passed 38 tests; 2 opt-in lifecycle tests ignored |
| Residual shortcut search / documentation links / diff | `rg -n '(key\|event)\.matches\(\|KeyCode::\|set_keymap\|on_key' src/frontend --glob '*.rs'`; maintained R/N/A audit; relative Markdown-link check; `git diff --check` | Complete classification; no shortcut bypass; zero broken links in checked changed documents; diff clean |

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
| Disabled-command filtering / selected unavailability | Invocation entries remain reachable; live registry reports consumed failure (KF16) | Reviewed; covered by passing focused/frontend/native checks |
| Cross-adapter priority and branching sequences | Single composed OpenTUI engine; no key simulation or prefix replay (KF15) | Reviewed; covered by passing focused/frontend/native checks |
| Focus/session/App identity | Synchronous focus transitions and distinct App lifetime identity (KF19/KF18) | Reviewed; covered by passing focused/frontend/native checks |
| Specific action adapter ownership | Deepest semantic implementation owns selected invocation; coarse availability cannot mask its failure (KF20) | Reviewed; covered by passing focused/frontend/native checks |
| Complete initial/replacement generations | Eager canonical catalogue plus prepared all-surface validation before commit | Reviewed; covered by passing focused/frontend/native checks |
| Native defaults and lifecycle | Imported maps are cleared; late-created controls inherit active providers | Reviewed; covered by passing focused/frontend/native checks |
| Origin discovery and stale targets | Captured descriptors/current generation, actual registry availability, live target/session/revision checks | Reviewed; covered by passing focused/frontend/native checks |
| Fine-grained contexts and input boundaries | Explicit query/results/body selectors and eligibility facts prevent editor/secret leaks | Reviewed; covered by passing focused/frontend/native checks |
| Residual source paths and documentation | Every baseline ledger group has a current registered/native-text/adapter disposition | Reviewed; covered by passing focused/frontend/native checks |

The earlier frontend checkpoint passed 561 tests before final review hardening.
A preceding workspace attempt reported 992 passed and five frontend failures:
palette empty-query curation, an outdated reader-filter Help expectation, and
reader modal/wide focus ownership. These were corrected before the successful
1,128-test workspace run. The final media/controller delta came later and passed
the complete 574-test frontend run at clean `0d3a347`, focused actual-client tests,
strict Clippy and all 57 native cases. The backend source did not change.

Independent review found a P1 late-registration rollback failure and a P2 captured
media lifetime gap; the account lane also confirmed stale login/controller
origins. Staged admission now preserves maps, discovery and pending chords on
failure (KF22). Login, media and authenticated controller origins validate their
actual lifetime rather than retarget replacements (KF23). The reviewer re-read
the final source and closed these findings. Plain Escape chord continuations fail
validation because Escape is reserved for pending-chord cancellation (KF21).
No review finding remains open.

## Platform limits and remaining scope

Acceptance ran on macOS arm64 with the pinned native library. Linux and Windows
runtime checks were not executed in this sprint; this record does not claim them.
Hardware layouts and terminal capabilities beyond the recorded legacy/enhanced
PTY fixtures remain unverified. Native desktop credential-service integration was
not revalidated; keyboard account scenarios use isolated synthetic providers.

No F0–F5 work remains. Configuration-format selection, script runtimes,
multi-action sequences/macros and hot reload/file watching remain explicitly
deferred product work. No user configuration syntax is advertised by this change.
