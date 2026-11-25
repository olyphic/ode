---
kind: results
status: historical
source_revision: 3874f383313c196bfb80e0447473205f3961958d
validated_on: 2026-11-24
---

# Keyboard navigation first pass

Implementation `3874f38` refines keyboard navigation and shared message actions.
The [active plan](../../planning/keyboard-navigation.md) distinguishes delivered
behavior from the remaining proposals; the
[original audit](../audits/keyboard-interactions-audit.md) retains the baseline
inventory and its explicit PageUp/PageDown correction.

## Delivered behavior

- Ctrl+Shift+P opens commands; Ctrl+P and Ctrl+R open rooms. Both room aliases
  appear in Help. Named focus commands remain searchable independently of keys.
- Ctrl+H/J/K/L moves left/down/up/right between visible panes, remembers chat
  focus, and stays at edges. Pane motion does not open hidden panes or change
  rooms. Dialogs contain their own focus. Legacy Backspace and linefeed keep
  editing behavior when the terminal cannot distinguish modified keys.
- Focused lists and read-only bodies support gg/G and Ctrl+U/D half pages;
  PageUp/PageDown explicitly scroll full pages. Ordinary inputs retain typing
  and editing ownership. Help's input-scroll exception remains documented.
- Reply, Thread, Edit, Copy, Download and OpenLink have shared semantic action
  IDs and contextual availability. Local t opens an eligible thread; F2 edits
  an eligible own message. Multiple visible web links open a selection list;
  stale or changed targets are rejected before launching a link.
- Message `/` opens search. n/N outside editors and F3/Shift+F3 cycle active
  results as previews; Enter commits a jump. Compact search can reopen results
  after a committed jump. Search remains limited to loaded messages.
- Ctrl+C copies selection instead of quitting. Ctrl+Q quits. Ctrl+Z and
  Ctrl+Shift+Z undo/redo ordinary input fields instead of suspending the app.
  Login F1 opens themed Help; secret fields retain their masked-input policy.

## Corrections found during acceptance

Two full native sweeps initially reported 53/56 and 52/56 passing scenarios.
Those failures are retained in local run artifacts. Investigation identified a
real deferred-focus race: restoring a picker invoker and immediately focusing a
new message could later process an obsolete focus-gain callback. That callback
reselected the old message and produced a focus loop. The regression reproduced
16,384 gain notifications from two focus requests; the guard now permits only
the two original notifications and retains the final message target.

Palette activation also resolves the live query at Enter, avoiding activation of
an earlier rendered default when query input and submission arrive together.
Native fixture helpers now wait for a matching result row, settle bare Escape
before the next escape-prefixed chord, and use named focus commands when a test
intends a destination rather than a direction. Dedicated keyboard scenarios
still exercise raw terminal keys. All four previously failing scenarios passed
on the guarded implementation before the final full acceptance sweep.

The original audit inferred page distance from native action names. Inspecting
the implementation showed native PageUp/PageDown meant half pages. This pass
keeps Ctrl+U/D as half pages and explicitly implements full PageUp/PageDown.

## Remaining work

This is a first pass, not closure of every audit finding. Remaining work includes
a unified Back/forward policy, generated effective-binding Help, latest/history
prefix commands, shared action IDs for local technical and expansion controls,
and decisions about i/K, completion, optional chords and configurable mappings.
No Lua runtime or general Vim editing mode was introduced.

## Validation

At application source `3874f38`:

| Check | Result | Local artifact |
| --- | --- | --- |
| `cargo test --locked --workspace` | 1,072 passed, zero failed, 80 ignored; includes 514 frontend passes | `target/keyboard-pass-accepted-workspace.log` |
| Strict workspace/all-target Clippy | Passed | `target/keyboard-pass-accepted-clippy.log` |
| Pinned nightly formatting check | Passed | `target/keyboard-pass-accepted-format.log` |
| Fresh debug build | Passed; reports `ode 0.14.0-alpha.1 (3874f38)` | `target/keyboard-pass-accepted-debug.log` |
| Complete 56-case native sweep | 55 passed, one fixture-readiness failure | `target/keyboard-pass-accepted-native-results/` |
| Onboarding after fixture correction | Passed | `target/keyboard-pass-onboarding-native-results/` |
| Formatting and strict Clippy after fixture correction | Passed | `target/keyboard-pass-final-{format,clippy}.log` |

The final sweep's sole failure was onboarding: the fixture saw the demo header
in one PTY read and tried to click a footer control before its output arrived.
Its capture ends midway through the first frame. The corrected fixture waits
for **Sign in / Accounts** before clicking; the dedicated rerun passed. No app
source changed after the full workspace/native checkpoint. This is combined
passing evidence for all 56 cases, not a claim that the full sweep was 56/56.
The earlier failed receipts/fallbacks/gallery scenarios and the new raw-key
navigation/lifecycle scenario all passed in the full final sweep.

Native checks ran on macOS against offline/synthetic Matrix fixtures, with
separate app processes, masked credentials, draft/focus assertions and owned
process cleanup. This does not establish real-server acceptance or results on
Linux/Windows. The 80 ignored workspace tests are not reported as workspace
passes; registered native scenarios are executed separately by the driver.

The normal release build uses the existing project release settings; no full-LTO
experiment, install replacement, profile migration or new worktree is included.
Temporary implementation scripts were removed. Local logs/captures remain
ignored evidence and may be cleaned after this tracked receipt is committed.
The release build passed in 4m 21s (`target/keyboard-pass-release.log`).
`target/release/ode --version` reports `ode 0.14.0-alpha.1 (3874f38)`;
its size is 56,019,280 bytes. The final fixture/docs commit follows that
application revision without changing application source. The binary remains
at `target/release/ode`; the installed executable was not replaced.
