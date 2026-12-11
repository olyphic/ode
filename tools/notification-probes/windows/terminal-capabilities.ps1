<#
.SYNOPSIS
Captures terminal-window capabilities without inspecting window titles or secrets.

.DESCRIPTION
This disposable N0 probe uses only PowerShell 5.1, .NET Framework, and Win32.
It does not register Ode, display notifications, send keys, enumerate unrelated
windows, or claim that WT_SESSION can select a Windows Terminal tab.

Every invocation creates a new owned directory under the current user's TEMP.
The console prints that directory. initial.json is written before observation;
result.json contains the completed bounded observation. -LaunchWindowsTerminal
also writes launch.json and starts the same script visibly in a new wt window.

During the observation interval, a person can click between the probe terminal
and another window. Samples identify only the foreground HWND, its process ID
and process name. No window titles, process arguments, or full environment are
read. GetConsoleWindow is not a Windows Terminal HWND, even when IsWindowVisible
returns true. WT_SESSION always disables foreground requests in this probe.

Optional -RequestOwnConsoleForeground makes one foreground request, after the
specified delay, ONLY if WT_SESSION is absent and the original GetConsoleWindow
remains attached, visible, and has the verified class ConsoleWindowClass.
The Win32 return value and subsequent observations are reported separately.

.EXAMPLE
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\terminal-capabilities.ps1

Captures the launching context, which may have no console at all.

.EXAMPLE
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\terminal-capabilities.ps1 -LaunchWindowsTerminal -ObservationSeconds 45

Launches the visible Windows Terminal probe. Read the printed directory's
initial.json or result.json from another process. Clicking the new window proves
host foregrounding only; this script cannot prove exact WT tab/pane activation.

.EXAMPLE
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\terminal-capabilities.ps1 -RequestOwnConsoleForeground -ObservationSeconds 15 -RequestDelaySeconds 5

Run inside a traditional visible console, then manually focus another window.
The probe requests its own console once at five seconds and records what occurs.

.NOTES
Important result fields:
  consoleWindow: GetConsoleWindow, visibility, window class, parent/root, and owner.
  windowsTerminal: presence/value of WT_SESSION; exact targeting is unsupported.
  activationRequest: skipped/requested, native return value, immediate observation.
  observations: bounded foreground samples (two per second, at most 241).
  ownVisibleConsoleForegroundObserved: observed focus, independent of API return.
  windowsTerminalForegroundProcessObserved: host-process observation only.
  interpretation: conservative capability conclusions and limitations.

-RunDirectory is an internal child-launch argument. It accepts only a directory
created by this probe beneath the current user's TEMP and does not overwrite
existing result artifacts. Output is limited to 256 KiB per JSON artifact.
#>
[CmdletBinding()]
param(
    [switch]$LaunchWindowsTerminal,
    [ValidateRange(1, 120)]
    [int]$ObservationSeconds = 30,
    [switch]$RequestOwnConsoleForeground,
    [ValidateRange(0, 120)]
    [int]$RequestDelaySeconds = 3,
    [string]$RunDirectory
)

Set-StrictMode -Version 2.0
$ErrorActionPreference = 'Stop'

if ($env:OS -ne 'Windows_NT') {
    throw 'This probe runs only on Windows.'
}
if ($LaunchWindowsTerminal -and $RunDirectory) {
    throw '-RunDirectory is an internal child argument; do not combine it with launcher mode.'
}
if ($RequestOwnConsoleForeground -and $RequestDelaySeconds -ge $ObservationSeconds) {
    throw 'RequestDelaySeconds must be shorter than ObservationSeconds.'
}

