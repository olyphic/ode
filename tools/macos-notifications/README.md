# Native macOS notification broker

Ode's terminal event loop does not run the Cocoa main loop. This small agent
owns `UNUserNotificationCenter` and a native application loop under the stable
`io.github.rlcurrall.ode.notifications` identity, displayed as **Ode**. It does
not borrow Finder's or Terminal's identity.

For macOS builds with the `desktop` feature, the root build script compiles the
agent with the installed macOS SDK and signs its application bundle ad hoc.
The executable, plist and signature resources are embedded in Ode. The existing
binary and archive distributions therefore include the complete helper; users
do not need a compiler or a separate application installation at runtime.
Desktop builds require the macOS SDK, `xcrun clang` and `codesign`. The helper
requires macOS 11 or later; an explicit `MACOSX_DEPLOYMENT_TARGET` must be at least
11 and is applied to both its executable and generated plist. Builds without
`desktop` do not build it.

On enabled desktop notification delivery, Ode atomically materializes the exact
signed resources under its macOS cache directory, in `ode/notifications/<hash>`.
It validates ownership, directory safety and exact resource bytes before
execution. A changed installation is rejected. No compiler, signer, shell or
downloader runs during delivery.

The agent registers its own materialized bundle with Launch Services before
using the notification center. After sign-in, an enabled desktop-notification
profile can request permission without displaying a dummy notification. The same
authorization path is used by first delivery. Startup before authentication and
configuration inspection do not request permission. If authorization is denied, allow **Ode** in
**System Settings → Notifications**.

One native broker serves a user GUI session. A private mode-0700 runtime directory,
mode-0600 startup lock, Unix socket and peer UID checks protect connections. The
runtime name includes the effective UID and validated `SECURITYSESSIONID`, with
a console fallback when that environment value is absent. A held flock serializes
startup and shutdown; an incompatible live broker is rejected instead of replaced.

Each Ode instance has a separate owner connection and an opaque owner token.
The version-2 protocol uses a four-byte network-order length and JSON payload,
bounded at 16 KiB including escaping and envelope fields. Content is shortened
at whole grapheme boundaries before serialization. Bodies never appear in command
arguments or diagnostics. The broker admits at most 16 owners, 128 records per
owner and 512 total records, with bounded input/output buffers and finite expiry.
Permission requests have a 90-second deadline; each Show acknowledgement is
bounded at 105 seconds. A delivery acknowledgement means submission succeeded,
not that a banner appeared.

Hello advertises the optional `permission_rpc` capability. An owner sends
`permission` with an opaque request token; replies report granted, denied, or a
bounded error without account information or notification records. Permission
and Show waiters share one broker-wide authorization operation. Settings already
granted or denied are returned without another native permission request.
Each owner has at most 16 pending permission calls, with finite native deadlines.
Cancelling the Rust future removes its correlation immediately and uses one
bounded cancellation worker to retire the native waiter. If that queue is full,
the native deadline and disconnect cleanup still bound its lifetime. Notification Close and
owner shutdown remain available while a permission prompt is pending.

A new client connected to an older live broker that lacks this capability keeps
ordinary notifications working and reports that all Ode instances must be
restarted after upgrading; it does not send an unknown permission operation or
replace another owner's running broker.

The native delegate remains alive after Show completes. Body/default and Open
message clicks route only to the live connection owning that notification, which
hands off to Ode's application navigation service. Explicit Close, expiry and owner
disconnect remove only that owner's notifications. The broker exits after a
two-second grace when its final owner disconnects. Native click callbacks do not
contain account, room or event data; Ode retains those targets. Process-exit
relaunch is outside this live-instance contract.

## Isolated checks

`desktop_notifications::macos::tests` verifies wire and grapheme bounds, framing,
installation/tamper handling, and native socket routing for two owners sharing
the same notification token. `--broker-protocol-test` uses the same broker framing,
ownership, expiry and shutdown code with synthetic delivery/activation events;
it does not initialize the notification center, request OS permission or explicitly
register the bundle. Tests use disposable directories and broker processes.
Synthetic protocol-only authorization controls verify unknown/granted/denied
states, owner routing, shared prompt coalescing, cancellation and error handling.
They never reset macOS permission settings.

Native delivery, permission prompts, notification settings and displayed banners
must be tested separately in a disposable macOS desktop session. The first
permission prompt must be answered before the native deadline; a late reply may
require correcting the permission in System Settings before another attempt.
Ad-hoc signatures and versioned cache paths have not established authorization
persistence across application updates; that requires separate native validation.

Terminal identity capture reads only the local TTY and environment. On a user
click, Terminal.app and iTerm2 adapters request the captured TTY's exact session
through bounded Apple Events, including restoring a minimized window. macOS may
request Automation permission. Unsupported, remote and multiplexed hosts keep
navigation available and report foreground capability separately.
