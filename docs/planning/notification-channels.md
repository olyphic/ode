---
kind: implementation-plan
status: in-progress
---

# Notification delivery channels

Drafted December 19, 2026. Extends the existing [notification activation plan](notification-activation.md).

## Outcome

Let users choose one or more notification delivery channels. In particular, Ode
running on a remote host can emit a rich terminal notification that Rex receives
and presents through its own notification system. Ode should not need a Rex CLI,
a local desktop session on the remote host, or a separate host-to-client connection.

Canonical configuration:

```lua
local ode = require("ode")

ode.set("notifications.enabled", true)
ode.set("notifications.channels", { "terminal" })

-- Optional combinations:
-- ode.set("notifications.channels", { "terminal", "bell" })
-- ode.set("notifications.channels", { "desktop", "terminal" })
```

This interface is implemented; native acceptance remains in progress. See the
[result record](../history/results/notification-channels.md). Ode is in alpha:
replace the old destination API directly, with a clear migration diagnostic.
Preserve existing native notification activation behavior.

## Starting point and verified prior art

The code inventory below describes the implementation before this change.

- `src/config/mod.rs` represents destinations as `NotifyVia` booleans. Its string
  parser accepts pipe-separated legacy values; settings merge destinations as a
  single optional value. Notifications are disabled by default. The default
  destination is desktop when compiled in, otherwise bell.
- `src/lua_schema.rs` declares `notifications.via` as a scalar choice. The Lua
  declaration validator, generated editor definitions and configuration inspector
  all need explicit typed-list support; adding a serde field alone is insufficient.
- `src/notifications.rs` applies Matrix notification preferences, startup age,
  visibility and mention rules. It currently awaits desktop delivery before
  scheduling the bell. `show_message` is applied in the desktop presentation path.
- Bell delivery travels through backend publication to
  `src/frontend/publisher.rs`, which writes BEL through OpenTUI's terminal session.
  Terminal output already has an appropriate renderer-owned write path.
- Application-owned desktop notification records retain activation and dismissal
  semantics independently of an account store. Preserve that contract.

