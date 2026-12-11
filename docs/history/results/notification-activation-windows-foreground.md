---
kind: implementation-results
status: completed
---

# Windows notification foreground follow-up

December 10, 2026. This follows the earlier
[Windows probes](notification-activation-windows-probes.md) and the shared
[implementation record](notification-activation-implementation.md).

## Reproduction corrected

The earlier native COM EXE and DLL probes requested foreground inside
`INotificationActivationCallback::Activate`. They granted the Terminal PID but
continued requesting foreground from the COM server. They did not exercise the
receiving process after COM returned, so their failures did not establish that
the supported foreground handoff was unavailable.

[Firefox's documented sequence](https://source.firefox.dev/docs/widget/windows/notification-server/index.html)
grants the live receiving process permission inside COM, returns, and lets the
in-memory toast callback handle activation. Its
[actual foreground call](https://github.com/mozilla-firefox/firefox/blob/main/widget/windows/ToastNotificationHandler.cpp#L901-L916)
is in that receiving callback. This motivated a discriminating native test;
callback timing is not presented here as a general Windows API restriction.

## Native comparison

Windows 11 ARM64; Windows Terminal 1.25.3131.0. A fresh Terminal target was
independently observed as HWND 131600, PID 10852, native class
`CASCADIA_HOSTING_WINDOW_CLASS`. These are test observations, never production
constants. VMPal's displayed application label is not the native window class.

| Comparison | Observation |
| --- | --- |
| Same Ode sender, protocol activation to Edge | Physical banner-body click restored minimized Edge and focused it above Explorer. |
| Separate COM server grants receiver; receiver targets its own GUI | After COM returned, retained raw `Activated` queued its UI thread; SFW returned true and the exact target remained foreground at 100 ms. |
| Same handoff targeting foreign Windows Terminal | Restored minimized Terminal above Edge; SFW returned true and foreground HWND matched at 100 ms. |
| Headless receiver, no HWND | Raw arguments were `open-message`; the same post-return handoff restored and focused the exact minimized Terminal. No receiver GUI was created. |

The standalone Rust probe is outside Ode's workspace at
`tools/notification-probes/windows/post-return-foreground/`. Logs include
process/thread IDs and COM entry/grant/return, raw callback, receiver-thread
request and observed foreground. Each comparison used its own disposable
AUMID/CLSID/shortcut. Those registrations and their scoped history were cleaned up.
The first attempted receiver launch was terminated with its parent command job;
it never showed a notification and is not counted as a native activation test.
Subsequent receivers ran as retained direct VMPal execution jobs.

Ignored evidence is under `target/windows-foreground-followup/`: screenshots
01–08 and `post-return-{own,terminal,headless}.log`.

## Production acceptance

The production helper grants only foreground permission to a validated live Ode
producer, then returns. Existing WinRT callbacks route the exact opaque launch
arguments to the application-owned account/conversation target. No synthetic input
or private Windows Terminal command protocol is involved. A private per-worker
lease validates producer PID, creation time, user SID, session and image path;
COM registration preserves foreign identities. The GUI-subsystem helper has no
window and disconnects retained COM proxies after its bounded idle period.

The final ARM64 production build reports `4e8abe1-click-457a5995a61c`.
All 973 transferred source-file hashes were verified. Binary SHA-256:
`575302a4eee21548454ec12decf66f770a3370f1ebd11c30d68adaf0ecf88145`
(111,155,200 bytes).

Real encrypted messages exercised both native paths on these bytes:

- Banner message 16: body click restored the minimized originating Windows
  Terminal (observed HWND 131600, PID 10852) ahead of Explorer, selected the correct
  DM and highlighted the message.
- History message 17: after the helper had exited and was observed absent, its
  Notification Center body click again restored and foregrounded the same origin
  and selected the correct DM/message. This also exercised helper activation after
  idle exit. Native monitoring observed no helper before the click, fresh helper
  PID 3532 from `23:22:26.013Z` through `23:22:35.860Z`, then no helper at
  `23:22:51.494Z` while Ode remained alive and its Terminal stayed foreground.
  The 220-sample record is `production-history-foreground.json`; it also verifies
  the approximately ten-second post-activation idle exit.
- Returning to the control conversation preserved the unsent draft
  `Windows final foreground draft stays here`.

Screenshots under `target/windows-foreground-followup/`:
`10-ode-real-banner.png`, `11-ode-banner-click-foreground.png`,
`12-ode-draft-preserved.png`, `13-ode-real-history.png`, and
`14-ode-history-click-foreground.png`.

Native focused tests passed: five passed, zero failed, one ignored. Strict Windows
Clippy passed; two pre-existing compiler `unused_mut` warnings remain. Host strict workspace Clippy passed. The final host workspace rerun
passed 1,312 tests, zero failed, 87 ignored. The first workspace run encountered
an SQLite image-cache `table kv already exists` failure; that test passed in
isolation and the complete rerun passed. Logs are retained alongside the native
evidence; the earlier failed run is not represented as passing.

Original Do Not Disturb-on was restored and visually verified. Notification
duration was restored and its native getter returned five seconds. The Edge
comparison toast was removed by its exact owned group/tag without changing Ode
sender registration.

## Limits

The measured capability is the originating Windows Terminal window, not selection
of an inactive Terminal tab. Earlier inside-COM foreground failures are historical
and superseded for this measured post-return production path. Cross-account
unlock/drafts and multiple independent live Ode owners remain native gates; the
same-AUMID two-worker fixture is narrower. KDE, iTerm and other host claims remain
separate. This evidence does not complete N7 or establish cold reopening of Ode
after its producer exits.
