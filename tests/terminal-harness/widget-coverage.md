# Offline widget terminal parity

Run the bounded ignored cases against the prebuilt application:

```sh
ODE_TEST_BINARY="$PWD/target/debug/ode" \
  cargo test -p ode-terminal-harness --locked --test widget_client -- --ignored --test-threads=1
```

The target has ten cases. All use temporary HOME/XDG/config paths. Demo
interactions never authenticate or contact a homeserver; the form case enters only a
synthetic registered password and never submits authentication. The configured-keyboard
case also starts and cleanly exits sign-in without entering credentials. Mouse operations
use actual SGR press/release bytes, including the Continue button's blank upper
padding. Clipboard checks inspect emitted OSC52 while the shared fixture forces
the synthetic remote-session transport, keeping the host clipboard untouched.

The following records current native coverage, including the replacement Space-scope navigation flow. Nested folder disclosure and precise cursor restoration are also covered by frontend widget tests:

| Python checkpoint | Rust case and retained proof |
| --- | --- |
| Unread navigation crosses scopes | `demo_space_scopes_unread_navigation_and_room_pickers_preserve_drafts`: DM body, Design body, and previous DM body appear, with no Space rooms leaked into the DM list. |
| Space switcher, scoped room list, global picker and per-room drafts | Same case: Commands opens Workspace, its two rooms appear without the DM; Ctrl+P finds the outside DM and switches scope; returning to Workspace restores its room/draft across narrow/wide resize. |
| Typing shortcode+Tab/Enter inserts without send | `demo_emoji_and_mention_completion_preserve_literal_context_and_unsent_drafts`: painted popup and expected emoji remain inside the composer. |
| Arrows choose nonfirst emoji and click chooses painted row | Same case: parse2–6 actual visible choices by native cell coordinates, select a distinct nonfirst value and pointer-activate tada. |
| Escape keeps literal draft; typed exact closing colon converts | Same case: popup closes with literal intact; typed thumbsup becomes👍 and leaves no shortcode. |
| Code,URL,time,escaped colon,pasted full text stay literal | Same case: each exact literal remains in composer and no popup is visible above it. |
| Pasted closed shortcode requires explicit completion | Same case: literal thumbsup code remains until a visible choice is accepted with Enter; result remains an unsent composer draft. |
| Mentions still work after emoji completion | Same case: painted Maya Matrix ID, Tab insertion, and no completion-test messages anywhere in the conversation. |
| Pasted PNG shows metadata until confirmation; Escape preserves draft | `demo_attachment_review_requires_confirmation_and_send_button_queues_only_the_message`: actual tiny PNG, MIME, actual32×16 dimensions and99-byte size, filename, Browse control, review remains open, no upload action, Escape preserves draft. |
| EarlyEnter confirms validated attachment without sending draft | Same case: Enter immediately after path paste eventually closes review, produces the offline account-required notice, and leaves the draft in composer, absent from conversation. |
| Composer+Send button queues a demo message | Same case: queue notice, message body in conversation, composer no longer contains sent text. |
| Ctrl+K,y,r,e,Enter actions preserve unsent draft | `demo_message_actions_reactions_search_resize_and_half_pages_preserve_the_draft`: exact selected-body OSC52, reply title/cancel, keyboard reaction dialog/cancel, actions menu/cancel, composer-scoped original draft. |
| React search attaches🎉 to selected message | Same case: actual picker search/Enter, closed picker, chip within two rows after selected body, unsent composer draft retained. |
| Who reacted pairs display name and Matrix ID | Same case: includes-you label, Matrix ID directly below You, Escape removes participant list and preserves draft. |
| Existing reaction chip toggles off only my reaction | Same case: removal notice, chip absent, original message present, composer draft unchanged. |
| Keyboard palette changes appearance | Existing `demo_shortcuts_palette_focus_and_resize_preserve_an_unsent_draft`: actual palette query/activation, appearance status and closed palette, original draft retained. |
| Find previews and explicit jumps preserve the conversation | Message-actions case keeps the actual message visible during a no-match search. `demo_message_search_finds_without_filtering_jumps_and_restores_context` verifies loaded scope, actual target and neighbor in the main timeline, source return, narrow finder and draft retention. |
| Resize preserves conversation | Message-actions and existing shortcuts cases: narrow/wide layouts keep message/draft; wide composer must actually repaint past the former82-column edge. |
| Ctrl+D/Ctrl+U half-page inside selected tall message | Message-actions case:160-line message genuinely submitted and removed from composer, select its start, require first visible line advance by≥5 on Ctrl+D, restore line000 with Ctrl+U. |
| Ctrl+Q restores terminal | Every case uses shared `quit_cleanly` for successful exit, alternate-screen ordering, registered-secret masking and Unix termios. `terminal_state::independent_stdio_flags_and_termios_are_restored_after_demo_and_signin` also retains independent stdin/stdout handles and checks their `O_NONBLOCK` flags after both demo and sign-in exit. |

