# Post-return foreground comparison

Disposable native ARM64 experiment, outside Ode's Cargo workspace. No production registration or behavior changes. Reuses the earlier probe's fresh session AUMID/shortcut registration and typed native COM factory. `Registration.cs` is registration-only infrastructure; do not invoke its legacy foreground commands.

Build natively using `build.cmd`; compile registration with `powershell -NoProfile -File build-registration.ps1`. Binary: `C:\ode\target\aarch64-pc-windows-msvc\debug\ode-post-return-foreground.exe`. Registration helper: `out\Registration.exe`.

Root coordinates all launches and physical clicks. Use a **new lowercase GUID without hyphens** for each run and a fresh log filename. Example PowerShell sequence (run commands at the appropriate preparation stage):

```powershell
$session = [guid]::NewGuid().ToString('N')
$exe = 'C:\ode\target\aarch64-pc-windows-msvc\debug\ode-post-return-foreground.exe'
$reg = 'C:\ode\tools\notification-probes\windows\post-return-foreground\out\Registration.exe'
$log = "C:\ode\post-return-$session.log"
& $reg --setup --session $session
# First click: own. Second independent session/click: verified current WT HWND decimal.
Start-Process $exe -ArgumentList @('--receive', $session, 'own', $log)
# Read LOG changed extension to .ready: receiver PID and own HWND.
$ready = [IO.Path]::ChangeExtension($log, 'ready')
$receiverPid = [int]((Get-Content $ready).Split(' ')[0])
& $reg --configure-native --session $session $exe $receiverPid $log
# Prepare desktop/other window and minimize receiver if desired. Then show:
New-Item ([IO.Path]::ChangeExtension($log, 'show')) -ItemType File
# Physical toast click, no competing input; read log after >=100ms.
# Finish before 90s or let expiry clean up:
New-Item ([IO.Path]::ChangeExtension($log, 'stop')) -ItemType File
# Wait for RECEIVER_CLEANUP_COMPLETED and SERVER_STOPPED, then:
& $reg --cleanup --session $session
```

The receive mode creates a real, visible top-level GUI window and pumps its UI thread. Foreign HWND mode accepts verified live Windows Terminal classes only and logs target owner PID/class; root must independently verify executable ownership before launch. Revalidates target PID on click. It does not select a Terminal tab.

Chronology: separate COM server `COM_ENTRY` → exactly one `AllowSetForegroundWindow(receiverPID)` → `COM_RETURN_S_OK` as final action → receiver's retained raw `RAW_ACTIVATED` → atomic queue consumed by receiver UI thread → optional restore → SFW → foreground readback after100ms. COM never restores or requests foreground. The final return log is an immediately-before-return marker; raw callback ordering is observed, not artificially delayed or claimed as an API guarantee.

Receiver logs own HWND and target HWND. Own mode calls SFW on receiver's own real HWND; foreign mode calls SFW on precise WT HWND from receiver PID. Use separate clicks. Nonminimized own baseline first isolates the return/grant question from restoration. After a click the receiver stays alive and visible until stop or90seconds after Show, preserving screenshot opportunity. Before Show it waits at most90seconds. COM server also has90second lifetime. Scoped tag/group history removal and handler revocation occur at exit. Registration cleanup removes only fresh session shortcut/AUMID, marked CLSID and sender preferences absent at baseline. Marker/log files remain for evidence.

Additional control mode: `--receive HEX32 headless-DECIMAL_HWND LOG` creates **no HWND**, while retaining the same receiver-thread message pump and post-return atomic dispatch. The `.ready` file reports ownHWND=0. Raw callback logs typed `ToastActivatedEventArgs.Arguments()` so exact-payload production validation can be checked. Root should hold the direct guest CLI job open for the receiver; a `Start-Process` child may be terminated when its originating VMPal job exits.
