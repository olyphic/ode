---
kind: implementation-results
status: in-progress
---

# Live notification activation implementation

Work started December 10, 2026, from `4e8abe1` plus the existing uncommitted
notification-delivery, new-DM and dependency-tooling changes. This record separates
source/unit acceptance from native foreground acceptance. The
[activation plan](../../planning/notification-activation.md) remains active.

## Implemented shared behavior

An application-owned bounded service keeps opaque notification IDs and stable
registry/account IDs, room/event IDs and thread scope. It admits at most 128 native
records and 64 concurrent delivery requests, expires records within 24 hours,
serializes native submission and retains a latest-value activation latch. Native
callbacks retain weak sinks, not SDK clients, settings or unlocked vault leases.
Accepted activation survives later close/expiry; logout/removal invalidates it.
Retired workers cannot create new records, while account switching preserves
already-created eligible notifications. Explicit admitted reads request dismissal;
merely destroying an account-local handle does not perform native calls.

The coordinator survives replacement chat/login apps. It uses ordinary account
selection/unlock and draft saving, waits behind blocking dialogs and queued sends,
and cancels the pending request if its unlock is cancelled. Stable account identity
and joined membership are revalidated before navigation. Known events/threads use
the existing correlated reference-focus/history loader. Unknown scope falls back
to the room with a notice; unavailable messages do not claim successful focus.
A later room-only/scope-fallback click cancels an older pending focus even in the
same room. A separate durable latest-value foreground handoff cannot be erased by
UI acknowledgement of navigation.

Read admission is unchanged. In particular focused historical views remain
read-paused until ordinary live-view/read admission resumes. A read during native
permission/delivery is rechecked under the store lock before the resulting handle
is indexed; a late notification is withdrawn. This permits a brief initial banner
but prevents retaining an already-read notification until expiry.

## Platform ownership

- Linux: a direct optional zbus connection subscribes before Notify, validates the
  unique daemon owner/path/interface, scopes IDs to that owner, buffers bounded
  early signals, and carries activation tokens. Reused live IDs fail safely.
  Shutdown waits through the finite Notify deadline and withdraws returned IDs;
  known IDs close concurrently. Cleanup of a nonconforming daemon that withholds
  replies beyond the deadline remains best effort.
- macOS: the embedded signed helper is a persistent per-user/session broker. A
  private socket, peer UID checks and flock serialize ownership. Per-client opaque
  tokens, framed JSON bounds, disconnect/expiry/read close and final-owner idle
  shutdown preserve independent Ode owners. Exact Terminal/iTerm sessions are
  identified by captured local TTY; Automation is requested only on click.
- Windows: direct WinRT callbacks retain their registration tokens, use opaque
  per-worker groups/tags under Ode's stable sender, preserve timed-out history,
  and remove only owned history. A verified console/Terminal owner-chain HWND is
  captured, restored and requested separately from navigation. A build-time embedded
  GUI-subsystem COM helper grants only the validated live producer permission,
  then returns before its raw WinRT callback requests foreground. Real banner and
  history clicks now pass on the measured Windows Terminal window; see the
  [foreground follow-up](notification-activation-windows-foreground.md).

Remote or multiplexed Linux/macOS sessions do not guess another terminal window.
The installed Ubuntu Ptyxis version exports only a profile UUID, which cannot
identify a tab. GNOME Terminal's captured screen UUID provides the native test
contract; future Ptyxis with a tab UUID has a separate supported request path.
KDE, iTerm and other terminal hosts have not been natively accepted in this run.
Cold reopening after Ode exits remains out of scope.

## Verification completed

- Final host workspace rerun: 1,312 passed, zero failed, 87 ignored, including the
  same-room supersession regression. The initial run's SQLite image-cache
  `table kv already exists` failure passed in isolation and in the full rerun;
  both runs remain in the Windows follow-up evidence.
- Strict workspace Clippy, no-default-features binary check and pinned nightly
  formatting passed. The final workspace lint also passed after the focus-cancellation change.
- Shared lifecycle tests: six passed, including full ingress, accepted-click/close
  races, generation revocation, bounded capacity and interruptible permission waits.