`login_validation_masks_pasted_password_and_saves_no_credentials` also retains
MatrixID/URL validation, one-transition Continue padding activation (no accidental
empty-password submit), masked paste, Kitty release ignored, Home/Delete and End/legacy Backspace removing exactly two masked graphemes, Ctrl+A/Backspace clear and safe re-paste, Tab/Shift+Tab masking, and unchanged
configuration with no credential profile created.

All six widget cases and the independent-stdio case passed locally on macOS
before the Python demo/form scenarios were removed. The shared Python PTY helper
was subsequently retired after the video scenarios also moved to this Rust harness.


## Keyboard foundation acceptance

`demo_foundation_chords_and_help_origins_preserve_native_input_and_the_draft`
adds bounded native input proof for the foundation migration. It uses the existing
isolated demo fixture and synthetic messages; clipboard assertions inspect only
expected synthetic OSC52 values while remote-session transport leaves the host
clipboard untouched. The routine case is registered in `cases.json`.

| Contract | Native assertion |
| --- | --- |
| Chord timeout | A second g after the declared one-second deadline starts a new pending chord, Escape cancels it, and copying still yields the last synthetic message. The 1.2-second bounded terminal pump is the timeout under test, not readiness polling. |
| Chord mismatch and cancellation | `g z g Escape` keeps the same message; `gg` then copies the first known message, proving successful sequence dispatch separately. Enhanced Escape avoids legacy Alt-prefix ambiguity. |
| Unavailable selected action | F2 on the first remote message reports unavailability; the next copy still yields the same target and the draft remains unchanged. Competing lower bindings/native insertion are separately covered by actual-widget tests. |
| Focus lifetime | `g`, enhanced Ctrl+J, legacy Ctrl+K, `g Escape` keeps the original selected message and unsent draft. Same-context different-message instance changes have additional actual-widget/core coverage. |
| Enhanced event kinds | Kitty g press/repeat/release does not complete gg from one physical press. Copying afterward still yields the original message. |
| Help origin versus live query focus | Help's searchable Context inspector reports message and composer origins while its own query receives text, including repeated F1. |
| Fresh/reopened picker and layout | At 120 and 70 columns, Help reports `room_picker.query` on a fresh picker and `room_picker.results` after explicit Tab focus on a reopened picker; the original draft survives. |
| Native completion | The existing completion case already covers Tab/Enter/arrows/pointer, dismissal, pasted closed shortcode, literal input exclusions, and mentions after emoji completion. No duplicate scenario was added. |
| Legacy/enhanced direction bytes | The existing directional case already covers distinct enhanced Ctrl+H/J and legacy Ctrl+K/L, clipboard Ctrl+C, palette invocation and unsent draft retention. Its undo check now compares shortcut case-insensitively against effective Help. |

Root records execution results against the rebuilt binary. Rust-provider override,
unbinding and coherent replacement are also tested through the actual-widget API.
Account/secret/media input remains in the registered account, form, image and video
terminal targets.

## Legacy keyboard import and startup acceptance

`configured_keyboard_toml_drives_native_widgets_before_and_after_login` appends
only synthetic keyboard declarations to the isolated legacy fixture config. The
shared fixture explicitly runs `config migrate --apply` before startup, retaining
the original TOML bytes and using generated Lua thereafter. The registered case
first starts sign-in with supported but inactive message/composer rules, then
runs the offline demo through actual terminal input. Execution results are recorded
against the rebuilt application; registering the case alone is not a passing claim.

| Contract | Native assertion |
| --- | --- |
| Configured ordinary Enter and completion precedence | Composer Enter inserts a newline; pasted closed thumbsup followed by Enter accepts 👍 without sending. Configured Ctrl+Enter sends the exact multiline body, verified by synthetic OSC52 copy. |
| Action-wide unbind and same-document bind | Send is removed action-wide and restored only on Ctrl+Enter in that document; the configured send executes after native editing/completion. Detailed alias exclusion has additional actual-widget coverage. |
| Contextual direction and typed chord argument | Remapped message j selects/copies the known previous remote message; `g 3` invokes `selection.move` with argument 3, clamps to the final synthetic body, and copies it exactly. |
| Live query context | The same `g3` bytes enter picker query text and produce the expected no-match result, rather than running the message chord. |
| Fine-grained picker result context | Configured Alt+Z after explicit results focus reaches the last matched room; Enter opens its known conversation. Returning to Maya preserves the unsent draft. |
| Read-only startup and preauthentication metadata | The same config starts sign-in without credentials or authentication; both sessions quit cleanly and the keyboard config file remains byte-for-byte unchanged. |


## Lua profile composition and count acceptance

`lua_profiles_compose_maps_switch_before_login_and_preserve_completion_counts_and_typing`
is registered for all supported terminal platforms. It writes a real Lua entry
and separate declaration-style Shared/A/B/profile C/D modules, so the fixture does
not import or replace its handwritten Lua. The entry registers profiles before their
named maps, includes Shared in root defaults with `ode.use_keymaps`, and requires the side-effect Shared module twice; successful startup
therefore verifies forward map references and once-only module evaluation. Execution acceptance belongs to the rebuilt-source
record; this table describes assertions rather than claiming an unrun result.

