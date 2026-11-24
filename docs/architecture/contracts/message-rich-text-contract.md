---
kind: contract
status: accepted
---

# S5 rich-message contract

S5 is implemented and passes workspace, native and disposable-server acceptance.
This contract records the shared implementation
boundaries; the [acceptance manifest](../../history/baselines/2026-11-23-message-presentation-s5.json)
records executed checks and limits. The contract alone is not runtime evidence.

## Shared representation

The coordinator owns `src/backend/rich_text.rs`, model fields, dependency and module wiring.
Use `ruma-html = "=0.9.0"`, already resolved in the lockfile, as a direct dependency.
The parser produces owned, renderer-independent runs; no DOM crosses an await or enters a snapshot.

- `RichBody { revision: [u8; 32], runs: Vec<RichRun> }` behind `Arc` in `MessageItem.rich_body`.
- `RichRun { text, style: RichStyle, href: Option<String>, spoiler: bool }`.
- `RichStyle` has bold, italic, underline, strike and code flags. Paragraph/list/quote structure
  uses normalized newlines and prefixes. Preserve code whitespace.
- `RichBody::visible(reveal)` returns runs, text and links from one visibility walk. Concealed
  adjacent spoiler runs, including style/link boundaries, become one `[Spoiler]` with no href.
- Shared link policy: HTTP(S), at most 512 UTF-8 bytes, no controls, valid absolute URL with no whitespace.
  Apply it to OSC8, link discovery, menu availability and actual opening. Labels never determine hrefs. Bare URL recognition may split unanchored text runs; an
  explicit anchor with a rejected destination stays plain and must not be relinked from its label.
- `MessageItem.body` and `inspection_body` contain concealed rich fallback. Plain unformatted
  messages retain their exact literal body. No implicit Markdown or HTML detection.
- `MessageItem.edit_body: Option<EditBody>` retains authoritative own editable plain body only.
  `EditBody`, `RichBody` and `RichRun` redact payloads in Debug. Edit must never use concealed text.
- Exhaustive snapshot equality includes rich content and edit source, including href-only edits.

SHA-256 revision covers plain body, format, formatted body, genuine reply-fallback flag and parser
policy version with unambiguous framing. Clear rich/edit fields on redaction; recompute on edits,
decryption and echo replacement. A timestamp or event ID is not a content revision.

## Parsing and ownership

Parse only a complete, recognized `org.matrix.custom.html` metadata pair. Malformed/unknown
metadata and over-budget sources retain a controlled concealed fallback; do not truncate HTML
or silently display a potentially spoiler-bearing plain fallback. Strip `mx-reply` only when
an actual reply relation establishes it as protocol fallback.

Cap source before parsing: 64 KiB per message and 1 MiB aggregate per prepared snapshot. Also
cap 4,096 visited nodes, depth 64, 2,048 runs and 64 KiB normalized output per message. Cache at
most 512 entries and 8 MiB of accounted text/link bytes, scoped to the current account. Reject more than 4,096 raw `<` bytes before parsing as a conservative tag-density limit.
Retain every returned DOM node iteratively and release parent-before-child handles after dropping
the document, including rejected branches; avoid recursive traversal, cleanup and serialization.
Input limits do not claim a hard allocator or parser-time guarantee. Parse outside the application store lock; suppress
parser diagnostics that could quote input. Remove script/style/template/iframe/object contents.
Unknown ordinary wrappers can retain safe text. Tables, math and inline images get honest safe
fallbacks, never automatic media fetches. No syntax highlighter or raw HTML/terminal escapes.

Prepare bounded owned sources under the store lock, release it, parse using an account-scoped,
byte-accounted cache, then recheck store invalidation and selection identity before publishing.
Every mailbox retry revalidates store invalidation and selection identity before enqueueing;
stale pending content and its cache are discarded. Selection acquisition is nonblocking while
holding the store, avoiding a lock-order inversion. Newest primary messages receive source
budget before repeated reply excerpts, without changing timeline order. The snapshot task owns
the cache and final prepared snapshot, including retries. Do not add a
plaintext persistent cache or storage migration. Notification work must release store locks before
awaiting member lookup and use concealed display projection; push-rule matching keeps Matrix's
original body semantics.

## Disclosure and consumers

One Reveal/Hide action per message, shared by timeline, inspector and More/command actions.
Keep the ordinary action strip Reply/React/More. Selecting or inspecting never reveals spoilers.
Reveal grants are keyed to account/view, stable event or transaction identity, and content revision.
Controls and retained menu actions capture the expected revision and reject stale activation.
Reset on edit/redaction/decryption/revision/view/account/eviction; preserve on reactions, receipts,
theme and resize. A conservative reset on transaction-to-event replacement is acceptable.

The same visible runs/text/links drive timeline, inspector, ordinary Copy, loaded-message search,
Readers summary and link actions. Quotes, composer reply context and notifications always use
concealed projection regardless of a grant on the original. Hide must scrub retained finder and
inactive inspector widgets/OSC8 destinations. Preserve current draft, focus and viewport when
rebuilding. Do not introduce a global key for every action; controls and the palette provide access.

## Worktrees and acceptance

After the coordinator checkpoint, three fresh worktrees share its exact contract:

1. Backend owns parsing, bounded preparation/cache, runtime projection, quotes/notifications and
   parser/protocol regressions. No frontend or independent model/dependency edits.
2. Frontend owns styled spans, disclosure state, actions and all UI consumers plus widget tests.
   No parser or protocol fixture edits.
3. Fixtures owns received Matrix rich-content scenarios and coverage mapping. Coordinator owns
   registrations, audit/plan updates, integration and serialized Cargo/native/release validation.

Required evidence covers literal versus formatted content, real href versus label, blocked URLs,
styles/code/lists/quotes, Unicode and narrow widths, spoiler text and URLs absent from Copy/search/
notifications until allowed, Hide cleanup, same-ID and href-only edit reset, reaction-only retention,
redaction, reply fallback exactly once, media caption/filename variants, malformed/deep/entity-heavy
input and budgets, drafts, keyboard access and account/view scope. Unit/widget tests supplement
actual received-event native cases; neither substitutes for the other. Deferred semantics stay
explicitly documented and do not become "supported" merely through a safe text fallback.
