---
kind: plan
status: active
---

# Desktop notification activation

Clicking a notification should open its account, room and message in the Ode
instance that created it. macOS, Windows, GNOME and KDE share navigation semantics
and use native delivery adapters. Bringing a particular terminal window or tab
forward is a separately reported capability; successful navigation must not be
reported as successful foreground activation.

Implementation is in progress from base `4e8abe1` plus the existing uncommitted
work. The [implementation record](../history/results/notification-activation-implementation.md)
separates source/tests from native results and exact artifact hashes. Real
banner/history navigation, foreground and draft preservation have been measured
for Apple Terminal, GNOME Terminal and Windows Terminal on the recorded builds.
The [Windows foreground follow-up](../history/results/notification-activation-windows-foreground.md)
records the successful production post-return COM grant path, superseding the
earlier inside-COM foreground failures.

The original [Windows probes](../history/results/notification-activation-windows-probes.md)
and [Ubuntu probes](../history/results/notification-activation-linux-probes.md)
remain historical N0 evidence. Independent multi-owner routing, cross-account
unlock/drafts, KDE, iTerm and remaining packaging/support gates are still open.
No broad N7 completion is claimed.

## Release scope and behavior

The first release handles notifications while their originating Ode process is
running. Reopening after process exit is a separate launch milestone below.
Notifications remain opt-in through the existing Lua settings. Preserve current
Matrix mute/mention filtering, startup timestamp filtering, preview policy,
visible-room suppression and terminal bell behavior.

| Situation | Required behavior |
| --- | --- |
| Ordinary click | Request terminal activation, select account and room, resolve and highlight the message |
| Message outside the current window | Use existing cache-first focused-history loading and bounded retention |
| Thread reply | Resolve its thread root, open that thread and focus the reply; unresolved scope falls back to the room with an explanation |
| Deleted or unavailable message | Open the room and report the failed message lookup without claiming it was found |
| Locked account | Retain the target through the normal unlock flow; cancel discards that request |
| Removed or logged-out account | Report the unavailable account; do not silently authenticate or recreate it |
| Existing draft | Preserve text, attachments and account/room draft ownership |
| Blocking modal or security prompt | Retain one pending target until ordinary navigation is allowed; never dismiss the prompt automatically |
| Another click | The most recently accepted click supersedes earlier pending work |
| Duplicate callback | Navigate at most once for the same notification |
| Unsupported or denied foreground request | Complete navigation and expose the separate activation outcome |
| Unknown, expired or retired notification | Ignore without navigating to an inferred account or target |

Clicks do not send messages, create DMs, automatically join rooms or bypass read
admission. Existing read receipts depend on actual foreground/view state, not on
OS activation requests or on accepting a notification click.

## Current integration points

- `src/notifications.rs` filters Matrix events, formats previews and dispatches
  native notifications. Keep policy and formatting here; extract native ownership.
- `src/base.rs::fully_read` drops notification handles after admitted read progress
  reaches their associated events. Preserve read-admission semantics and
  `event_id()`, but distinguish explicit read dismissal from account-store teardown.
- `src/frontend/mod.rs::launch_inner` owns account transitions and saved drafts;
  `chat` currently constructs a new AppProxy for each chat session.
- `src/frontend/login.rs::authenticate` owns restore/unlock/account selection.
  The activation coordinator must remain alive across these screens.
- `src/frontend/message_details_ui.rs::start_reference_focus` and
  `Intent::FocusEvent` provide correlated message resolution and focus.
- `src/account_registry.rs::StoredAccount::id` is stable; account nicknames and
  storage aliases are not substitutes for registry identity.
- `src/backend/publish.rs` defines the existing bounded backend mailbox. Keep its
  contract and account ownership intact; application activation outlives workers.
- `src/frontend/attachment.rs` temporarily initializes AppKit for modal file
  picking. OpenTUI does not otherwise pump the Cocoa run loop.

