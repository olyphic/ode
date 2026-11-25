---
kind: plan
status: active
baseline_revision: d14c7c9
---

# Keyboard navigation and action discovery

The [configurable keyboard foundation](keyboard-foundation.md) now owns general
keymap architecture, context composition, generated effective-binding Help and
the migration of all keyboard surfaces. This document preserves the prior pass
and remaining navigation feature proposals; configuration syntax is still undecided.

The [keyboard and interaction audit](../history/audits/keyboard-interactions-audit.md)
is the complete source inventory at `d14c7c9`: all shared command definitions,
local keys, native editor defaults, unbound interaction families and findings
K01–K20. This plan separates existing behavior from proposed changes. Nothing
below is delivered merely because a key is listed here.

## First implementation pass

The current pass delivers the core navigation experiment; later proposals below
remain separately scoped. The implementation checkpoint passes 1,072 workspace
tests, including 514 frontend tests, with zero failures and 80 intentionally
ignored tests. All 56 registered native scenarios have passing evidence: the
full sweep passed 55, and the one onboarding fixture failure passed after an
explicit control-readiness wait. Exact runs, corrections and release identity
are recorded in the [implementation results](../history/results/keyboard-navigation-results.md).

| Area | Delivered in this pass | Remaining |
| --- | --- | --- |
| Discovery/lifecycle | Explicit Ctrl+Q quit; Ctrl+C selection copy, no Ctrl+C quit or Ctrl+Z suspension; ordinary-field Ctrl+Z/Shift+Ctrl+Z undo/redo; themed login F1 Help; media Help rows; room alias visible; stale parent-Space Help corrected; per-entry native picker keymap reset with j/k navigation | Fully generated effective-binding Help and context-specific availability indicators |
| Pane focus | Directional Ctrl+H/J/K/L; remembered chat/message focus; edge and hidden-pane no-op; modal containment; legacy linefeed editing retained | Optional Ctrl+W chords and user configuration |
| Motions | gg/G and Ctrl+U/D for focused lists/bodies; context j/k one row; explicit full-page PageUp/Down; editor ownership retained | Latest/history prefix commands such as gl or paired history keys |
| Message actions | Shared Reply/Thread/Edit/Copy/Download/OpenLink IDs, live availability, stable palette invocation targets; t thread, F2 edit; multi-link picker with changed-target rejection | Shared IDs for local technical/expansion controls; optional media aliases |
| Search | Message `/`; n/N outside editors; F3/Shift+F3 in search; preview-only cycling, Enter commits | Unified reference/thread/panel Back, forward history, picker replacement policy |
| Profile | Existing i inspect and Ctrl+Space focus-toggle retained | i/K decision, completion mapping, broader editor profile |

The pass also fixes deferred message-focus notifications: a superseded focus gain
must not reselect its old card. A regression reproduced 16,384 redundant gain
notifications from two focus requests before the guard, and now limits that
sequence to the two original notifications. Palette activation resolves the live
query at Enter, rather than trusting a previously rendered default command.

