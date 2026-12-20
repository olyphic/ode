---
kind: implementation-results
status: current
---

# macOS notification delivery and direct-message tests

Tested December 10, 2026, on macOS 26.6.2 (25G83), ARM64, in Apple Terminal,
and Ubuntu 26.04.1, ARM64, GNOME/Wayland in Ptyxis. These results cover delivery,
focus tracking and starting DMs. Notification-click navigation remains unimplemented;
this does not close the [notification activation plan](../../planning/notification-activation.md).

## Diagnosis and changes

The old macOS notify-rust dependency path borrowed Finder's identity. An exact
standalone dependency probe reproduced usernoted rejecting the legacy client
because that identity was already a modern notification client. Its Rust success
result preceded the native send and did not expose that failure.

A second failure suppressed even attempting delivery: Ode treated a minimized
Apple Terminal session as focused and sent read receipts for incoming messages.
Apple Terminal emitted focus events when mode 1004 was explicitly enabled, but
ignored the capability query that gated enabling it. The OpenTUI patch enables
and owns that mode for local Apple Terminal sessions and releases/reinstates it
with the terminal lifecycle. Other terminals retain their capability behavior.
Already-background startup before a first focus event is not proven by this test.

Ode now embeds a signed, build-time UserNotifications helper with its own bundle
identity. Runtime delivery registers the materialized bundle with Launch Services,
requests authorization, and submits through the modern API. Permission prompts
have a bounded 90-second native deadline and 105-second caller deadline. Payloads
travel over bounded standard input, with preview privacy and grapheme truncation.
No compiler or signing tool runs during delivery. See the helper's
[build and signing notes](../../../tools/macos-notifications/README.md), including
ad-hoc signing's limitation across upgrades.

The new sidebar entry **+ New direct message**, command palette item and Lua action
`conversation.direct_message` take a full Matrix user ID. They reuse an existing
DM or create an encrypted private conversation and invite that user. Requests are
bound to the account and UI request lifetime, serialized and timed out; closing a
dialog does not undo an invitation already submitted to the server.

## Native acceptance

Two dedicated nonadmin accounts on the user's server, `@ode-test:matrix.example.org` on Mac
and `@ode-peer:matrix.example.org` on Ubuntu, were used. Credentials remain outside the
repository. Provisioning had verified backups before and after account creation,
and an encrypted recovery backup verified against the saved credentials.

1. On Mac, the new sidebar flow created a DM and invited the Ubuntu account.
   Ubuntu showed the invitation and accepted it. The timeline showed encryption
   settings, both memberships, and subsequently decrypted fresh messages.
2. With that DM selected on Mac, minimizing Terminal then sending an encrypted
   message from Ubuntu displayed a native Mac banner with the actual message.
3. Mac logs contained no outbound `m.read` receipt after minimizing and before
   restoration. Restoring Terminal sent the receipt for that incoming event at
   `2026-12-10T18:20:06.629101Z` (event
   `$oESO0N3SwM0b9Q9g7ggJLqbQoAA6BZNK7BJhsgeB8ic`).
4. With the Ubuntu peer client minimized, the reverse message produced a GNOME
   banner containing the actual decrypted message.
5. Opening the same Matrix ID again on Mac selected the same conversation. There
   was still only one `createRoom` attempt since this client restart, one peer
   entry, and both exchanged messages in its timeline.
6. A fresh helper identity using the final native helper source and signing flow
   prompted for permission and delivered immediately after **Allow**. This cold
   test needed no System Settings workaround. An earlier 30-second deadline had
   expired during the permission prompt; it motivated the longer bounded deadline.

Mac binary SHA-256:
`d869565bdf5aa15822f9fc9f5539078b3b3390d5731fcc384456c68fcd7ca39c`.
Ubuntu binary SHA-256:
`f026ba7adcb5fa4425f375a9dd6375ccb645611f3689b0410dcf485fb766b401`.
The 945-file source snapshot is retained in ignored test artifacts. Version strings
are not exact snapshot identifiers: Cargo reused an earlier build-script value on
both machines. Hashes identify the tested binaries. Subsequent changes to test
style and preference-test isolation do not alter the tested DM/notification paths.

## Evidence and checks

Local ignored artifacts are under `target/macos-notification-test/`:

- `screenshots/10-new-direct-message.png`: actual populated DM dialog.
- `screenshots/11-real-mac-notification.png`: real Ubuntu-to-Mac message banner.
- `screenshots/12-real-ubuntu-notification.png`: real Mac-to-Ubuntu message banner;
  the foreground window is an offline demo, with the actual peer client minimized.
- `screenshots/13-dm-reused.png`: reused DM with both decrypted messages.
- `screenshots/09-cold-authorization-banner.png`: fresh-identity native control.
- `integration-source/snapshot.json` and `source.tar.gz`: transferred source files.
- `peer-provisioning-result.json`: backup/provisioning receipts, no credentials.

Focused DM tests (10), macOS helper tests (5), read-admission tests (15), and
OpenTUI library tests (184) passed. Vendor stack verification passed. Strict Ode
Clippy for all targets, nightly formatting, and the binary check without default
features passed.
The first full Ode suite exposed a cross-test live-preferences race: another test
could clear a process-global preference value while a scroll test used it. The
isolated scroll test passed; test-only live preference storage was subsequently
isolated by test thread and covered with a regression. The post-fix full Ode suite passed: **1,164 passed, 0 failed, 6 ignored**.

These observations do not establish the exact cause of a missed notification on
the user's host or behavior in every terminal or desktop environment. The Mac and
Ubuntu test clients remain available for further tests.