Do not reuse the existing Matrix-link resolver blindly: its user-link branch can
create a DM. Notification targets use validated room and event IDs, never aliases
or public links that introduce account guessing or implicit creation.

## Shared service and interfaces

Add `src/desktop_notifications/{mod,linux,windows,macos}.rs`, an application
activation coordinator and `src/terminal_activation/` adapters. Backend services
must not import OpenTUI. Native callbacks publish typed records rather than
directly changing UI state or acquiring account locks.

Freeze these concepts before platform implementation:

| Type | Contract |
| --- | --- |
| NotificationId | Opaque per-instance token; never a native platform ID |
| NotificationTarget | Registry identity, stable account ID, room ID, optional event ID and thread scope: main, known root or unresolved |
| NotificationPresentation | Permitted summary/body/sound, separate from navigation data |
| NativeResponse | Activated, dismissed, failed, capability change; bounded metadata only |
| ActivationRequest | Notification ID plus request generation |
| TerminalActivationOutcome | Exact session requested, host requested, unsupported, denied or failed; observed foreground success recorded separately when verifiable |
| DismissalHandle | Lightweight reference for explicit admitted-read cleanup; destruction on worker/store retirement alone does not dismiss |
| NotificationProducer | Revocable account-session generation authorizing notification creation without retaining a worker or unlocked settings |

The application owns a bounded NotificationId-to-target table. Native callbacks
capture opaque IDs and weak/bounded sinks only, without settings, vault leases,
SDK clients or unlocked credentials. Account identity is revalidated before
navigation and after authentication. Logout invalidates the account's records;
switching to another account preserves eligible application-owned records without
retaining the old worker, store or vault lease.

Issue each authenticated account session a revocable producer generation. Check
it when admitting Show, including after asynchronous formatting/member lookups.
Ordinary worker retirement revokes further production while preserving previously
eligible records. Logout/removal revokes production and cancels existing records
and pending activation atomically. Reject late Show calls from retired generations,
including after signing in again under the same stable registry account ID.

Initial bounds: 128 active notifications per instance, one pending navigation,
64 native event slots, 16 KiB maximum protocol frame and a 24-hour maximum record
lifetime. Verify these values against native probes and account for every queue;
do not create an unbounded side channel when ingress is full. Terminal callbacks
are finite; dismissal and activation ordering must preserve an already accepted
click. Native expiry, history retention and service expiry are distinct events.

Apply the 16 KiB limit to the complete serialized UTF-8 frame, including JSON
escaping, envelope and identifiers. Reserve space for intact protocol fields and
tokens, then shorten permitted summary/body at grapheme boundaries within the
remaining byte budget; if one grapheme cannot fit, omit it. Never truncate IDs or
serialize oversized intermediates. The current 5,000-grapheme notification limit
is not a byte bound. Preflight encoded size with bounded work and return a
controlled error if required metadata itself cannot fit; a long valid preview
should otherwise deliver shortened text rather than fail helper delivery.

Accept activation atomically: resolve and validate its target, mark the notification
activated and copy the immutable target into the single pending-navigation latch.
Later dismissal, expiry or record eviction cannot erase that accepted request;
account logout/removal still invalidates it at navigation admission. The latest
accepted activation replaces the latch. Closure never replaces activation. Native
callbacks cannot block on a full ingress: coalesce closure/diagnostic records and
reserve a wake-up for the activation latch rather than dropping accepted clicks.
Test full-ingress click/close races and mailbox replacement explicitly.

Keep the authoritative read-dismissal index application-owned and bounded by the
active notification table. Explicit admitted-read progress requests dismissal;
generic DismissalHandle destruction during account-store teardown only releases
the local reference. If an account-local index remains, bound and prune it on
service retirement so evicted records do not accumulate stale event IDs/handles.
Cleanup under existing account-state protection must not perform synchronous
native calls, blocking sends or acquire service locks that can call into account/UI
state. Record requested dismissal through bounded authoritative state and a
nonblocking wake; a full wake queue must not lose the close request.
Explicit logout/removal cancels both notification records and pending activation
for that account; revalidate after unlock to prevent unintended session recreation.