[Ghostty's configuration reference](https://ghostty.org/docs/config/reference#desktop-notifications)
documents OSC 9 and OSC 777. Rex's
[terminal-notification setting](https://www.superlogical.com/rex/docs/reference/mac-settings#setting-system-notifications-terminal-notifications)
also names both. Rex exposes `terminal.desktop_notification` with title/body, and
its event envelope identifies the originating session and block; see the
[event reference](https://www.superlogical.com/rex/docs/reference/events.md).
These documents establish a common interface, not proof of installed-version
behavior or cross-host delivery. Native acceptance below supplies that proof.

## Configuration contract

| Setting | Contract |
| --- | --- |
| `notifications.channels` | Dense list drawn from `desktop`, `terminal`, `bell`; one canonical new spelling |
| `notifications.enabled` | Existing master switch, unchanged; false prevents every Ode delivery channel and request to Ode's native permission broker |
| `notifications.via` | Removed alpha API; reject with a diagnostic showing the replacement list syntax |
| Default channels | `{ "desktop" }` with desktop support, otherwise `{ "bell" }`; preserve the existing disabled master default |
| Empty list | `{}` means no delivery channels; it explicitly clears inherited channels |
| Profile override | Replaces the entire inherited list; never implicitly appends |
| Ordering | Set semantics, not fallback priority; use a stable canonical order for inspection |

Validate at declaration/load time: reject unknown names, duplicate canonical
entries, non-string elements, sparse or mixed-key tables, and scalar strings for
the new setting. Recognize an empty Lua table as an empty sequence specifically
at this typed setting; do not change empty-table interpretation globally.
Desktop on a build without desktop support remains a configuration error.
Terminal and bell must work in that build.

Use one canonical channel representation throughout configuration, inheritance,
inspection and dispatch. Remove `NotifyVia` and the old pipe-string parser rather
than carrying an alias or compatibility projection. Repeated assignments to
`notifications.channels` retain the existing last-assignment behavior.

Reject `notifications.via` wherever settings paths are accepted, including
`ode.set` and returned Lua configuration tables, with an actionable migration diagnostic:
`notifications.via was removed; use notifications.channels, e.g.
ode.set("notifications.channels", { "desktop", "bell" })`. A configuration that
sets both names fails on the removed setting; it must not silently discard it.
Apply the new contract consistently in every configuration format still supported;
this work does not restore retired loaders or rewrite user configuration.

Inspection shows the complete canonical effective list and actual source origins.
`config check`, `config show --sources`, schema discovery and generated LuaLS
definitions must agree. The current CLI has no `get` or `explain` subcommands; do
not add them as part of this feature. Remove the old setting from schema/editor
suggestions and examples;
keep a concise alpha migration note mapping old pipe strings to the new lists.

## Shared eligibility and independent delivery

1. Freeze the existing notification eligibility behavior with regression cases:
   master enablement, room mute/mentions, startup age, event content, account
   ownership and actual visibility. Do not change Matrix push rules in this slice.
2. Build one internal notification intent containing its existing account/room/
   event/thread target and a privacy-filtered presentation. When previews are off,
   the body must be absent before dispatch to any rich channel. Preserve the
   existing summary/name policy and native target registry.
3. Resolve the channel set once for that intent. Submit each selected channel
   independently: denied permission, timeout or failure in desktop delivery must
   not delay or suppress terminal/bell delivery. Preserve bounded service
   ownership; do not spawn an unbounded task for every incoming event.
4. Retain native delivery, activation IDs, expiry and read-driven dismissal through
   the existing application-owned service. Terminal transport must not allocate a
   native notification or invoke a native permission broker.
5. Keep desktop startup permission conditional on both enablement and membership
   of `desktop`. Terminal-only, bell-only and empty selections never invoke Ode's
   native permission broker. Rex/Ghostty may separately need their own OS
   notification permission; this setting cannot grant or bypass it.

There is no automatic desktop fallback and no implicit bell when terminal is
selected. An unsupported terminal may ignore OSC output. Users can explicitly
select bell as an additional channel. Selecting desktop plus terminal intentionally
permits two banners; Ode cannot deduplicate downstream OS/Rex presentation.
`sound_hint` remains a desktop hint; OSC 777 does not promise sound controls.

## Terminal transport contract

Start with one OSC 777 frame containing a title and body. Verify the exact
`OSC 777 ; notify ; title ; body ST` framing against the installed Ghostty and Rex
versions in N0 before implementation. Do not emit both OSC 9 and OSC 777 for one
intent. OSC 9 compatibility or OSC 99 capability negotiation is a separately
justified extension if the measured common protocol proves insufficient.

Implement pure preparation and encoding functions in a small terminal-notification
module. They accept only the filtered presentation, never the Matrix event,
credentials, raw HTML or a command string. Before copying any terminal intent into
a mailbox or closure, flatten line breaks, remove C0/C1 controls including ESC/BEL/ST,
replace field-delimiting semicolons with spaces, and byte-bound the sanitized UTF-8
title to 256 bytes and body to 2048 bytes without splitting code points. Construct
the bounded values incrementally; do not clone/collect the full unbounded input
before truncating it. Existing grapheme-count truncation is not a byte bound.
Queue only that bounded presentation and bounded origin/lifetime metadata.

The renderer's pure encoder accepts those prepared fields, may remove the body
for a stricter final privacy check, and emits at most 4096 bytes with a fixed
terminator. Unicode and emoji remain valid text. Preview suppression must not
leave raw message text in an alternate field or fallback.

Send a typed intent through existing bounded renderer publication, then write the
complete encoded frame using the OpenTUI session's ordered output path. Do not
write stdout from SDK callbacks, add a subprocess, call `notify-send`/`rex`, open a
socket or interleave partial OSC bytes with terminal rendering. Freeze the chosen
publication interface in N0 after tracing worker registration: prefer the existing
bounded mailbox over another forwarding queue. Avoid using `BackendEvent::Notice`,
which has an unrelated user-visible status meaning.

Terminal delivery is best effort: mailbox full/closed, expired admission and write
failure are explicit outcomes, not evidence of display. No indefinite retry or
replay on reconnect. Bound unwritten intent lifetime to five seconds. Carry the
originating producer generation and cancel unwritten output on logout/retirement;
do not suppress solely because a different account is currently selected. Use
ordered retirement/admission signals; never block the UI thread on an async store
lock. Test the chosen ordering and ensure no account/vault lease is retained by a
queued closure after retirement.

Admission fixes the maximum disclosure for an intent. Before a terminal write,
drop unwritten output if notifications were disabled or the channel was removed;
strip the body again if previews were disabled while it waited. A preference
change must never restore a previously filtered body or add a new destination to
an old intent. Origin identity/generation controls authorization and retirement;
it does not select a separate account-specific preference profile. Final suppression
uses the same current process-wide selected preference overlay as
`profile_settings::apply`, applied to the intent's minimal non-secret base
notification settings. Retain neither `ApplicationSettings` nor its unlocked vault.
Freeze a synchronous read-only interface to this authority in N0; test disabling,
removing terminal, and hiding previews after enqueue and before terminal write.

Already emitted basic OSC notifications cannot be recalled or dismissed by Ode.
Do not claim native read-driven withdrawal for this channel. Logs/counters may
record channel and delivery outcome, never message previews or complete frames.

## Rex routing, focus and click semantics

The intended path is:

```text
Matrix event → Ode policy → OSC in the owning terminal connection
             → Rex terminal notification event → Rex client presentation
```

Rex supplies host/session/pane context from that connection. Ode should not embed
hostnames, pane IDs or Matrix targets in the notification body to invent routing.
Do not change the user's Rex configuration as part of Ode implementation.

Validate visible-room suppression in an active pane, an inactive pane/tab, a
background client and a remote session. Trace which terminal focus reports Ode
actually receives; an unchanged selected conversation is not proof that it is
visible to the user. Any necessary focus correction is a separately reviewed
change to shared eligibility, with existing desktop behavior covered by tests.

Basic OSC 9/777 provides no portable, correlated click response identifying an Ode
notification. First delivery therefore promises title/body delivery and only the
pane activation demonstrated by the receiving terminal. Do not switch conversations
on arbitrary focus return, write synthetic keystrokes or treat terminal focus as a
notification click/read receipt. Existing desktop click-to-conversation remains.
Exact conversation/thread navigation through Rex requires a verified return-action
contract and a later scoped extension. Keep that distinction explicit in Help.

Rex's separate [program-status protocol](https://www.superlogical.com/rex/docs/build/program-status.md)
describes ongoing work states. It is not required for one-shot chat alerts; do not
report every incoming message as a blocked task to obtain notification behavior.

## Execution and ownership

| Slice | Work | Exit gate |
| --- | --- | --- |
| N0: contract | Inventory exact terminal/Rex versions and existing hosts; verify OSC 777 title/body receipt, focus and click behavior in an isolated synthetic test; freeze the canonical config and publication/lifetime interfaces | Installed-version evidence and explicit unsupported behavior; no assumed cross-host capability |
| N1: configuration | Typed channel set, replacement inheritance, removed-API diagnostics, schema/list handling, inspection and generated definitions | New API/inheritance/build-feature tests pass and canonical examples validate |
| N2: transport | Pure bounded encoder, renderer-owned write adapter and bounded delivery/retirement handling | Byte-level and real PTY tests; no escape injection, interleaving or stale account output |
| N3: routing | Shared filtered presentation, independent channel dispatch, native permission gating and preserved activation/read-dismissal | No preview leakage, duplicate Ode dispatch or desktop denial blocking another channel |
| N4: acceptance | Integrate, run focused/full local checks, then native Ghostty/Rex and real remote-host tests with dedicated Matrix accounts | Evidence matrix, restoration and measured click/focus limits recorded |
| N5: closure | Independent code/plan-contract review, operator docs, release build and current queue update | No unresolved blocker; support claims match measured versions/platforms |

After N0, configuration and transport can run in parallel. The routing lane uses
the frozen interfaces and integrates once N1/N2 land. A reviewer/validation lane
can prepare fixtures and inspect native contracts concurrently, then review the
integrated result. Assign one GUI owner per terminal/client and serialize heavy
builds. The coordinator owns shared backend/frontend module declarations and
applies requested interface patches; avoid concurrent edits to the large UI file.

Use a frozen snapshot of the actual integration worktree, including the existing
authorized uncommitted S7 work, rather than creating lanes from a stale HEAD.
Record file ownership/manifests, preserve unrelated changes and integrate small
reviewable patches. Implementation is local and unpublished. CI stays disabled;
native infrastructure changes and publishing are outside this draft's execution.

## Validation and evidence

Configuration cases: defaults in desktop/minimal builds; one/many/empty channels;
invalid values/shapes; duplicates; parent/child list replacement and explicit empty
overrides; independent enabled/show-message inheritance; profile changes; full-list
discovery/inspection/LuaLS parity; actionable removed-`via` errors in declarations
and configuration checks, including configs containing both old and new names.
Include mutation of a caller-owned Lua list after `ode.set`: collected configuration
must not retain a mutable alias to that table.

Encoder/transport cases: Unicode boundaries, long input, delimiters, BEL/ESC/C1/ST,
newline flattening and control-only text; hidden preview absent from all bytes;
exactly one complete frame; oversized/multi-code-point-grapheme input proving title/
body are byte-bounded before queue admission; full/closed mailbox; write failure; five-second expiry;
logout/account retirement while queued; no render corruption or new unbounded queue.

Routing cases: disabled/muted/mention/startup/visible-room exclusions; all seven
nonempty subsets of the three channels plus empty; one attempt per selected channel;
desktop permission denial, delayed response and unavailable service; terminal failure
does not block bell/native; terminal-only startup never starts native authorization;
existing native click routing and read-dismissal regressions.

Native acceptance uses synthetic messages between the already approved dedicated
test accounts. First prove receipt without a banner using Rex's scoped event stream;
then prove client presentation separately. Record actual title/body and originating
pane/session, preview-off behavior, inactive-pane versus active-pane behavior,
click destination, and terminal-plus-bell behavior. Separate Ode broker invocation
from the receiving terminal's OS permission. When terminal permission is denied,
terminal/Rex event receipt may pass while OS presentation is unavailable; document
that outcome without treating a successful write as a shown banner. Do not monitor
unrelated sessions.

| Surface | Required observation |
| --- | --- |
| Ghostty on the available local Mac/Linux targets | One titled notification, preview policy, focus behavior and observed click destination |
| Rex local terminal | One terminal event plus client presentation with the correct pane/session |
| Rex remote terminal on another host | Ode runs remotely; event arrives through that host's Rex session; receiving client presents it and activates the correct remote pane when supported |
| Multiple Rex clients, where available | Record which clients receive/display and what focus/permission policy does; do not assume single delivery or offline push |
| Unsupported terminal and desktop-disabled build | Terminal selection has no native OS fallback; optional bell behaves as documented; configuration and TUI remain usable |
| Existing desktop path on macOS/Windows/Linux | Single-channel native delivery/activation remains functional; multi-channel behavior is deliberately additive |

An SSH session alone is not proof of remote Rex routing. Exercise the actual Rex
server/client connection. Record unavailable platforms/hosts as unverified instead
of claiming them from another terminal. Inventory tmux/screen or nested terminals
only if encountered; do not promise passthrough without testing.

Keep versions, exact source/binary hashes, configurations without secrets, synthetic
event IDs, scoped terminal events, screenshots and actual click outcomes under an
ignored evidence directory. Distinguish written-to-terminal, Rex receipt and OS
presentation. Restore test settings and release input; stop only owned event
listeners/processes/sessions. Retain a compact source-controlled result record.

Run focused config/notification/codec/publication tests, supported PTY tests, pinned
formatting and strict Clippy, a minimal-feature compile/check, then the complete
application suite once the integrated source is stable. Re-run native cases affected
by subsequent changes. Finish with a local release build; implementation acceptance
does not imply publishing or changing the user's installed notification preference.

## Definition of done

The canonical channels list and inheritance are deterministic; the removed alpha
API produces actionable migration errors; privacy and
eligibility apply consistently; selected channels deliver independently; terminal
intents are byte-bounded before admission and frames are sanitized and
renderer-owned; terminal-only mode never invokes Ode's native permission broker;
existing desktop activation still passes. Ghostty, local Rex
and actual remote Rex routing have measured evidence, with click, focus, multi-client
and unavailable-platform limits stated accurately. Independent review has no
blocking finding, documentation matches the implemented interface, and the tested
release can be built locally.

## Independent plan review

An independent agent reviewed this draft against the current configuration,
publication and live-preference code on December 19, 2026. It found no P0/P1
architectural blocker and identified four P2 contract gaps: pre-enqueue byte
bounds, the process-wide final preference authority, inspection through the old
API, and the distinction between Ode's permission broker and terminal-owned OS
permissions. The revised draft addresses these and, following the alpha API
policy, removes compatibility aliases in favor of a single channels API and an
explicit migration diagnostic. Targeted independent re-review confirmed all four
findings are closed and found no remaining implementation-plan blocker. The plan
has since been implemented and independently reviewed without a code blocker.
N0 proved local and actual remote Rex protocol receipt; real OpenTUI output,
lifetime and privacy contracts have automated coverage. Native banner, focus/click,
Ghostty and broader desktop acceptance remain open gates in the result record.
