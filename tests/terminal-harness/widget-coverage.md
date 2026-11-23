# Offline widget terminal parity

Run the bounded ignored cases against the prebuilt application:

```sh
ODE_TEST_BINARY="$PWD/target/debug/ode" \
  cargo test -p ode-terminal-harness --locked --test widget_client -- --ignored --test-threads=1
```

The target has seven cases. All use temporary HOME/XDG/config paths. The six demo
cases never authenticate or contact a homeserver; the form case enters only a
synthetic registered password and never submits authentication. Mouse operations
use actual SGR press/release bytes, including the Continue button's blank upper
padding. Clipboard checks inspect emitted OSC52 while the shared fixture forces
the synthetic remote-session transport, keeping the host clipboard untouched.

The following records current native coverage, including the replacement Space-scope navigation flow. Nested folder disclosure and precise cursor restoration are also covered by frontend widget tests:

| Python checkpoint | Rust case and retained proof |
| --- | --- |
| Unread navigation crosses scopes | `demo_space_scopes_unread_navigation_and_room_pickers_preserve_drafts`: DM body, Design body, and previous DM body appear, with no Space rooms leaked into the DM list. |
| Space switcher, scoped room list, global picker and per-room drafts | Same case: Commands opens Workspace, its two rooms appear without the DM; Ctrl+R finds the outside DM and switches scope; returning to Workspace restores its room/draft across narrow/wide resize. |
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
empty-password submit), masked paste, Tab/Shift+Tab masking, and unchanged
configuration with no credential profile created.

All six widget cases and the independent-stdio case passed locally on macOS
before the Python demo/form scenarios were removed. The shared Python PTY helper
was subsequently retired after the video scenarios also moved to this Rust harness.