The initial audit's K05 classification was corrected during implementation:
native PageUp/PageDown actions are half-page operations. Ctrl+U/D in panels was
already half-page; the actual fix makes PageUp/Down full-page explicitly. The
[audit correction](../history/audits/keyboard-interactions-audit.md#implementation-follow-up-correction)
preserves the original claim and explains the evidence that supersedes it.

## Direction

Use VS Code conventions for finding destinations, command discovery and broad
layout controls. Use Neovim-style motions inside focused lists, messages and
read-only panels. Keep typing ordinary text; this is not a Vim editor emulation.
Keep the UI quiet: concise contextual Help, searchable actions, visible focus,
and a keyboard path for every implemented pointer action. Rare actions can stay
in menus/commands without a dedicated shortcut.

Keep working on `main`; use isolated worktree branches only for slices intended
for implementation, review and reintegration. Define dispatch/focus contracts
first; do not run parallel edits against the same central keyboard handler.

## Verified editor conventions

These are reference behaviors, not instructions to copy all bindings into ode.
VS Code's macOS sheet uses Command for many commands where its Windows/Linux
style uses Control. Ode's current Control choices are intentional terminal
bindings. Host Command shortcuts may never reach the application.

| Intent | VS Code reference | Neovim built-in reference | Implication for ode |
| --- | --- | --- | --- |
| Command discovery | Ctrl+Shift+P or F1 | `:` command line / `:help` | Keep Ctrl+Shift+P; F1 stays ode Help, an explicit difference |
| Destination picker | Ctrl+P Quick Open | No built-in IDE-style file picker | Room picker is our Quick Open analogue; Space picker need not get another key immediately |
| Pane focus | Ctrl+1/2/3 editor groups | Ctrl+W then h/j/k/l | Directional Ctrl+H/J/K/L is our convenience mapping, not a Neovim default |
| Sidebar visibility | Ctrl+B | Window commands, not a sidebar default | Keep current Ctrl+B; do not also promise Vim Ctrl+B page-back |
| Bottom panel / split | Ctrl+J toggles panel; Ctrl+\ splits | Ctrl+W window commands | Our directional Ctrl+J and context-toggle bindings differ; label them honestly |
| Search | Ctrl+F; F3/Shift+F3 next/previous | `/`, `?`, `n/N` | Keep Ctrl+F; add `/` and `n/N` only outside text fields; keep `?` Help as a deliberate difference |
| Larger search scope | Ctrl+Shift+F across files | Configurable/plugin workflow | Reserve for a real larger search scope; current message search is loaded/local only |
| Back / forward | Alt+Left/Right | Ctrl+O / Ctrl+I jump list | Prefer semantic Alt+Left first; Ctrl+O is already Attach, Ctrl+I can be Tab |
| Follow / inspect reference | F12 definition; Alt+F12 peek | Tag/declaration motions, not Matrix replies | F12/Alt+F12 could be optional aliases; they are analogies, not exact operations |
| List/content motions | Arrows, Home/End, pages | h/j/k/l, gg/G, Ctrl+U/D | Normalize local motions and half pages across ode surfaces |
| Edit existing entity | F2 rename | Editing operators/insert mode | F2 edit-own-message is a reasonable adaptation, with eligibility checks |
| Keyboard settings | Ctrl+K Ctrl+S | `:map` / help | Don't steal Ctrl+K as a chord prefix while using it for pane focus; use F1/commands first |

Sources: [VS Code Windows shortcut reference](https://code.visualstudio.com/shortcuts/keyboard-shortcuts-windows.pdf),
[macOS reference](https://code.visualstudio.com/shortcuts/keyboard-shortcuts-macos.pdf),
[VS Code panel/navigation tips](https://code.visualstudio.com/docs/editing/getting-started/tips-and-tricks#toggle-panel),
[Neovim windows](https://neovim.io/doc/user/windows/),
[scrolling](https://neovim.io/doc/user/scroll/),
[search](https://neovim.io/doc/user/pattern/),
[jump list](https://neovim.io/doc/user/motion/#jumplist).
These sources were checked on 2026-11-24. Telescope, leader menus and direct
Ctrl+H/J/K/L are configured/plugin patterns, not a universal Neovim default.

VS Code's useful architectural precedent is **contextual availability**, not
just its physical keys: bindings have conditions, and command IDs can be invoked
independently. Ode can adopt that principle without a scripting runtime or
copying an editor's every action. See [VS Code keybinding contexts](https://code.visualstudio.com/docs/configure/keybindings#when-clause-contexts).

## Proposed mapping policy

### Keep the established discovery keys

- Ctrl+Shift+P commands; Ctrl+P rooms; Ctrl+R room alias during transition.
- Ctrl+F conversation search; Ctrl+B sidebar; F1 / non-editor `?` Help.
- Ctrl+O Attach; Shift+F10/Menu/Enter on a message opens its actions.
- Enter/Space activate focused controls; Tab/Shift+Tab traverse controls.
- Existing confirmation for logout, removal, verification and recovery remains
  an action flow. Failed-send cancellation keeps its existing scoped action.

### Make pane navigation directional

Preferred baseline: unshifted Ctrl+H/J/K/L for left/down/up/right. Shift remains
available for less frequent operations. Keep named focus commands in the palette;
changing the shortcut must not erase the ability to directly “Focus messages.”

Proposed geometry, with remembered message/control focus:

| Origin | Left / Ctrl+H | Down / Ctrl+J | Up / Ctrl+K | Right / Ctrl+L |
| --- | --- | --- | --- | --- |
| Sidebar / rail | Stay at outer edge | Stay in pane | Stay in pane | Restore last chat region |
| Message timeline | Room list | Composer | Stay at top pane | Existing context panel |
| Composer | Room list | Stay at bottom pane | Last selected/visible message | Existing context panel |
| Context panel | Restore invoking chat region | Stay in pane | Stay in pane | Stay at outer edge |
| Modal / input overlay | Modal owns focus | Modal owns focus | Modal owns focus | Modal owns focus |

Pane motion should not switch rooms, clear drafts, scroll to latest, open a
closed sidebar/panel, or cycle at an outer edge. Explicit show/hide commands do
that work. Hidden destinations are skipped/no-op; compact modal context uses
Back/Escape rather than pretending to be an adjacent wide pane.

**Tradeoff to settle during the slice:** direct Ctrl+K currently steals native
kill-to-line-end from the composer. Accepting directional Ctrl keys everywhere
means reserving those keys for app navigation, with alternate editing bindings;
it cannot simultaneously preserve every native editor meaning. Preserve actual
Backspace and Enter when legacy byte aliases are indistinguishable. Remove the
linefeed-to-compose alias if it prevents the intended editor behavior.

A Ctrl+W then h/j/k/l fallback can be offered outside text fields. Do not install
it globally: Ctrl+W currently deletes the previous word in the composer. A chord
needs timeout/cancellation, visible discovery and ordinary typing protection.
There is no need to build a general chord engine just to ship directional focus.

### Normalize local navigation and search

| Intent | Proposed keys | Scope / condition |
| --- | --- | --- |
| Previous/next item | k/j and Up/Down | Focused list/message/result, not query input |
| First/last loaded item | gg/G; Home/End where appropriate | Lists and read-only bodies; sequence reset on focus/state change |
| Half-page | Ctrl+U/D | Lists/messages/read-only bodies; preserve editor delete behavior in text fields; Help's input-scroll exception must be explicit |
| Full-page | PageUp/PageDown | Focused scrollable surface |
| Search current surface | `/` plus existing Ctrl+F for conversation | Message/list body; typed slash remains text inside editors |
| Next/previous match | n/N; F3/Shift+F3 aliases | With an active finder query; preview selection is separate from committing jump with Enter |
| Logical Back | Alt+Left, existing local b where appropriate | Validated source/parent; search, inspector, thread and reply should share semantics |
| Logical Forward | Alt+Right | Only after actual forward navigation/history exists; no placeholder binding |
| Return to live conversation | Proposed `gl` while messages focused | Distinct from G = last loaded; named action remains available everywhere appropriate |
| Earlier/newer history | Keep p initially; consider paired `[m` / `]m` | Ode-specific proposal, not editor defaults; manual paging vs loading must remain clear |

Ctrl+U/D and gg/G should behave predictably in pickers when their result list is
focused. Typing into picker inputs continues to edit a query; do not implement
j/k as global picker capture or steal Ctrl+U from ordinary query editing.

### Message actions and discovery

Promote Reply, Thread, Edit, Copy, Download and OpenLink into shared stable action
metadata, retaining exact message/revision/permission validation. Local keys,
More, palette and buttons should invoke the same semantic action. Parameterized
link/attachment selection needs a picker, not a room-size global key list.

| Intent | Recommendation | Why / caveat |
| --- | --- | --- |
| Reply, react, copy | Keep r/e/y for now | Established chat mnemonics; y matches yank intent, e differs from Vim word motion |
| Open thread | Add t on eligible message | Frequent chat action, no honest one-to-one editor equivalent |
| Edit own message | Add F2 on eligible own message | Avoid collisions with e = react; More remains fallback |
| Inspect vs compose | Review i → composer, K → inspect as a breaking follow-up | Current i means inspect; a Neovim user expects entering editing. This cannot be solved with aliases sharing i in the same context |
| Follow original | Keep o initially; optional F12 analogue later | Do not mistake reply navigation for a complete editor jump list |
| Open message links | Add named picker command listing every visible link | Keyboard parity for second/later links; More can choose it; no need to overload o |
| Open selected media | Keep commands/menu first; optional Enter on explicit media control | Avoid changing message Enter = actions without a clear contract |
| Download, spoilers, technical details, event ID | Searchable actions and focusable controls first | No dedicated shortcut needed for every rare operation |
| Favorites, members, Space switcher | Commands first; evaluate Ctrl+Shift+O for Spaces after usage review | More global bindings are not automatically an improvement |

No keyboard shortcut can supply server-history search, a forward stack, a
keyboard text-selection mode, or unsupported gallery actions before the feature
exists. Treat those as separate capabilities, not unbound existing commands.

## Implementation slices and acceptance

| Slice | Scope | Exit criteria |
| --- | --- | --- |
| K0 — discovery accuracy | Audit K01/K08/K09/K10/K17; explicit lifecycle policy, correct Help, aliases, fresh per-surface picker keymaps | Search Help agrees with actual dispatch; media/login have a help route; More → reopened picker has stable motions; chosen Ctrl+C/Z behavior is explicit |
| K1 — pane focus | K02/K03; directional semantic actions and remembered origins; legacy key handling | Wide/compact/hidden panes, composer, right-panel children and overlays obey geometry without modifying drafts or view; normal Enter/Backspace work |
| K2 — local motion | K05/K06/K07; half vs full page, gg/G, focused-surface ownership | Same amount/meaning in timeline, Help, people, inspector and result lists; text editing remains local; sequence state resets correctly |
| K3 — action parity | K11; six shared message action IDs; contextual t/F2; link selection; local inspector metadata | Commands/More/keys share availability and stable targets; later link reachable; no wrong-message action after live updates |
| K4 — search and Back | K12/K13/K15; slash, n/N/F3, source/parent Back; explicit picker replacement policy | Preview vs jump preserved; query/draft/source restored; stale scope/target rejected; no fake forward action |
| K5 — profile refinement | K04/K16/K18/K19/K20; review i/K, completion focus-toggle, editor shortcuts; optional configuration later | Agreed scope map, discoverable conflicts and migration notes; no blanket letter capture, no accidental send or destructive command |

The first pass implements the core K0–K3 behavior and search cycling from K4;
the delivered/remaining table above is authoritative for partial slices. Scope
remaining K3/K4 behavior and K5 separately. Isolated worktrees can be used once
a slice’s action/dispatch contract is frozen; reintegrate after implementation
and review. Serialize native builds and release verification and clean owned
worktrees/probes after reintegration. The audit does not authorize every
proposed mapping automatically.

For each slice, use targeted actual-widget dispatch tests and a small native PTY
scenario covering drafts, focus, selection, modal capture and raw terminal input.
Include fresh/reopened surfaces, live target changes, narrow/wide layouts,
completion and secret fields. Test actual legacy bytes as well as CSI-u / enhanced
modifiers; don't only construct idealized KeyEvents. Run required formatting and
Clippy, update Help/guides/fixtures together, then build the normal release.

Do not repeat unrelated full suites for a documentation-only change. A full
acceptance run belongs at a coherent implementation checkpoint; this audit is
source evidence, not a new runtime acceptance manifest.
