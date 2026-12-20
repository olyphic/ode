---
kind: results
status: current
---

# Ubuntu notification activation probes

On 2026-12-10, Ubuntu GNOME displayed synthetic Ode notifications and delivered
native body and button click callbacks. The current Ode delivery shape dismissed
on click without navigating or restoring a minimized terminal. Production
account, room and message navigation remains work in the
[implementation plan](../../planning/notification-activation.md).

## Environment and scope

The running VM used Ubuntu 26.04.1 ARM64, GNOME Shell 50.1, Wayland, Ptyxis 50.1
and VMPal Tools 0.59. Banners were already enabled; notification preferences and
shortcuts were unchanged. The Ode demo used source snapshot
`4e8abe1-worktree-f15d5ff866b4`. No Matrix account was opened for these probes.

The [Rust probe](../../../tools/notification-probes/linux/README.md) was compiled
directly against the application's existing `notify-rust 4.18.2` rlib. Its builder,
`show_async()` and retained handle reproduce current production delivery, with
synthetic text and an explicit silent hint. It installs no click handler.
The separate D-Bus probes record native responses and do not navigate Ode or
request terminal foregrounding.

## Observed results

| Check | Result |
| --- | --- |
| Current delivery shape | Visible banner; clicking removed it and left the demo in the same room |
| Current shape with terminal minimized | Clicking removed the banner; the terminal remained minimized |
| Native banner body | One `default` action, preceded by an activation token and followed by close reason 2 |
| Native history button | Expanding the saved entry exposed Open message; clicking emitted `open-message`, with token and close reason 2 |
| Native history body after banner faded | Saved entry remained actionable; one `default` action, token and close reason 2 |
| Token availability | Each of the three instrumented native clicks supplied a 44-byte token; raw token text was not retained |
| D-Bus probe shutdown | Default action recorded, no overflow or daemon-owner change, owned close method acknowledged, listener exited |

The button appeared only after expanding the GNOME history entry. Banner fading
was distinct from closing the notification: its history entry still accepted a
click. Close reason 2 was observed after these clicks; it is not itself evidence
of application navigation. An activation token also does not identify a terminal
window or prove foreground success.

## Evidence and limits

Local evidence is under `target/notification-probes/linux-20261210/`:
`linux-notification-probe.jsonl` and `quick-gio-probe.py` cover banner body and
history button; `linux-dbus-history/events.jsonl` covers history body;
`linux-rust-body/` and `linux-rust-minimized/` cover current delivery shape.
`screenshots/` records banners, expanded actions and the minimized terminal.
The `final/` directory holds complete logs copied after listener completion;
`summary.json` records source hashes and passing event-sequence assertions.
The raw Gio body listener was cancelled after its clicked notification had already
closed. Other listeners ended normally. GNOME showed No Notifications afterward;
the demo was restored and input released. No notification settings were changed.

Acceptance uses matching submission, token, action, close and completion records,
not exit status alone. The Python probe can exit zero after a controlled failure;
the successful history run had none. Its final close method acknowledgement is
separate from the earlier observed close signal. The Rust library exposes only
completion of its close future, not a native close acknowledgement.

An independent agent reviewed source, screenshots and claim boundaries. These
tests establish synthetic GNOME delivery and native callbacks, not real Matrix
notification emission, integrated Ode navigation, exact terminal activation, KDE
support or production daemon-restart handling.

## Subsequent live Matrix delivery

Later on 2026-12-10, a dedicated non-admin `@ode-test:matrix.example.org` account was
signed into the same current build on Ubuntu and Windows. After accepting the
owner's invitation, both live terminals were minimized. A fresh owner-sent
message produced a real GNOME banner with the sender, room and message preview.
Clicking that banner removed it while the Ode terminal remained minimized.
This verifies live Matrix delivery through the current application; useful click
navigation remains unimplemented. Encrypted-message delivery was not established.

The same message appeared in Windows notification history under **Windows
PowerShell**, exposing a production sender-identity issue. Clicking it removed
the entry without restoring Ode. Windows banner presentation was not observed.
Windows Do Not Disturb was disabled for this test and restored afterward.
Screenshots and scoped observations are in
`target/live-notification-test/screenshots/` and `live-delivery-result.json`.
