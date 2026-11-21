# Offline widget terminal parity

Run the bounded ignored cases against the prebuilt application:

```sh
ODE_TEST_BINARY="$PWD/target/debug/ode" \
  cargo test -p ode-terminal-harness --locked --test widget_client -- --ignored --test-threads=1
```

The target has six cases. All use temporary HOME/XDG/config paths. The five demo
cases never authenticate or contact a homeserver; the form case enters only a
synthetic registered password and never submits authentication. Mouse operations
use actual SGR press/release bytes, including the Continue button's blank upper
padding. Clipboard checks inspect emitted OSC52 while the shared fixture forces
the synthetic remote-session transport, keeping the host clipboard untouched.

This maps all 22 PASS checkpoints in the retired `scripts/smoke-opentui.py`:

| Python checkpoint | Rust case and retained proof |
| --- | --- |
| Alt+Shift+Up/Down switches unread rooms | `demo_unread_rooms_and_space_disclosure_preserve_conversation_and_drafts`: direct-message body, Design body, then previous direct-message body all appear in the conversation. |
| Repeated Space disclosure preserves chat/draft without a triangle | Same case: four pointer toggles, actual+/− row state and child visibility, current body and composer-scoped draft, no▶. |
| Ctrl+Space,h/l,slash,j,Enter,Escape navigation | Same case: focused folder collapse/expand, actual filtered sidebar, keyboard room activation, cleared filter and composer draft. |
| Room clicks switch conversations | Same case: click Maya then Design; correct bodies and room-specific draft restored without leaking to Maya. |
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
| Conversation search filters and Escape restores | Message-actions case: no-match state then restored actual message and composer draft. |
| Resize preserves conversation | Message-actions and existing shortcuts cases: narrow/wide layouts keep message/draft; wide composer must actually repaint past the former82-column edge. |
| Ctrl+D/Ctrl+U half-page inside selected tall message | Message-actions case:160-line message genuinely submitted and removed from composer, select its start, require first visible line advance by≥5 on Ctrl+D, restore line000 with Ctrl+U. |
| Ctrl+Q restores terminal | Every case uses shared `quit_cleanly` for successful exit, alternate-screen ordering, registered-secret masking and Unix termios. `terminal_state::independent_stdio_flags_and_termios_are_restored_after_demo_and_signin` also retains independent stdin/stdout handles and checks their `O_NONBLOCK` flags after both demo and sign-in exit. |

`login_validation_masks_pasted_password_and_saves_no_credentials` also retains
MatrixID/URL validation, one-transition Continue padding activation (no accidental
empty-password submit), masked paste, Tab/Shift+Tab masking, and unchanged
configuration with no credential profile created.

All six widget cases and the independent-stdio case passed locally on macOS
before the Python demo/form scenarios were removed. The remaining Python media
tests use `scripts/smoke-pty-support.py`; it contains the shared PTY support,
not the retired demo assertions.