- UI notification tests: four passed, including draft preservation, thread focus,
  stale completion rejection and modal deferral.
- Deferred native delivery/read race: passed.
- Mac broker tests: four passed, including actual native protocol-only two-owner
  routing and final-owner exit. This does not prove visible UN callback routing.
- Linux native tests: ten notification tests and two terminal-capture tests passed.
  A private D-Bus daemon exercises early token/action/close, ID collision and a
  three-second delayed Notify reply during shutdown. Native strict Clippy passed.
- Windows native compilation, two pure adapter tests, real same-AUMID/two-worker
  history isolation and scoped shutdown cleanup passed. This is two workers, not
  proof of two independent application processes.

## Ubuntu native acceptance

Ubuntu 26.04.1, GNOME 50.1 Wayland, GNOME Terminal 3.58, ARM64. Dedicated
`@ode-peer:matrix.example.org` received encrypted messages from `@ode-test:matrix.example.org` on Windows.
A second encrypted private control conversation contains only those test accounts.

B1 source snapshot: `4e8abe1-click-a261cd3c5dcb`, 958 transferred files verified.
Binary SHA-256:
`350aaa3f42681f358f27ee69c18b991b2dddfd96263a49f11e2351d4f83fbeaa`.

1. With a control-room draft entered and the originating GNOME Terminal minimized,
   message `Ubuntu notification click acceptance 05` produced a visible banner.
   Clicking the actual banner restored and focused that exact window, selected the
   DM and highlighted the message. Returning to the control room preserved its draft.
2. With another GNOME Terminal window in front and the Ode window minimized,
   message `Ubuntu history notification acceptance 06` was allowed to leave the
   banner. Clicking its history entry restored the originating Ode window ahead
   of the unrelated terminal and highlighted the correct DM message. The GNOME
   history popover remained open and was manually dismissed for the final screenshot.
3. Foreground request outcomes were `ExactSessionRequested` at
   `19:03:52.794926Z` and `19:06:35.695558Z`. Read receipts stayed paused throughout
   focused historical viewing. Returning to live messages sent an admitted receipt
   at `19:09:36.327719Z` for `$PuRbXf3cfY0FliRjeEr_Xd2046tLUdl6mzwCKueGlVY`.

B2 adds only the Linux remote/multiplexer guard and its tests to B1 production
behavior: `4e8abe1-click-ee0d4ed3fc30`, 958 file hashes verified, native build passed.
Binary SHA-256:
`d28d469458c6e63fed7962dc2fa6ccb19e56830b4e5fa233886df98d91825ed6`.
The B1 process was retained during the separate B2 build; do not describe B1's
native screenshot sequence as a click test of B2 bytes.

The pre-Mac source snapshot `4e8abe1-click-4b79843d7dfa` includes the subsequent
same-room focus-cancellation fix. All 962 transferred file hashes were verified,
and its Ubuntu native build passed. Binary SHA-256:
`b2d40aeac0187ddb8019803e8f61e82c9bd6bb1854b9909f38ed8d4cbf5e461b`.
The tested B1 process remains running; the final binary is available for its next
launch. Native B1 evidence is not represented as a test of final artifact bytes.

Local ignored evidence under `target/macos-notification-test/` includes
`activation-source-b1/`, `activation-source/`, workspace/focused/lint logs,
`ubuntu-activation-request-evidence.json`, and screenshots 14–20. Screenshot 16
shows the banner result; 17 shows the preserved draft; 19 shows the immediate
history result including the remaining OS popover; 20 follows manual popover dismissal.
The extra unrelated control terminal was closed after testing.

## Mac native testing after unlock

The user unlocked the VM and the staged build was launched. A real encrypted
message's history click opened the correct DM/message and preserved the control
room draft, but initially matched a stale ended Terminal window. Several ended
tabs retained `/dev/ttys001`, reused by the live Ode process. This disproved the
old script's first-match success result.