Eviction/expiry must also withdraw the corresponding native notification where
supported. If a platform cannot withdraw it, the stale click must safely fail.
No visibly retained notification may accidentally route through a reused ID.
Shutdown cancels listeners, removes native callbacks, closes resources and joins
owned execution within a bounded deadline. Avoid a blocked thread per toast.

## Navigation lifecycle

The coordinator owns pending navigation while individual UI applications and
account workers are replaced:

```text
received -> target validated -> account selected/unlocked
         -> account ready -> room selected -> event resolved/focused -> settled
```

Every asynchronous operation carries the current activation generation. Ignore
late account, room and event results from superseded generations. Preserve the
existing per-view request validation in addition to the application generation.

Bind the coordinator to each active chat/sign-in AppProxy and unbind on teardown.
Retain pending work across mailbox replacement without retaining the old proxy
or worker. Define a bounded wake/retry mechanism so a full mailbox cannot silently
lose the only wake-up for an accepted click. Cancelled authentication, account
removal and shutdown settle the request explicitly.

Use normal account switching and draft saving. Queue behind blocking modals and
resume at a common modal-close/navigation-admission seam. Check room membership
before selection. Reuse reference focus with notification-specific loading/error
text, and fall back to the room when event lookup fails. Do not introduce another
timeline cache or loosen existing history retention limits.

Capture a known thread root from the Matrix event when available; do not treat
missing thread metadata as proof of main-timeline scope. Resolve unresolved scope
through bounded cache-first event lookup before choosing ViewKey. A known reply
uses ViewKey.thread and event_focused_in_thread, not main-room focused history.
Revalidate the resolved room/root/event relationship and activation generation.
If scope cannot be established or the reply/root is unavailable, open the main
room with a precise explanation rather than claiming the message was focused.
Use existing retention and receipt scopes; add no implicit room join or unbounded
thread fetch.

## Linux adapter

Use a direct optional target-specific `zbus` dependency under `desktop`; version
5.19.0 is already transitively locked. One service connection owns subscriptions
installed before `Notify`. Query `GetCapabilities`, and offer the default action
labelled “Open message” only when supported.

Correlate native u32 IDs with application tokens. Validate signal sender, object
path and interface against the current notification daemon. Retain the optional
ActivationToken for the corresponding notification and consume it on activation.
Bound token size; never attach a late token to a reused ID. Account for signals
that precede the Notify reply. Daemon ownership changes/disconnects invalidate
native mappings; reconnection must not replay old IDs.

Native identity is the pair of daemon unique owner/generation and notification ID.
Send Notify to the verified unique owner, rather than allowing a well-known-name
replacement to receive a call intended for the previous daemon. Preserve safe
plain-text preview semantics when calling D-Bus directly; arbitrary message text
must not become desktop notification markup.

Serialize Notify calls per Linux service. Continuously poll the preinstalled
stream and retain a bounded early-signal buffer only while a Notify reply is
pending, scoped to the daemon's unique owner/generation. After its reply, replay
matching-ID signals in observed order and discard unrelated unknown IDs. On
buffer overflow, fail that delivery safely, withdraw any notification whose ID
becomes known and report a bounded diagnostic. Include token, click and close
all arriving before the reply, and daemon restart during an in-flight call.

The pinned notify-rust async response API preserves body clicks and is cancellable,
but subscriptions are installed after Notify and do not expose activation tokens.
Its current source also has weaker signal matching and setup unwraps. Use direct
D-Bus ownership rather than another per-notification waiting task.

