---
kind: results
status: current
---

# Windows notification activation probes

Windows N0 probes established live-process native body/button activation from
banners and Notification Center, plus targeted history withdrawal and cleanup.
These results validate the disposable
[Windows harness](../../../tools/notification-probes/windows/README.md), not a
production Ode adapter or account/message navigation. The
[implementation plan](../../planning/notification-activation.md) owns remaining work.

Host-local execution date: 2026-12-09. Source base: `4e8abe1`, with uncommitted
probe sources and existing dependency-maintenance work. Three agents implemented
the notification harness, terminal probe and plan corrections; an independent
reviewer audited source, evidence and claim boundaries. Root owned VM execution.

## Environment and artifacts

| Component | Observed version |
| --- | --- |
| Guest | Windows 11 ARM64 24H2, build 26100.4349 |
| VMPal Tools | 0.78 |
| Windows PowerShell | 5.1.26100.4202 |
| Built-in .NET Framework C# compiler | 4.8.9232.0 |
| Windows Terminal | 1.18.10301.0 |
| Test display | Fixed 1280 by 900 at 1x, restored to original window mode |

The VM was already running with agent control enabled. No Rust/SDK/NuGet install,
internet download, personal Matrix account or credential-store access was needed.
The guest clock reported 2026-12-06; timestamps in raw guest evidence are retained
as emitted and must not be mistaken for the host execution date.

Local artifacts are under `target/notification-probes/windows-20261209/`:

- `initial-notifications/events.jsonl`: initial failed settings query and corrected
  successful native run, including four accepted callbacks and cleanup.
- `initial-notifications/sender-settings-cleanup.json`: exact owned sender-settings
  cleanup for the older harness before setup-baseline tracking was added.
- `final-notifications/events.jsonl`: final-source native run, four accepted
  callbacks, history diagnostics and complete cleanup.
- `windows-terminal/result.json`: console-class, visibility and safe activation
  skip evidence from a real Windows Terminal session.
- `initial-staging/` and `final-staging/`: staged source snapshots and executables.
  The final executable/source hashes are recorded in `summary.json`.

Final Probe.cs SHA-256:
`4be0024f80b5e4ede520dbddcde0788df2363e6f2507bdc6c213a44426a424a3`.
Final OdeNotificationProbe.exe SHA-256:
`e4922342048003c784dafed9b6113dba8cd1a9b5dcadf3fad3a8750a34617d21`.
Host Probe.cs, build.ps1 and terminal-capabilities.ps1 were compared byte for byte
with the final staged sources. Raw local artifacts are build output rather than
committed release evidence; preserve them when using these results for acceptance.

## Native results

| Check | Outcome |
| --- | --- |
| Compile with built-in compiler and Windows metadata | Passed with warnings treated as errors |
| Pure self-test | Passed: activation classification, session validation, XML escaping/order; no native mutation |
| Verified sender identity | Temporary session-owned AUMID and Start Menu shortcut read back; sender displayed as Ode notification probe, without PowerShell fallback |
| Banner body click | Accepted exactly once in initial and final runs |
| Banner Open message button | Accepted exactly once in initial and final runs |
| History body after TimedOut callback | Accepted in initial run and final-source run |
| History button after TimedOut callback | Accepted in initial run |
| Targeted history withdrawal | Initial run explicitly withdrew an unclicked entry; history count became zero |
| Listener shutdown | Both successful runs exited zero, with zero retained entries and zero history entries |
| Final registration cleanup | Shortcut, explicit AUMID registration and newly created sender-preference key removed |
| Windows Terminal safety | Skipped console foreground request despite a visible PseudoConsoleWindow handle |

The initial corrected run accepted four callbacks: probe1/body and probe2/button
after TimedOut, then probe4/body and probe5/button from banners. An unclicked
probe3 was explicitly withdrawn. The final-source run accepted probe1/body and
probe2/button from banners, probe3/body from history, and probe4/body after a
recorded natural TimedOut. Do not infer a timeout from the final probe3's name
alone: only probe4 has the required timeout-before-activation sequence there.

