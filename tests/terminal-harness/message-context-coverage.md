# Received message context coverage

Milestone 1 fixture inventory. These tests use a compiled ode executable with
isolated passphrase-backed synthetic accounts and a loopback Matrix fixture.
They never inspect a personal profile or OS keychain. The synthetic sender's
embedded reply fallback deliberately disagrees with the actual target event.

## Registered scenarios

| Exact test name (`message_context` target) | Assertions | Audit cases |
| --- | --- | --- |
| `received_reply_inspection_follow_back_and_resize_preserve_current_draft` | A received reply shows the actual loaded original with sender; embedded fallback is absent; `i` opens the inspector; narrow resizing retains its action; Escape preserves draft; `o` follows; `b` returns; edits made to the draft after a jump remain; pointer quote activation follows the same path; redaction erases target content from open quote/inspector; no message is sent | R01/R06/R08, L02/L03/L10, fixture B/C/I |
| `unloaded_reply_original_is_fetched_only_on_explicit_inspection_then_followed` | Target is outside initial sync/startup page; displaying reply performs no exact-event request; explicit `i` fetches the real target through `/event`; preview does not create navigation history and survives an unrelated sync update; `o` installs SDK `/context`; `b` restores source and draft; reopened inspection erases an off-window fetched original after redaction; no message is sent | R02/R06/R08, L03/L04, fixture B/C |
| `unavailable_reply_original_preserves_view_and_current_draft_without_navigation` | Explicit Inspect and Follow each receive an actual `/event` 404; unavailable text does not claim deletion; no context navigation or Back entry is created; source view and current draft remain; typing still works; no send occurs | R02/R03/R06, fixture B/C |

The fixture's exact-event route returns the complete synthetic event with room
identity or `M_NOT_FOUND`/404. It honors configured history, newer archive copies,
and canonical redactions of message/reaction bodies. An ordinary fixture unit
test verifies lookup, missing/cross-room rejection, redaction and absence of
history/context counter side effects. This is fixture behavior, not a substitute
for production SDK/model tests.

## Running

Build ode from the integrated revision, then use the bounded test driver with
the normal terminal case registry. For a focused local diagnostic:

```sh
ODE_TEST_BINARY="$PWD/target/debug/ode" \
  cargo test -p ode-terminal-harness --locked --test message_context \
  -- --ignored --test-threads=1
```

Use an absolute `ODE_TEST_BINARY` path if testing from a worktree. A passing
`--no-run` command proves compilation only; a successful source fixture unit
test does not prove native UI behavior. Runtime results belong in the milestone
execution record with exact binary/source identity and driver cleanup outcomes.

## Boundaries

These scenarios do not establish every reply payload or every server's endpoint
behavior. Inaccessible/UTD targets, thread fallback distinction, target
edits/late decryption, stale completions after account switch, spoiler concealment,
and capability correctness also require the production model/widget/protocol
regressions specified in the implementation plan. The fetched case specifically
requires both an exact-event preview request and a subsequent context focus;
showing historical text from a cache alone is not sufficient proof of that path.


## Initial runtime result and fixture correction

The first integrated run used application SHA-256
`7b91474001434a312203ba12e95f48e7a434554a3a885b40bc4debd875bafdd4`
(production `4f74fe6`, fixture source `d1c0aaa`). The received-loaded and unavailable
original scenarios passed. The fetched-original scenario failed in fixture setup
before launching ode: it supplied 1,025 history events to an existing 512-event
fixture bound. This was not an observed application failure.

The fixture correction uses 511 filler events plus the original (512 total),
within that existing bound. An isolated `window_events = 256` configuration keeps
the original outside the source-focused corridor after Back, preserving the
intended explicit-fetch and off-window-redaction assertions. The initial failed
record remains separate from subsequent retries; a corrected fixture is not
retroactive evidence that the first run passed.


## Readers Escape migration

The full terminal pass on production `0096147` found that the older public-reader
scenario still assumed Escape in its filter immediately closed the surface.
The progressive-disclosure contract intentionally makes this clear query, leave
empty filter, then close results. The existing helper now declares its focused
filter state at each call site and asserts those transitions, including exact
unfiltered public participants, before requiring full closure. A body-focused
caller can explicitly skip the filter steps. Existing draft, privacy, receipt,
clipboard and restart checks remain in place. This is an expected-behavior test
migration, not permission to ignore a failed native scenario; the original full
run's failure record remains separate from the corrected focused rerun.


The first corrected-reader retry reached the narrow Carol filter, then exposed
an overstrict new helper assertion: the compact dialog's scroll viewport could
show Bob while Carol remained below the visible region. The helper now retains
exact whole-set assertions in the wide panel and checks that every visible
narrow participant belongs to the expected public set, with at least one expected
participant present. The original narrow Here-count, Bob visibility, Carol-only
filter, closure, draft and privacy checks remain. This viewport correction does
not change the application or excuse the failed retry record.
