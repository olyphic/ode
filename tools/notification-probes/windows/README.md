# Windows notification activation probe

This disposable N0 harness submits synthetic silent notifications under its own
temporary application identity. It proves native callback and notification-history
behavior independently of Ode's accounts, stores, UI and terminal foregrounding.
It does not establish production feature support or exact terminal activation.

The source uses C# 5, the built-in .NET Framework compiler, WinRT metadata shipped
with Windows, and no NuGet packages or downloads. It has an explicit MTA entry
point and retains the delegates whose native tokens are owned by the .NET WinRT
event projection. Matching event removal revokes those registrations. `build.ps1`
discovers metadata and both System.Runtime/WinRT interop projection facades.
Native tests must run in a dedicated
interactive Windows desktop session; a successful `Show` call alone does not prove
that the OS displayed a banner.

## Build and self-test

Run Windows PowerShell 5.1 from this directory:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\build.ps1
$probe = Join-Path $PWD 'out\OdeNotificationProbe.exe'
& $probe --self-test
```

The self-test checks activation classification, input validation, XML escaping and
toast element/action/audio ordering without native
delivery, registration or filesystem writes. Build output belongs in `out/`, not
source control. The probe runs on the architecture available to .NET Framework;
AnyCPU avoids requiring a VM toolchain installation.

## Explicit registration and bounded listener

Choose a fresh session for every run. All native registration is per-user and
belongs to this random session; the probe never uses PowerShell's sender identity.

```powershell
$probeSession = [Guid]::NewGuid().ToString('N')
& $probe --paths --session $probeSession
& $probe --setup --session $probeSession
```

Setup creates these owned resources:

- A registry key under `HKCU\SOFTWARE\Classes\AppUserModelId\Ode.NotificationProbe.<session>`.
- A Start Menu shortcut carrying `System.AppUserModel.ID`, targeting this exact executable.
- A session evidence directory under `%LOCALAPPDATA%\OdeNotificationProbe\<session>`.

The shortcut is read back to verify its target and AUMID. Every mutating mode
requires the session's owner record and the same executable location. Move or
rename the executable only after cleanup. No system-wide URL handlers, notification
permissions, personal accounts or credential stores are changed.

Setup records whether the exact per-sender key under
`HKCU\SOFTWARE\Microsoft\Windows\CurrentVersion\Notifications\Settings\<AUMID>`
already existed. Cleanup removes that key only when its setup baseline was absent;
preexisting state, or a missing/invalid baseline from an older probe, is preserved
with an explicit `native_settings_cleanup` event. It never removes the parent
Notifications settings key or changes other senders' preferences.

Start the listener with a maximum 300-second lifetime; 180 seconds is convenient:

```powershell
$probeProcess = Start-Process -FilePath $probe -ArgumentList @('--run', '--session', $probeSession, '--seconds', '180') -PassThru
```

The initial notification says “Synthetic body test”. Click its body. Expect one
`activated` JSON event with `action=body` and `accepted=true`, followed by retirement
of that specific native history entry. The probe does not navigate or foreground
another application.

The listener owns at most eight simultaneous notifications and submits at most
32 during a run. It checks one bounded command frame every 50 ms. Native callbacks
never wait on a separate per-notification listener thread. Cross-process event-log
writes use a session-specific mutex with a finite 500 ms acquisition timeout; any
callback log failure fails the run rather than claiming complete callback evidence.

## Button, history and withdrawal checks

While the same listener is running:

```powershell
& $probe --command --session $probeSession show-button
```

Click **Open message**. Expect `action=open-message` and `accepted=true` exactly
once. Unknown actions and repeated callbacks are not accepted.

Then exercise banner timeout separately from record expiry:

```powershell
& $probe --command --session $probeSession show-timeout
```

Wait until the short banner fades. Expect `dismissed` with `reason=TimedOut` and
`retainedForHistory=true`; the record and handlers stay alive. Query history and
then click the notification in Notification Center before the listener deadline:

```powershell
& $probe --history --session $probeSession
```

Expect a native activation for that retained entry. If Windows does not deliver
one, preserve the logs as a failed gate; do not substitute the initial banner click
as proof of history activation.

Create a fresh entry and explicitly withdraw it:

```powershell
& $probe --command --session $probeSession show-body
& $probe --command --session $probeSession close
```

Commands are deliberately single-slot. Wait for `command_received` in the event
log before submitting the next command; a full slot fails explicitly. `close`
removes callback registrations, removes each owned notification using its
tag/group/AUMID, requests banner hiding, and records history again. It never calls
an application-wide history clear. Manual dismissal and failure callbacks are
recorded separately and cause retirement.

For each test, distinguish `show_submitted` from observed presentation and from
`activated`. Capture desktop observations alongside the structured callback log.
`--history` uses the registered session's history only and does not display a toast.

## Stop, verify and clean up

Stop while the deadline has not yet elapsed:

```powershell
& $probe --command --session $probeSession stop
$probeProcess.WaitForExit(10000)
$probeProcess.Refresh()
$probeProcess.ExitCode
& $probe --cleanup --session $probeSession
```

If the deadline already expired, skip the stop command. Cleanup refuses to run
while the listener's exclusive lease is held. Prefer stopping or waiting for the
bounded deadline rather than force-killing the process.

Expected evidence:

- `run_stopped` with zero retained entries and history count zero.
- Exit code zero and no `fatal`, `failed` or `CALLBACK_LOG_FAILURE` records.
- `cleanup_completed` with `shortcutAbsent=true` and `registrationAbsent=true`.
- For a fresh sender baseline, `nativeSettingsAbsent=true`; preexisting sender
  state remains preserved and is explicitly recorded.
- No synthetic probe notifications left in Notification Center.

Cleanup verifies shortcut and registry ownership before deletion and removes only
this probe session's native resources. It retains `events.jsonl`, the owner record,
PID and a cleanup marker as evidence. Registration cleanup is safe to repeat with
the same executable/session. The user can remove the evidence directory after its
artifacts have been copied.

`--paths` prints all locations as JSON. The main event log is
`%LOCALAPPDATA%\OdeNotificationProbe\<session>\events.jsonl`. Log data contains
only synthetic content, opaque probe tags, timing, callback outcomes, executable
and registration paths. It does not contain Matrix account or message data.

## Native acceptance record

Record Windows build and architecture, .NET compiler version, exact source hash,
session ID, executable location, sender shown by Windows, observed body/button/
history clicks, timing, exit status and cleanup evidence. Each session derives a
different AUMID, so simultaneous sessions establish isolation across distinct
application identities only. They do not establish routing between two Ode
processes sharing the production application's stable AUMID. A same-AUMID,
two-process native routing test remains an open gate before freezing that
production ownership contract.

This harness does not implement or test activation after process exit, installer
ownership, notification permission changes, exact Windows Terminal tab selection
or production account navigation.