Local assertions verified eight unique accepted callbacks across the two runs,
timeout-to-activation ordering, zero entries/history on shutdown, cleanup flags,
the safe Windows Terminal skip, and tested-source identity. The final run had no
fatal, delivery-failed or callback-error records. `git diff --check` passed. Full
Ode workspace/native Matrix tests were not run because no application Rust behavior
changed in this probe work.

## Corrections established by execution

The first listener attempt failed before Show because notifier.Setting returned
HRESULT `0x80070490`, Element not found. That failure is retained in the initial
log. The corrected harness treats this query as unknown, independently attempts
delivery and records the subsequent state. In both corrected runs Show succeeded
and the post-submission setting was Enabled. Production diagnostics must not turn
that first-run query result into a permission denial or prohibit first delivery.

Do Not Disturb was initially on. Its suppressed banners still produced TimedOut
and retained actionable history entries. Root temporarily disabled it to verify
real banners, then restored it and observed Do not disturb on in the shell. A
successful submission alone was never counted as banner presentation.

The compiler required both System.Runtime and
System.Runtime.InteropServices.WindowsRuntime projection facades from the GAC,
alongside built-in WinMetadata and System.Runtime.WindowsRuntime.dll. With those
references, ordinary event subscription/removal compiles; the .NET projection
owns registration tokens. Production Rust will own raw WinRT tokens explicitly.

In Windows Terminal, GetConsoleWindow returned a PseudoConsoleWindow owned by the
PowerShell process with IsWindowVisible true. Visibility alone is therefore not a
safe traditional-console test. An earlier probe requested foreground against that
handle and received false; the corrected probe and retained final evidence skip
all such requests in a WT_SESSION context. Traditional-console requests additionally
require an attached visible root ConsoleWindowClass. Windows Terminal tab/pane
activation was not established.

## Cleanup and remaining gates

Both temporary session identities were removed after listener exit, with owned
history empty. The final harness recorded sender-settings absence before setup
and removed only its newly created exact key during cleanup. Root separately
removed the older unique probe identity's sender-settings key after validating its
owner and successful registration cleanup; the JSON record is retained. Evidence
directories remain available for inspection. No probe listener was left running.
The original VM display mode and Do Not Disturb setting were restored, input
ownership released and the VM left running.

These probes deliberately use a different AUMID for each session. They do not
establish callback routing between two processes sharing Ode's stable production
AUMID. Run a shared-AUMID two-process probe before freezing that ownership contract;
keep withdrawal scoped by instance/group/tag and verify one process cannot retire
the other's entry. Cold launch/COM activation remains a separate untested scope.

Still open: production Rust adapter, shared application coordinator, account/unlock/
thread navigation, registration for real installs and portable builds, native
traditional-console foreground validation, exact Windows Terminal activation,
production lifecycle/backpressure regressions, macOS and GNOME/KDE probes, and
packaged-artifact validation. Attempts to launch the traditional-console probe did
not yield a usable artifact and are not a passing foreground result. Windows N0
has useful native evidence; N0 as a whole and N1 through N7 are not accepted.

## Windows sender identity fix — 2026-12-10

A subsequent real Matrix delivery appeared under **Windows PowerShell**. Ode now
registers the stable per-user sender `io.github.rlcurrall.ode`, with display name
**Ode** and an AUMID-bearing Start Menu shortcut, before sending its first enabled
desktop notification. Registration runs off the async worker, retries failures,
and preserves foreign registrations and shortcuts. Startup and disabled
notifications do not create the identity. This change adds the Windows identity
module and notification wiring plus the target-specific Windows dependency.

Validation used Windows 11 ARM64 and native Rust 1.96.1. The rebuilt client is
`ode 0.14.0-alpha.1 (4e8abe1-winid-7d7472cb7fc8)`; executable SHA-256 is
`3970f8e718d2d94df9622df6a37ef03a3f9bf20c785c4823cec17c75c1928f42`.
The locked native build and macOS `cargo +1.96 check --locked -p ode --bin ode`
passed. Eight isolated native registration cases passed: fresh setup,
idempotence, foreign identity preservation, foreign shortcut preservation and
new-key rollback, empty-key repair, two interrupted-setup checkpoints, and a
foreign shortcut beneath an owned identity.