| Contract | Native assertion |
| --- | --- |
| Explicit declarations, forward references and C/D composition | Root imports C/D before registering their maps; Shared is inherited from root defaults, C adds A and D adds B. Requiring Shared twice does not re-register it. Shared Alt+Y copies known exact synthetic bodies in C. |
| Preauthentication selection | Login starts in configured C, opens the command/profile pickers, selects D and persists `selected_profile=d` in SQLite without account credentials. |
| Remembered selection wins over configured fallback | A fresh demo process uses D's Enter-to-send behavior despite root `default_profile=c`; a later process restart retains D. |
| Profile replacement has no stale binding override | C's Enter-to-newline and Ctrl+Enter-to-send replace D, then D's Enter-to-send replaces C again; drafts survive the switch. |
| Completion precedence | C's ordinary Enter remap still accepts a visible shortcode completion; Ctrl+Enter sends the exact multiline emoji body. |
| Typed navigation count and direction | `gg`, then `12j` clamps to the known final message through a single integer-bearing action; plain `k` selects the previous message, `j` restores the final message, and `3k` moves backward to the known first message. The Shared copy alias verifies every exact synthetic target. |
| Text input isolation | `12j` stays literal in the composer and picker query; the latter produces the expected no-match result. |
| Config ownership | Original legacy fixture and handwritten Lua entry remain unchanged; preference selection is checked through read-only SQLite. |

All retained legacy-fixture scenarios now explicitly migrate their synthetic
configuration before launching the app. Migration runs in the same isolated
HOME/XDG roots with a deadline. If a test changes legacy input after launch, only
an unchanged Lua file previously generated by this helper may be regenerated;
handwritten Lua is never overwritten. Account metadata assertions use active
registry rows rather than expecting the UI to edit TOML.


## Deferred Lua composer actions

`lua_composer_actions_accept_arguments_preserve_context_and_commit_only_successful_effects`
is registered for all supported terminal platforms. It uses an explicitly written
Lua entry under an isolated fixture, passphrase storage policy and offline demo;
no personal account, store, credential provider or homeserver is involved.
Registration is not a passing claim; acceptance belongs to a rebuilt-source run.

| Contract | Native assertion |
| --- | --- |
| Deferred definition and forward registration | Binding definitions precede Lua actions; startup succeeds without executing insertion callbacks. |
| Typed binding argument and palette default | Composer Alt+S inserts the key-specific signature; the palette's named Insert signature action inserts its declared default into the same unsent draft. |
| Composer context isolation | Alt+S in message navigation leaves the exact composer contents unchanged. |
| Existing input ownership | Visible thumbsup completion still accepts Enter without sending; trailing `12j` stays literal in the composer. |
| Atomic callback failure and redaction | A callback queues an insertion then raises a synthetic private error; the visible failure notice arrives, the exact draft is unchanged, and neither queued marker nor error payload is painted. |
| Runtime recovery | A successful signature invocation after the callback error still edits the composer, proving the retained runtime remains usable. |
| No send or configuration writes | No synthetic message is submitted; original legacy config and handwritten Lua bytes stay unchanged. |

## Terminal-row navigation and live defaults

`lua_navigation_scroll_rows_respect_arguments_prefixes_profiles_and_live_viewport`
is registered for all terminal platforms. Its isolated handwritten Lua config and
140-line plaintext demo message make each terminal row observable through numbered
markers, rather than inferring distance from the number of selected messages.
Registration alone is not a passing execution claim.

| Contract | Native assertion |
| --- | --- |
| Live preference and explicit one | Ctrl+U moves exactly seven rendered rows; `1` Ctrl+D moves exactly one. |
| Argument precedence | A binding argument moves three rows despite the preference; `2x` overrides it with two. A later unprefixed Ctrl+U returns to seven, proving no remembered prefix. |
| Profile switch and automatic geometry | Switching to an automatic profile changes an unprefixed scroll to half the current conversation viewport, measured between its first clipped marker and the visible latest-message bar. |
| Resize | A smaller native PTY viewport produces a smaller computed half-viewport movement at the next invocation. |
| Isolation and ownership | Only synthetic offline messages and isolated HOME/XDG data are used. Handwritten Lua and original legacy fixture bytes remain unchanged. |

## Continuous bounded history

`history_windows::infinite_history_scroll_preserves_anchor_draft_and_live_handoff`
uses a real SDK connection to the isolated Matrix fixture with a 256-event history
window. It traverses a 500-event reverse-timestamp corpus using wheel gestures,
measures a stable painted marker across a held automatic prepend, and then
traverses a live burst larger than the memory window before following the next
live event. It preserves the draft and performs no sends. Production domain/SDK
retention tests verify memory bounds; counting all messages visited over an
infinite-scroll traversal is deliberately not treated as a resident-window count.
The existing bounded-history scenario retains admitted-request/room-navigation
coverage and explicit command fallbacks alongside the new automatic path.