if (-not ('OdeTerminalCapabilityProbeNativeV1' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class OdeTerminalCapabilityProbeNativeV1 {
    [DllImport("kernel32.dll")]
    public static extern IntPtr GetConsoleWindow();
    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static extern bool IsIconic(IntPtr window);
    [DllImport("user32.dll")]
    public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll", CharSet = CharSet.Unicode, EntryPoint = "GetClassNameW")]
    public static extern int GetClassName(IntPtr window, System.Text.StringBuilder className, int capacity);
    [DllImport("user32.dll")]
    public static extern IntPtr GetParent(IntPtr window);
    [DllImport("user32.dll")]
    public static extern IntPtr GetAncestor(IntPtr window, uint flags);
    [DllImport("user32.dll")]
    public static extern uint GetWindowThreadProcessId(IntPtr window, out uint processId);
    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static extern bool ShowWindowAsync(IntPtr window, int command);
    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static extern bool SetForegroundWindow(IntPtr window);
}
'@
}

function Get-WindowSnapshot {
    param([IntPtr]$Window)
    [uint32]$ownerProcessId = 0
    $windowClass = $null
    $parentWindow = [IntPtr]::Zero
    $rootWindow = [IntPtr]::Zero
    if ($Window -ne [IntPtr]::Zero) {
        $null = [OdeTerminalCapabilityProbeNativeV1]::GetWindowThreadProcessId($Window, [ref]$ownerProcessId)
        $classBuffer = New-Object System.Text.StringBuilder 256
        if ([OdeTerminalCapabilityProbeNativeV1]::GetClassName($Window, $classBuffer, $classBuffer.Capacity) -gt 0) {
            $windowClass = $classBuffer.ToString()
        }
        $parentWindow = [OdeTerminalCapabilityProbeNativeV1]::GetParent($Window)
        $rootWindow = [OdeTerminalCapabilityProbeNativeV1]::GetAncestor($Window, 2)
    }
    $ownerName = $null
    if ($ownerProcessId -ne 0) {
        try {
            $owner = [System.Diagnostics.Process]::GetProcessById([int]$ownerProcessId)
            try { $ownerName = $owner.ProcessName } finally { $owner.Dispose() }
        } catch {
            # A foreground process may exit between Win32 and Process lookups.
            $ownerName = $null
        }
    }
    [ordered]@{
        handle = ('0x{0:X}' -f $Window.ToInt64())
        present = ($Window -ne [IntPtr]::Zero)
        visible = (($Window -ne [IntPtr]::Zero) -and [OdeTerminalCapabilityProbeNativeV1]::IsWindowVisible($Window))
        minimized = (($Window -ne [IntPtr]::Zero) -and [OdeTerminalCapabilityProbeNativeV1]::IsIconic($Window))
        processId = $ownerProcessId
        processName = $ownerName
        windowClass = $windowClass
        parentHandle = ('0x{0:X}' -f $parentWindow.ToInt64())
        rootHandle = ('0x{0:X}' -f $rootWindow.ToInt64())
        isRootWindow = (($Window -ne [IntPtr]::Zero) -and ($rootWindow -eq $Window))
    }
}

function Write-ProbeJson {
    param([string]$Name, $Value)
    $json = $Value | ConvertTo-Json -Depth 12
    $bytes = [System.Text.Encoding]::UTF8.GetBytes($json)
    if ($bytes.Length -gt 262144) {
        throw 'Probe output exceeded the 256 KiB artifact limit.'
    }
    $path = Join-Path $script:ProbeDirectory $Name
    if ([System.IO.File]::Exists($path)) {
        throw ('Refusing to overwrite an existing probe artifact: {0}' -f $Name)
    }
    $stream = [System.IO.File]::Open($path, [System.IO.FileMode]::CreateNew, [System.IO.FileAccess]::Write, [System.IO.FileShare]::Read)
    try { $stream.Write($bytes, 0, $bytes.Length) } finally { $stream.Dispose() }
}

function ConvertTo-NativeArgument {
    param([string]$Argument)
    # Windows command-line quoting, not PowerShell or cmd.exe evaluation.
    $escaped = [regex]::Replace($Argument, '(\\*)"', '$1$1\"')
    $escaped = [regex]::Replace($escaped, '(\\+)$', '$1$1')
    '"' + $escaped + '"'
}

$temporaryRoot = [System.IO.Path]::GetFullPath([System.IO.Path]::GetTempPath()).TrimEnd('\') + '\'
if ($RunDirectory) {
    $script:ProbeDirectory = [System.IO.Path]::GetFullPath($RunDirectory).TrimEnd('\')
    $parentDirectory = [System.IO.Path]::GetDirectoryName($script:ProbeDirectory).TrimEnd('\') + '\'
    if (-not $parentDirectory.Equals($temporaryRoot, [System.StringComparison]::OrdinalIgnoreCase)) {
        throw 'The child run directory must be directly beneath the current user TEMP directory.'
    }
    $directoryInfo = Get-Item -LiteralPath $script:ProbeDirectory
    if (-not $directoryInfo.PSIsContainer -or (($directoryInfo.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0)) {
        throw 'The child run directory must be a real probe directory, not a reparse point.'
    }
    $markerPath = Join-Path $script:ProbeDirectory 'owner.json'
    $markerInfo = Get-Item -LiteralPath $markerPath
    if ($markerInfo.Length -gt 1024 -or (($markerInfo.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0)) {
        throw 'Invalid probe ownership marker.'
    }
    $marker = [System.IO.File]::ReadAllText($markerPath) | ConvertFrom-Json
    $probeId = [Guid]::Parse($marker.probeId).ToString('N')
    if ($marker.protocol -ne 'ode-terminal-capability-probe-v1' -or [System.IO.Path]::GetFileName($script:ProbeDirectory) -ne ('ode-terminal-probe-' + $probeId)) {
        throw 'The child run directory was not created by this probe.'
    }
} else {
    $probeId = [Guid]::NewGuid().ToString('N')
    $script:ProbeDirectory = Join-Path $temporaryRoot ('ode-terminal-probe-' + $probeId)
    $null = [System.IO.Directory]::CreateDirectory($script:ProbeDirectory)
    Write-ProbeJson 'owner.json' ([ordered]@{
        protocol = 'ode-terminal-capability-probe-v1'
        probeId = $probeId
        createdUtc = [DateTime]::UtcNow.ToString('o')
    })
}

$consoleHandle = [OdeTerminalCapabilityProbeNativeV1]::GetConsoleWindow()
$initialForegroundHandle = [OdeTerminalCapabilityProbeNativeV1]::GetForegroundWindow()
$initialConsole = Get-WindowSnapshot $consoleHandle
$initialForeground = Get-WindowSnapshot $initialForegroundHandle
$wtSession = [Environment]::GetEnvironmentVariable('WT_SESSION', 'Process')
if ($wtSession -and $wtSession.Length -gt 256) { $wtSession = '[overlong value omitted]' }
$context = [ordered]@{
    protocol = 'ode-terminal-capability-probe-v1'
    probeId = $probeId
    timestampUtc = [DateTime]::UtcNow.ToString('o')
    processId = $PID
    processName = [System.Diagnostics.Process]::GetCurrentProcess().ProcessName
    is64BitProcess = [Environment]::Is64BitProcess
    consoleWindow = $initialConsole
    foregroundWindow = $initialForeground
    windowsTerminal = [ordered]@{
        wtSessionPresent = -not [string]::IsNullOrEmpty($wtSession)
        wtSession = $wtSession
        exactSessionActivationSupported = $false
    }
}

Write-Host ('Probe directory: {0}' -f $script:ProbeDirectory)

if ($LaunchWindowsTerminal) {
    $terminalCommand = Get-Command wt.exe -CommandType Application -ErrorAction Stop
    $childArguments = @('-w', 'new', 'new-tab', '--', 'powershell.exe', '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $PSCommandPath, '-RunDirectory', $script:ProbeDirectory, '-ObservationSeconds', [string]$ObservationSeconds, '-RequestDelaySeconds', [string]$RequestDelaySeconds)
    if ($RequestOwnConsoleForeground) { $childArguments += '-RequestOwnConsoleForeground' }
    $argumentLine = ($childArguments | ForEach-Object { ConvertTo-NativeArgument $_ }) -join ' '
    Write-ProbeJson 'launch.json' ([ordered]@{
        launchingContext = $context
        requestedHost = 'Windows Terminal, new window'
        observationSeconds = $ObservationSeconds
        ownConsoleForegroundRequestEnabled = [bool]$RequestOwnConsoleForeground
        exactSessionActivationClaimed = $false
    })
    $launched = Start-Process -FilePath $terminalCommand.Source -ArgumentList $argumentLine -PassThru
    try { Write-Host ('Windows Terminal launch requested; launcher process ID: {0}' -f $launched.Id) } finally { $launched.Dispose() }
    Write-Host 'The visible child writes initial.json and result.json in that directory.'
    return
}

Write-ProbeJson 'initial.json' $context
Write-Host ('Observing for {0} seconds. You may manually switch foreground windows.' -f $ObservationSeconds)
Write-Host 'WT_SESSION disables console foreground requests, even if GetConsoleWindow reports visible.'
Write-Host 'This probe cannot select a Windows Terminal window, tab, or pane.'

$activation = [ordered]@{
    enabled = [bool]$RequestOwnConsoleForeground
    attempted = $false
    disposition = 'not-requested'
    restoreRequested = $false
    restoreApiReturned = $null
    setForegroundWindowReturned = $null
    immediateForegroundWindow = $null
    immediateOwnVisibleConsoleForeground = $false
}
if ($RequestOwnConsoleForeground) { $activation.disposition = 'pending-delay' }

$observations = New-Object 'System.Collections.Generic.List[object]'
$clock = [System.Diagnostics.Stopwatch]::StartNew()
$ownForegroundObserved = $false
$terminalForegroundObserved = $false
try {
    do {
        $elapsed = $clock.Elapsed.TotalSeconds
        $currentConsoleHandle = [OdeTerminalCapabilityProbeNativeV1]::GetConsoleWindow()
        $sameConsole = ($currentConsoleHandle -eq $consoleHandle)
        $consoleNow = Get-WindowSnapshot $currentConsoleHandle
        $consoleNowVisible = $sameConsole -and $consoleNow.present -and $consoleNow.visible
        $traditionalConsoleVerified = $consoleNowVisible -and (-not $context.windowsTerminal.wtSessionPresent) -and ($consoleNow.windowClass -eq 'ConsoleWindowClass') -and $consoleNow.isRootWindow

        if ($RequestOwnConsoleForeground -and $activation.disposition -eq 'pending-delay' -and $elapsed -ge $RequestDelaySeconds) {
            if ($context.windowsTerminal.wtSessionPresent) {
                $activation.disposition = 'skipped-windows-terminal-context'
            } elseif (-not $sameConsole -or $consoleHandle -eq [IntPtr]::Zero) {
                $activation.disposition = 'skipped-no-original-console'
            } elseif (-not $consoleNowVisible) {
                $activation.disposition = 'skipped-console-window-not-visible'
            } elseif (-not $traditionalConsoleVerified) {
                $activation.disposition = 'skipped-unverified-traditional-console-class-or-root'
            } else {
                $activation.attempted = $true
                $activation.disposition = 'requested-own-verified-traditional-console'
                if ([OdeTerminalCapabilityProbeNativeV1]::IsIconic($consoleHandle)) {
                    $activation.restoreRequested = $true
                    $activation.restoreApiReturned = [OdeTerminalCapabilityProbeNativeV1]::ShowWindowAsync($consoleHandle, 9)
                }
                $activation.setForegroundWindowReturned = [OdeTerminalCapabilityProbeNativeV1]::SetForegroundWindow($consoleHandle)
                $afterRequest = [OdeTerminalCapabilityProbeNativeV1]::GetForegroundWindow()
                $activation.immediateForegroundWindow = Get-WindowSnapshot $afterRequest
                $activation.immediateOwnVisibleConsoleForeground = ($traditionalConsoleVerified -and $afterRequest -eq $consoleHandle)
            }
        }

        $foregroundHandle = [OdeTerminalCapabilityProbeNativeV1]::GetForegroundWindow()
        $foreground = Get-WindowSnapshot $foregroundHandle
        $ownForeground = $traditionalConsoleVerified -and ($foregroundHandle -eq $consoleHandle)
        $hostForeground = $foreground.processName -eq 'WindowsTerminal'
        $ownForegroundObserved = $ownForegroundObserved -or $ownForeground
        $terminalForegroundObserved = $terminalForegroundObserved -or $hostForeground
        $observations.Add([ordered]@{
            elapsedSeconds = [Math]::Round($elapsed, 3)
            foregroundWindow = $foreground
            originalConsoleStillAttached = $sameConsole
            ownConsoleVisible = $consoleNowVisible
            traditionalConsoleVerified = $traditionalConsoleVerified
            consoleHandleMatchesForeground = ($consoleHandle -ne [IntPtr]::Zero) -and ($foregroundHandle -eq $consoleHandle)
            ownVisibleConsoleIsForeground = $ownForeground
            windowsTerminalHostProcessIsForeground = $hostForeground
        })
        if ($observations.Count -ge 241 -or $clock.Elapsed.TotalSeconds -ge $ObservationSeconds) { break }
        Start-Sleep -Milliseconds 500
    } while ($true)
} finally {
    $clock.Stop()
}

$conptyConsistent = $context.windowsTerminal.wtSessionPresent -and $initialConsole.present -and (-not $initialConsole.visible)
$interpretation = [ordered]@{
    noConsoleHandle = -not $initialConsole.present
    invisibleConsoleHandleWithWindowsTerminalEnvironment = $conptyConsistent
    windowsTerminalConsoleHandleUntrusted = ($context.windowsTerminal.wtSessionPresent -and $initialConsole.present)
    conptyConclusion = 'Not established: no displayed HWND can be inferred from GetConsoleWindow or WT_SESSION.'
    exactWindowsTerminalTabOrPaneTargeting = 'Unsupported by this probe.'
    foregroundClaim = 'Own-console foreground fields require a visible root ConsoleWindowClass and no WT_SESSION; API returns are reported separately.'
    hostObservationLimit = 'A WindowsTerminal foreground process does not identify the probe window, tab, or pane.'
}
if ($context.windowsTerminal.wtSessionPresent -and $initialConsole.present) {
    $interpretation.conptyConclusion = 'Windows Terminal environment: GetConsoleWindow is not a proven displayed terminal HWND. Its visible flag cannot authorize foregrounding; the request is skipped.'
}

Write-ProbeJson 'result.json' ([ordered]@{
    initial = $context
    completedUtc = [DateTime]::UtcNow.ToString('o')
    actualObservationSeconds = [Math]::Round($clock.Elapsed.TotalSeconds, 3)
    activationRequest = $activation
    ownVisibleConsoleForegroundObserved = $ownForegroundObserved
    windowsTerminalForegroundProcessObserved = $terminalForegroundObserved
    interpretation = $interpretation
    observations = $observations.ToArray()
})
Write-Host ('Completed. Result: {0}' -f (Join-Path $script:ProbeDirectory 'result.json'))