An isolated synthetic notification using the production registration module
(with only its AUMID and shortcut name substituted) and the same notification
library visibly displayed **Ode** as its native sender. A fresh post-fix real
Matrix notification was not observed. The rebuilt live client connected and
displayed the reply sent from the Ubuntu device. This establishes the sender-label
fix independently of Matrix delivery; notification click navigation remains
unimplemented and the broader activation acceptance gates remain open.

Local evidence is retained under `target/windows-identity-fix/`: source/build
manifests, native build logs, all eight fixture results, the exact synthetic-show
harness and build invocation, and `screenshots/04-sender-label.png`. Fixture
registry entries, shortcut, sender settings and notification history were removed.
The original Windows Do Not Disturb setting was restored and VM input released.


## December 10 implementation and activation follow-up

The current adapter uses direct WinRT callbacks on one bounded MTA worker, retains
and revokes each event registration, and scopes history removal to its random
instance group and monotonic toast tag. Banner timeout keeps Notification Center
activation available. The stable Ode sender registration remains unchanged.

Native ARM64 checks passed: two ordinary adapter tests (typed action/expiry and XML
text escaping), plus the explicitly invoked native two-worker history test. Both
workers used the same registered Ode AUMID; shutting down one preserved the other's
history, and shutting down both removed their own entries.

Real encrypted peer-message tests confirmed history-body activation and banner-body
activation. For banner marker 08, Ode changed from the private control conversation
to the correct peer DM and restored its minimized Windows Terminal window. The
control conversation's unsent draft survived; the full screenshot is
`target/windows-activation-implementation/draft-preserved-full.png`.

**Windows foreground acceptance remains open.** The verified originating host HWND
was restored, but Windows rejected `SetForegroundWindow` and Explorer retained the
foreground. This was reproduced on the actual Ode process with a real banner click,
with Notification Center closed, unmasked physical coordinate input, and matching
user logon IDs. No title matching, MRU targeting, input attachment, or synthetic
keypress fallback was added. Windows Terminal host targeting does not identify an
inactive tab.

Disposable native ARM64 COM probes additionally verified actual Shell activation
through both a local EXE and a DLL surrogate. The DLL used the exact
[Firefox registration model](https://github.com/mozilla-firefox/firefox/blob/main/browser/installer/windows/nsis/shared.nsh#L1512-L1545):
`InprocServer32`, matching `AppID`, and empty `DllSurrogate`, without `LocalServer32`
or an invented threading model. The typed activation callback ran in native
`DllHost.exe`; direct foreground requests still failed. Both native hosting paths
could successfully grant foreground permission to the Windows Terminal PID, but
subsequent cross-process foreground requests and the bounded restore experiment
did not prove foreground activation. Neither experimental COM path was adopted in
production. The earlier .NET probe's missing callback was superseded by this native
proof and is not evidence of an OS activation limitation.

Key callback traces and the six-session cleanup audit are retained in
`target/windows-activation-implementation/windows-foreground-key-evidence.txt`.
Owned temporary AUMID, shortcut, notification settings, CLSID, AppID and protocol
registrations were removed. Original DND-on state and five-second notification
duration were restored.

The final staged ARM64 executable reports
`ode 0.14.0-alpha.1 (4e8abe1-click-4b79843d7dfa)`. All 962 snapshot file hashes matched
before building. Its SHA-256 is
`6c362d6f96140ab59ce6b5d6cdec13f074c4a02fadcee3dc7d730146f5b41cdf` (110,727,168 bytes).
It was built successfully and left staged, without another account launch; native
interaction results above belong to the preceding implementation build. Artifact
metadata, the final build log and native test logs are under
`target/windows-activation-implementation/`.


## Production foreground follow-up

The [December 10 foreground follow-up](notification-activation-windows-foreground.md)
supersedes the earlier foreground-denial inference. A separate COM helper grants
the live producer permission and returns before its retained raw callback requests
foreground. The final production build passed real encrypted banner/history clicks,
correct conversation/message navigation, originating Windows Terminal restoration
and foreground, and draft preservation. Earlier inside-COM attempts above remain
historical evidence; broader multi-owner and cross-account gates remain open.
