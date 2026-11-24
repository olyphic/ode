# Intentional fallback presentation coverage

S4 fixture inventory based on the validated message-context milestone `b2e34dd`.
The scenarios are synthetic Matrix ingress through a freshly built ode process,
with isolated passphrase-backed profiles and no personal account/keychain access.
All three cases passed in the complete 48-case native macOS run on `434ba25`.
The [execution record](../../docs/history/results/message-context-results.md#s4-intentional-fallback-presentation-2026-11-23)
and [sanitized manifest](../../docs/history/baselines/2026-11-23-message-presentation-s4.json)
record actual checks, earlier failures and limits. The tables below describe their
assertions, not complete protocol or cross-platform support.

## Scenario registry handoff

All entries use target `message_fallbacks` and platform `all`.

| Exact test name | Assertions | Audit cases |
| --- | --- | --- |
| `mixed_fallback_content_is_visible_while_controls_and_relations_stay_quiet` | Unknown top-level content has a controlled visible Unsupported card; empty and readable custom room-message types have explicit labels; malformed image/gallery with valid outer identity produce Invalid cards; supported edit/reaction still aggregate; call/verification control stays hidden; no arbitrary extension body, private-field or raw-JSON dump; no media download or message send | C12/C17–C22, R09/R11/R15, P03, fixture A/F/G/H |
| `fallback_inspection_capabilities_and_redaction_preserve_a_narrow_unsent_draft` | Invalid inspector uses a human explanation; technical event/msgtype appears only after More details; narrow inspector retains safe content and draft; action menu omits unsupported content actions; readable custom body remains useful; live redaction erases its body and Unsupported notice from an open inspector | C12/C22, R15/R16, L03/L10, fixture H/I |
| `malformed_outer_envelopes_preserve_valid_neighbors_without_phantom_messages` | Missing ID, invalid sender and invalid timestamp do not fabricate timeline identities or display their untrusted bodies; valid neighbors still arrive; keyboard navigation reaches the real preceding valid event; retained draft is not submitted | C22, P03, fixture A/H |

## Raw protocol shapes

- `com.example.ode.note`, with readable-looking `body` and unrelated extension
  fields, proves a top-level unknown schema is represented without trusting its
  arbitrary body. A generic fallback is intentional: unknown schemas can assign
  other privacy/format semantics to fields named `body`.
- `m.room.message` with `msgtype: com.example.ode.custom` is tested with empty
  and readable bodies. Its established room-message envelope makes its body a
  useful textual fallback, while the Unsupported status stays explicit.
- Known `m.image` content missing URL/encrypted file, and MSC4274 gallery content
  containing such an image item, have valid event ID, sender and timestamp.
  Their invalid known content must not disappear or start media fetching.
- A valid `m.call.candidates` and in-room `m.key.verification.cancel` carry unique
  markers which must not become ordinary cards. Edit/reaction relations update a
  supported target instead of producing independent fallback messages.
- Redaction targets the actual Matrix event ID; no synthetic per-card ID or raw
  source-body copy is used to simplify the test.

Every raw fixture contains only synthetic data. A private-extension marker and
raw JSON keys must remain absent even after opening More details; explicit type
and event-ID fields are legitimate technical details, not permission to dump an
entire event.

## Malformed-envelope boundary

The outer-envelope case deliberately makes no claim that the application sees
all malformed server JSON. The SDK may reject an event before ode's event-cache
subscriber receives it. If delivered, a bounded room-level notice is appropriate
when a trustworthy message identity cannot be established. Either way, inventing
an event/sender to force a placeholder into the timeline is not allowed.

The native case verifies actual visible boundary behavior—valid neighboring
messages remain usable and navigation has no phantom cards. Backend decode/model
unit tests must separately establish when the room-notice path is reachable. A
successful native probe alone is not evidence that every malformed envelope
produces an application notice. Record the observed ingress boundary and any
remaining SDK limitation with the S4 execution results.

## Running and evidence

Build the application from the integrated S4 source, register these exact names,
then use the bounded driver with a focused inventory or the full terminal registry.
For a local diagnostic using an already built application:

```sh
ODE_TEST_BINARY="$PWD/target/debug/ode" \
  cargo test -p ode-terminal-harness --locked --test message_fallbacks \
  -- --ignored --test-threads=1
```

A worktree must use the integrated application's absolute path and report its
source/hash. `--no-run` proves compilation only. The milestone results should
retain failed attempts and record exact native case outcomes, process cleanup,
platform and remaining limits; do not turn a source assertion into a runtime pass.