The [desktop notification specification](https://specifications.freedesktop.org/notification/latest-single/)
defines actions and activation tokens. Tokens authorize an activation request;
they do not identify a terminal window or tab.

## Windows adapter

Use a direct optional target-specific `windows` dependency, with version 0.62.2
already transitively locked. Required WinRT features initially include
`Data_Xml_Dom`, `Foundation`, `UI_Notifications` and `Win32_System_WinRT`.
Choose additional Shell/COM features after the identity-registration probe.

One owned MTA thread initializes WinRT, creates a ToastNotifier under Ode's AUMID,
builds XML through DOM APIs and registers Activated, Dismissed and Failed handlers
before Show. Retain each toast and event-registration token. Forward finite typed
events to the shared service; remove handlers and hide notifications on teardown.
Late callbacks must still pass service generation/record checks.

Give each toast a bounded opaque tag and per-instance group. Hide removes the
on-screen toast, but expiry, eviction, read dismissal, logout and shutdown also
need targeted notification-history removal using tag/group/AUMID. Never clear
all Ode history, which would affect other instances. Align OS ExpirationTime with
service expiry. Dismissed(TimedOut) means the banner disappeared, not necessarily
that its notification-center entry is gone; retain action eligibility and callback
ownership while that entry is eligible. Native acceptance must click an entry in
notification center after the banner times out. See
[ToastNotifier.Hide](https://learn.microsoft.com/en-us/uwp/api/windows.ui.notifications.toastnotifier.hide)
and [notification history removal](https://learn.microsoft.com/en-us/uwp/api/windows.ui.notifications.toastnotificationhistory.remove).

Body activation and an explicit Open message action both navigate; dismissals and
unknown actions do not. Do not use notify-rust's compatibility `wait_for_action`:
in the pinned Windows adapter it maps body-click Default responses to closure.
Its typed waiter preserves Default but blocks on a private receiver without a
public cancellation/timeout API. Direct WinRT avoids per-toast blocked threads.

Choose a stable AUMID and implement proper per-user registration. Existing Ode
sets appname but not app_id, causing the pinned library to use its PowerShell
fallback. Do not preserve that fallback as Ode's identity. The documented desktop
registration path uses a Start Menu shortcut with System.AppUserModel.ID;
setting a process AUMID alone is not equivalent. See
[Microsoft AUMID setup](https://learn.microsoft.com/en-us/windows/win32/shell/enable-desktop-toast-with-appusermodelid).

Installed registration belongs to installer/uninstaller. Portable/development
registration must be explicit and tied to the executable location. Unregister
only resources still owned by that installation. Resolve competing-install,
moved-executable and stale-shortcut behavior before acceptance. Config discovery,
headless commands and tests must never mutate registration.

Before freezing multi-instance ownership, test two live processes sharing this
stable AUMID, with distinct instance/group/tag ownership. The current disposable
harness gives each session a different AUMID, which cannot prove that contract.
Also treat a first-run notifier.Setting 0x80070490 as unknown: Windows probes showed
successful delivery followed by Enabled after the initial query failed. Do not
block first Show or infer permission denial from that query alone.

## macOS adapter and helper

Build a small Objective-C helper application using Foundation, AppKit and
UserNotifications, with a retained delegate and its own main run loop. Use one
stable CFBundleIdentifier and LSUIElement identity. Compile at development setup
or packaging time, never at Ode runtime. The helper owns native notification
permission and callback handling; Ode owns targets and navigation.

Startup, Hello, diagnostics and probe mode never request authorization. Freeze
the prompt policy in N0: permit a request only for the first enabled delivery
under documented UX or an explicit test action, and report undetermined versus
denied distinctly. Configure CustomDismissAction on native categories when using
dismissal responses; keep expiry/retirement cleanup regardless.

Important correction to the initial draft: pinned notify-rust legacy `show()`
returns a lazy unsent handle. Dropping it sends asynchronously, while consuming it
through `wait_for_response` sends synchronously. Waiting does not inherently
duplicate an already delivered notification. The unresolved issue is its native
event-loop ownership, not an assumed duplicate send.

Gate helper process topology with a native two-instance probe. A stable app
identity may route activation to another helper process sharing that identity.
Until independent-child routing is proven, use a single helper broker per user
GUI session, with distinct per-Ode connections. Avoid one bundle ID per launch.

Use bounded, versioned JSON frames for Hello, Show, Close and Disconnect, and
Ready, Delivered, Activated, Dismissed and Error responses. Native identifiers
contain opaque owner/notification tokens only. Authenticate current-user peers
through a private Unix socket directory and peer UID, validate ownership, refuse
symlink/endpoint collisions and detect incompatible live brokers. Only remove a
stale endpoint after checking that another service does not own it.

Namespace broker endpoints by user and GUI session. Serialize broker startup,
final-disconnect shutdown and connection admission so a new client cannot race
shutdown into two helpers sharing one app identity. A lifecycle lock and verified
handshake must distinguish a draining broker from a stale endpoint.

Each connection can close only its own notifications. Disconnect retires its
records; final disconnect initiates bounded broker shutdown. Explicit service
expiry remains necessary because disappearing notifications do not always yield
a dismissal callback. Always complete native response callbacks promptly.

If N0 proves inherited pipes safely route all callbacks for simultaneous helper
processes, they can replace the broker and eliminate discoverable endpoints.
Do not implement both transports speculatively. The
[Apple notification delegate](https://developer.apple.com/documentation/UserNotifications/UNUserNotificationCenterDelegate)
provides the response callback; bundle launching, signing, permissions and
multi-instance behavior require native evidence.

## Terminal activation

Capture host/session identity at startup. Never select the frontmost terminal at
click time, use window-title matching, simulate keypresses or default to a most
recently used window. Report activation outcomes independently of navigation.
Many APIs acknowledge only a request. Report requested rather than activated
unless observed foreground and session selection can actually be verified.

| Host | Current measured support and remaining gate |
| --- | --- |
| macOS Terminal.app | Measured live-process banner/history navigation and exact originating-window/session restoration with TTY-reuse checks and Automation permission; see recorded native artifacts |
| iTerm2 | Native exact-session and automation acceptance still required |
| Traditional Windows console | Capture a visible real console HWND, revalidate, restore if minimized, request foreground; preserve denied result |
| Windows Terminal | Measured originating-window restore/foreground and banner/history navigation: verify the captured pseudoconsole owner chain and Windows Terminal process; separate COM helper grants the live Ode producer before its raw callback requests foreground. No inactive-tab selection guarantee |
| KDE Konsole | Investigate captured D-Bus service/window/session identifiers and activation token propagation; verify exact target |
| GNOME Terminal | Measured banner/history navigation and originating-screen activation through captured service/screen UUID on GNOME Wayland |
| Ptyxis | Exact activation requires a tab UUID; installed profile-only version is unsupported for foreground. Native tab-UUID acceptance still required |
| SSH, tmux, screen and embedded terminals | Navigation works in the originating process; no foreground or exact-pane guarantee in this release |

Under a pseudoconsole, GetConsoleWindow can return a non-displayed message-only
window. See [Microsoft console documentation](https://learn.microsoft.com/en-us/windows/console/getconsolewindow).
On the tested Windows build, PseudoConsoleWindow reported IsWindowVisible true.
Visibility alone cannot authorize a foreground request. Traditional-console support
must verify an attached visible root ConsoleWindowClass. The measured Windows
Terminal path additionally verifies the pseudoconsole's root owner, native hosting
class and executable before requesting that exact host window. Its embedded
GUI-subsystem COM helper validates a private per-worker lease, grants only the live
producer permission, and returns before the producer's retained WinRT callback
requests foreground. Native banner/history tests observed the actual foreground
window and helper idle exit/relaunch. Denial remains a separate reported outcome.
Windows Terminal CLI window/tab-index targeting does not establish a stable
WT_SESSION-to-tab mapping; host-window support does not promise inactive-tab
selection. GNOME Terminal's separate measured screen-UUID path and other terminal
limits are recorded in the implementation evidence.

If a dedicated terminal launcher becomes necessary, scope its installation,
window identity and lifecycle explicitly in N6. Do not promise universal exact-tab
activation as a requirement that public terminal interfaces cannot satisfy.

## Configuration and diagnostics

Preserve notification defaults and Lua profile semantics. Enabled notifications
gain activation without another enable flag. Add terminal configuration only when
a proven adapter needs it; do not introduce arbitrary shell execution as fallback.

Provide a diagnostic command/screen showing effective enablement, backend and
permission state, action capability, helper/registration availability and separate
terminal capability. A synthetic test-notification action must be explicit; config
inspection does not display notifications or request native permission.

Native delivery success means submission succeeded, not that a banner appeared.
Document permission denial, quiet modes, missing session bus, missing helper and
unregistered portable Windows installations with actionable diagnostics. Keep
account/message content out of activation logs and transport metadata.

## Packaging and feature builds

- Package the macOS helper bundle, plist/resources and matching executable
  architecture with deterministic resource discovery. Sign consistently in signed
  releases. Match the deployment target to Ode and verify it with the architecture
  and plist identity. Probe unsigned development behavior and helper relocation.
- Add explicit Windows application identity registration and owned removal;
  current exe/tgz artifacts have no installer registration infrastructure.
- Keep Linux desktop-entry identity, icon and notification hints consistent.
  Revisit StartupNotify=false only with tested activation behavior.
- Extend binaries/release workflows and `tests/test-driver/src/package.rs` to
  verify helper/resource presence and exact artifact identity, not only ode bytes.
- Update PACKAGING.md, development setup, interface/Lua guidance and man pages as
  appropriate. Do not register a system-wide Matrix URL handler for this feature.
- Default desktop builds and `--no-default-features` builds must compile; the
  latter retain bell support without native helper/registration initialization.

## Delegation and integration

The root agent owns the shared contract, application coordinator, file ownership,
dependency/lockfile edits, integration, serialized builds and acceptance record.
Three platform agents own Linux, Windows and macOS adapter work respectively.
Platform agents propose dependency edits to root instead of editing Cargo files
concurrently. The macOS owner also owns helper sources; root coordinates packaging
changes with existing uncommitted tooling work.

Freeze interfaces and N0 decisions before concurrent implementation. Use disjoint
files or fresh worktrees from the current integration base; do not reuse historical
feature worktrees. Preserve all existing dependency-tooling changes. One coordinator
owns native setup and Cargo builds in a shared target directory. Agents may review
and write disjoint source concurrently. Review integrated lifecycle and navigation
across adapter boundaries before acceptance.

| Slice | Owner | Deliverable | Gate |
| --- | --- | --- | --- |
| N0 | Root and platform owners | Disposable native click/identity/terminal probes, frozen interfaces and support matrix | Measured decisions for macOS helper topology, Windows identity and each foreground adapter |
| N1 | Root | Shared service, identities, bounded ownership and fake adapter | Deduplication, expiry, backpressure, cancellation and shutdown regressions |
| N2 | Root | Application navigation and authentication continuation | Correct account/room/event, stale-result fencing, modal/read/draft safety |
| N3 | Linux owner | D-Bus adapter and isolated protocol fixtures | Immediate signals, token ordering, daemon restart and spoof rejection |
| N4 | Windows owner | WinRT adapter and application registration | Body/action callbacks, explicit identity, callback removal and portable lifecycle |
| N5 | macOS owner | Native helper, protocol and resource layout | Native callbacks, two-instance ownership, bounded teardown and permission behavior |
| N6 | Platform owners and root | Proven terminal adapters and honest diagnostics | Correct two-window/session target or explicit unsupported/denied capability |
| N7 | Root and cross-reviewers | Packaging, guides, integrated checks and acceptance record | Real platform evidence for every support claim |

N1/N2 can proceed with a fake adapter after the contract freezes. N3/N4/N5 can
proceed independently against that contract; terminal adapters follow their probes.
Record any scope reduction explicitly rather than silently accepting a mock path
as a native feature.

## Validation and acceptance

Shared regressions cover bounded records/queues, stable account IDs, duplicate
callbacks, expiry, closure races, late results, logout/removal, account replacement,
cancelled unlock and shutdown. UI tests cover historical/unavailable events,
drafts and attachments, modal deferral, superseded clicks and read-admission safety.
Retain existing notification preview, filtering and bell tests.

Required shared cases include a notification surviving an ordinary account switch
and old-store destruction, explicit admitted-read dismissal, bounded/pruned
account-local handles, delayed Show after logout/removal, and a retired producer
attempting Show after same-account sign-in. Test both loaded and uncached thread
replies, thread-only replies, unknown scope, unavailable/redacted roots or replies,
and a newer click superseding thread-scope resolution. Verify that ordinary room
targets still use main history and thread focus never advances main read state.

Protocol tests cover emoji, long combining sequences, JSON escape-heavy text and
long summaries at and beyond the serialized-frame limit. Check complete frame
size, valid UTF-8, intact tokens/IDs and shortened preview delivery; oversized
required metadata must fail without partial delivery or oversized allocations.

Linux protocol tests use a private dbus-daemon and fake notification server in a
disposable Linux environment. Include signals before Notify reply, spoofed sender
and path, token association, unsupported actions and owner restart. A local Docker
runtime is available; a real GNOME/KDE desktop is a separate native gate.

Windows native tests verify a registered Ode sender, body/button activation once,
notification-center history versus banner timeout, dismissal/failure, bounded
teardown, callback removal, competing installations and moved portable executables.
Cross-compilation can prove API compatibility, not toast delivery or focus.

macOS tests cover protocol bounds, peer/instance ownership, crash/restart, stale
endpoints, bundle identity, architectures and permission-free probe mode. Native
acceptance uses synthetic content in a dedicated desktop session for grant/deny,
body/action clicks, simultaneous Ode instances, helper teardown, and file-picker
compatibility. Do not trigger personal notifications or access personal credentials.
Test whether body/default activation brings the helper itself forward, and ensure
unsupported terminal activation does not leave an invisible agent foreground.

The native support matrix includes macOS Terminal.app/iTerm2, Windows console and
Windows Terminal, GNOME Wayland and KDE Wayland with selected hosts. Record X11
separately if claimed. Every foreground claim needs multiple Ode instances and
multiple windows of the same terminal. Support tiers may legitimately differ.

Run workspace tests, strict workspace Clippy, pinned formatting, the affected
native terminal scenarios and disposable Matrix integration against the integrated
source. Serialize native setup and builds. Use isolated HOME/XDG roots, synthetic
accounts and disposable passphrase stores. No test may change personal keychains,
OS registration or notification permissions implicitly.

Write an acceptance record containing exact revision, commands, named scenarios,
artifacts, package identities and unresolved platform/terminal limits. N7 is not
complete until required native checks run on their actual platforms. Configured
CI, source inspection and cross-compilation are not substitutes.

## Reopening after process exit

Implement separately after live-instance activation is accepted. Define a minimal
bounded activation record, expiry, registry identity and privacy policy; never
persist credentials or notification bodies. macOS and Windows need real native
launch activation. Linux standard notification actions alone do not guarantee
relaunch after the originating client exits, so choose and validate a separate
launch-capable integration rather than assuming D-Bus actions persist.

Route to the existing account-store owner when present. Otherwise launch through
a supported terminal contract and resume normal authentication. Prevent duplicate
account-store ownership, simultaneous-launch races and stale-target account reuse.
Cold activation has its own packaging and native acceptance gates and is not
implied by completing N0 through N7.