The revised script requires one live busy/process-bearing match, snapshots a
stable window ID before mutations, rejects ambiguity, and verifies restoration,
selected TTY and foreground state before reporting success. Native direct-script
regression passed. Rebuilt snapshot `4e8abe1-click-0851c2286677` passed its focused
test and strict Ode Clippy; binary SHA-256:
`d2f11efe09d70e82b995d75eb482cf7c4d32133307350f919c028032a010f10c`.
Its real history click for message 11 restored the originating window 229,
selected the correct DM/message and preserved `Mac final draft stays here`.
Readback confirmed Terminal frontmost, window 229 unminimized and selected TTY
`/dev/ttys001`; activation logged `ExactSessionRequested` at `21:34:01.798636Z`.
The remaining Notification Center panel was manually dismissed for readability.

A persistent banner test from System Settings then exposed activation ordering:
activating Terminal after reordering raised its previous window over Ode. The
strict readback correctly reported failure at `21:35:59.526233Z`.

The final script activates Terminal first, waits for application foreground, then
restores/selects/orders the stable window and verifies it. Snapshot
`4e8abe1-click-e83f41d93132` (963 files), binary SHA-256:
`27144f5dec0b4a3ef91bd24b8bf04eb614d4da52aa5bb8200464f23cbb05c8dc`.
The corrected native cross-application probe and real persistent banner 13 passed
from System Settings to minimized origin window 246. The log records
`ExactSessionRequested` at `21:39:16.380663Z`. The unsent control-room draft survived.

The per-app alert style was temporarily changed from Temporary to Persistent for
that test, then restored and verified selected Temporary. A fresh normal temporary
banner 14 also passed: the actual body click restored/focused window 246, selected
the DM and targeted message, and logged `ExactSessionRequested` at
`21:40:29.980384Z`. Readback confirmed Terminal frontmost, window 246 unminimized
and selected TTY `/dev/ttys001`. The global mirroring/sharing notification
preference was inspected, not changed. Earlier temporary-banner automation misses
were not counted as successful clicks.

On these same final bytes, message 15 was allowed to leave its temporary banner.
With another Terminal window frontmost and Ode minimized, its Notification Center
body click restored/focused origin 246 and opened the correct DM/message.
`ExactSessionRequested` was logged at `21:41:31.464027Z`. The OS history panel
remained open and was manually dismissed for the readable result screenshot.
Returning to the control room preserved `Mac verified draft stays here`.
Original Temporary style was rechecked after testing; only this run's two ended
replacement Terminal windows were closed. The final test client remains running.

Evidence includes screenshots 21–39, `macos-activation-native-evidence.json`, `terminal-restore-regression.json`,
`terminal-restore-crossapp-regression.json`, native build logs and focused/lint
logs. Screenshot 35 shows the final normal-banner result; screenshot 33 shows
the preserved draft after the earlier final-build persistent-banner click.
Screenshots 36/37 show history before/immediately after activation; 38 follows
manual panel dismissal; 39 shows draft preservation after history activation.
The final focused Mac test, strict Ode Clippy and pinned formatting checks passed.

## Windows native acceptance

The [Windows foreground follow-up](notification-activation-windows-foreground.md)
records the corrected post-return grant sequence and final production proof.
Build `4e8abe1-click-457a5995a61c` has 973 verified source files; binary SHA-256
`575302a4eee21548454ec12decf66f770a3370f1ebd11c30d68adaf0ecf88145`
(111,155,200 bytes). Real encrypted banner 16 and history 17 body clicks restored
and foregrounded the minimized originating Windows Terminal ahead of Explorer,
selected the correct DM/message, and preserved the control-room draft. The helper
was absent after idle before the history click, exercising fresh helper activation.
Native focused tests passed five/zero failed/one ignored; strict Windows and host
workspace Clippy passed. Original DND-on and five-second duration were restored.

Earlier denied requests and inside-COM EXE/DLL probes remain historical evidence;
they did not test the successful receiving-process foreground request after COM
returned. They no longer describe current measured Windows support.

## Remaining native gates

Cross-account unlock/draft acceptance, multiple independent live owners, KDE and
iTerm remain open. Windows Terminal support identifies its originating host
window, not an inactive tab. Native Ubuntu and Mac results above belong to their
recorded artifact hashes; they are not reruns of final Windows snapshot bytes.
Do not mark N7 or the plan complete from this measured three-platform subset.
