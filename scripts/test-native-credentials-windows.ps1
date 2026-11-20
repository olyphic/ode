# Test the production provider against the current Windows user's Credential Manager.
# Entries use a disposable namespace and are removed by the Rust test fixtures.
param(
    [ValidateRange(5, 180)]
    [int]$TimeoutSeconds = 60
)

$ErrorActionPreference = 'Stop'
if (-not $IsWindows) {
    throw 'Run this driver on Windows; cross-compilation does not exercise Credential Manager.'
}

$repository = Split-Path $PSScriptRoot -Parent
Push-Location $repository
try {
    $messages = & cargo test -p ode-native-credentials --locked --no-run --message-format=json
    if ($LASTEXITCODE -ne 0) { throw 'Native credential test build failed.' }
    $artifacts = @($messages | ForEach-Object { $_ | ConvertFrom-Json } | Where-Object {
        $_.reason -eq 'compiler-artifact' -and $_.profile.test -and
        $_.target.name -eq 'ode_native_credentials' -and $_.executable
    })
    if ($artifacts.Count -ne 1) { throw 'Expected one native credential test executable.' }
    $binary = $artifacts[0].executable
    $tests = @(
        'native_disposable_roundtrip',
        'native_duplicate_store_preserves_original',
        'native_owner_and_key_id_isolation',
        'native_malformed_values_rejected',
        'native_persists_across_process'
    )
    foreach ($test in $tests) {
        Write-Host "Running native Credential Manager test: $test"
        $output = [System.IO.Path]::GetTempFileName()
        $errors = [System.IO.Path]::GetTempFileName()
        $process = $null
        try {
            $process = Start-Process -FilePath $binary -ArgumentList @(
                "provider::tests::$test", '--ignored', '--exact', '--test-threads=1',
                '--color=never', '--format=pretty'
            ) -PassThru -NoNewWindow -RedirectStandardOutput $output -RedirectStandardError $errors
            if (-not $process.WaitForExit($TimeoutSeconds * 1000)) {
                $process.Kill($true)
                $process.WaitForExit()
                throw "Native credential test timed out: $test"
            }
            $process.WaitForExit()
            $result = Get-Content -Raw $output
            Write-Host $result
            if ($process.ExitCode -ne 0) {
                Write-Host (Get-Content -Raw $errors)
                throw "Native credential test failed: $test"
            }
            if (-not $result.Contains("test provider::tests::$test ... ok")) {
                throw "The exact native test did not execute: $test"
            }
        }
        finally {
            if ($null -ne $process) { $process.Dispose() }
            Remove-Item -Force $output, $errors -ErrorAction SilentlyContinue
        }
    }
    Write-Host 'PASS: native Credential Manager roundtrip, Local persistence, duplicate protection, isolation, malformed values, and cross-process persistence'
}
finally {
    Pop-Location
}
