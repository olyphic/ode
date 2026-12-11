param([string]$OutputDirectory = (Join-Path $PSScriptRoot 'out'))
$ErrorActionPreference = 'Stop'
$framework = Join-Path $env:windir 'Microsoft.NET\Framework64\v4.0.30319'
$compiler = Join-Path $framework 'csc.exe'
if (!(Test-Path $compiler)) { throw 'Built-in .NET Framework compiler unavailable.' }
New-Item -ItemType Directory -Force -Path $OutputDirectory | Out-Null
$references = @(
    (Join-Path $framework 'System.Runtime.WindowsRuntime.dll'),
    (Join-Path $framework 'System.Web.Extensions.dll')
)
foreach ($name in @('System.Runtime', 'System.Runtime.InteropServices.WindowsRuntime')) {
    $facade = Get-ChildItem (Join-Path $env:windir ('Microsoft.NET\assembly\GAC_MSIL\' + $name)) -Recurse -Filter ($name + '.dll') | Select-Object -First 1
    if ($facade) { $references += $facade.FullName }
}
$references += @(Get-ChildItem (Join-Path $env:windir 'System32\WinMetadata') -Filter '*.winmd' | ForEach-Object { $_.FullName })
$arguments = @('/nologo', '/target:exe', '/platform:anycpu', '/warn:4', '/warnaserror+', ('/out:' + (Join-Path $OutputDirectory 'OdeNotificationProbe.exe')))
$arguments += @($references | ForEach-Object { '/reference:' + $_ })
$arguments += (Join-Path $PSScriptRoot 'Probe.cs')
& $compiler @arguments
if ($LASTEXITCODE -ne 0) { throw "Probe compilation failed ($LASTEXITCODE)." }
Write-Output (Join-Path $OutputDirectory 'OdeNotificationProbe.exe')
