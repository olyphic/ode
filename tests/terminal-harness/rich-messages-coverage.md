# Received rich-message native fixtures

Source: `tests/rich_messages.rs`. All accounts, URLs and content are synthetic. Cases require a fresh
prebuilt app; source presence is not runtime evidence. The coordinator owns registry/manifests,
compilation and native execution. No links are opened and no Matrix messages are sent.

| Case | Native proof |
| --- | --- |
| `received_rich_styles_links_and_reply_fallback_preserve_literal_messages` | Raw received explicit Matrix HTML versus literal Markdown/HTML; styled/code/list/quote/Unicode text; actual safe OSC8 destination versus decoy label and rejected javascript anchor; genuine reply fallback removed; exact received reply identity; current draft survives. |
| `spoiler_disclosure_copy_search_and_revision_changes_preserve_the_draft` | Initially concealed text/href; fresh OSC52 Copy values before/after Reveal and Hide; loaded search exclusion/inclusion; inspector and timeline cleanup; no new secret OSC8 emissions after Hide; href-only edit revokes grant; live redaction removes text and controls; no send and draft preservation. |
| `bounded_html_and_media_captions_do_not_leak_or_fetch_inline_images` | Oversized source, excessive tag density and nesting produce controlled cards without raw fallback; explicit file caption versus missing/equal filename semantics; HTML image remains inert even against missing fixture endpoint; narrow keyboard inspector and exact event identity; draft/no-send gates. |

The OSC8 helper inspects exact synthetic destinations without exposing the raw transcript. Absence
since a checkpoint proves no **new emission**; current terminal-cell link removal requires frontend
widget evidence. OSC52 checks also start at a fresh checkpoint, avoiding stale Copy success.
Native located-cell checks establish bold, italic and underline attributes. The pinned vt100 Cell
API has no strike attribute, so strike needs renderer/widget evidence. Inspector explanations that wrap must use bounded surface normalization
if added; never assume a long explanation is contiguous screen text.

Supplementary required unit/widget evidence: notification concealment (native fixtures do not
intercept host notification payloads), quote/composer concealment after original Reveal, stale
controls, account/view isolation, reaction-only retention, same-ID body edits, decryption/echo reset,
inactive finder cleanup, actual current-cell link removal, forbidden URL variants, unknown/malformed
metadata, node/run/output/aggregate/cache limits, iterative DOM cleanup and parser diagnostics.
Image/audio/video caption permutations and empty filename remain protocol-unit evidence; the
native caption case exercises file caption and absent/equal filename alternatives only.

Run through the registered terminal driver with a prebuilt binary and an isolated artifact path.
Use `--cases` for a coordinator-generated registry containing the three names above, and `--offline`.
Do not interpret passing bounded examples as a hard parser allocator/time guarantee.

## Local received-event acceptance

All three scenarios pass on macOS in `target/s5-final-rich-native-driver.log`, with
per-case proofs in `target/s5-final-rich-native-results/`. The application was built
from `ee88bdf` plus the terminal-harness-only capability change subsequently committed
as `3072a84`; temporary application diagnostic probes had been removed before this build.
The final milestone manifest records the later full-suite source/binary identity.

The harness retains its synthetic SSH isolation. Hyperlink-enabled cases answer
XTVERSION with a known capable client; a host `FORCE_HYPERLINK` hint is correctly
ignored by OpenTUI in remote mode. A split-query unit test checks this negotiation.
Earlier runs with no emulated remote capability failed the hyperlink assertion;
those runs remain failures rather than evidence of actual OSC8 support.

Final closure also passes all three scenarios within the same fresh-binary **51-case** native
run: `target/s5-closure-native-driver.log`. The [S5 manifest](../../docs/history/baselines/2026-11-23-message-presentation-s5.json)
records source/binary hashes and per-case proofs. The 1,040 passing workspace tests supply the
complementary widget/protocol evidence listed above; native execution was macOS only.
