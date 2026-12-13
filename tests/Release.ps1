#Requires -Version 7.4
# Exercise the built EXE on fresh loopback ports, independent of the desktop.
param([string]$Exe = "$PSScriptRoot\..\target\release\Pulse.exe", [int]$MinimumCards = 0)
$ErrorActionPreference = 'Stop'
$binary = (Resolve-Path -LiteralPath $Exe).Path
$oldToken = $env:PULSE_EXPORT_TOKEN
$env:PULSE_EXPORT_TOKEN = $null

function Invoke-PulseTest([bool]$Protected) {
    $arguments = @('--serve','--preview')
    $health = 'pulse-v2'
    if ($Protected) {
        $arguments += '--export-only','--lite'
        $health = 'pulse-export-v1'
        $env:PULSE_EXPORT_TOKEN = [Convert]::ToHexString([Security.Cryptography.RandomNumberGenerator]::GetBytes(24))
    }
    # Windows can reserve the default preview port for a virtual network.
    $probe = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
    try { $probe.Start(); $port = $probe.LocalEndpoint.Port } finally { $probe.Stop() }
    $app = Start-Process -FilePath $binary -ArgumentList $arguments -WindowStyle Hidden -PassThru -Environment @{PULSE_PORT="$port"}
    try {
        $ready = $false
        foreach ($i in 1..40) {
            Start-Sleep -Milliseconds 250
            if ($app.HasExited) { throw "Pulse exited with code $($app.ExitCode) on port $port" }
            try { $ready = (Invoke-RestMethod -Uri "http://127.0.0.1:$port/health" -TimeoutSec 2) -eq $health }
            catch { continue }
            if ($ready) { break }
        }
        if (!$ready -or $app.HasExited) { throw "Wrong service or timeout on port $port" }
        if (!$Protected) { & "$PSScriptRoot\Check.ps1" -Port $port -MinimumCards $MinimumCards }
        else { Start-Sleep -Milliseconds 2000 }
        if ($app.HasExited) { throw 'Pulse exited before contract check' }
        & node "$PSScriptRoot\contract.cjs" $port
        if ($LASTEXITCODE -ne 0) { throw 'API contract check failed' }
        $app.Refresh()
        Write-Output ('Working set {0:N1} MiB | private {1:N1} MiB' -f ($app.WorkingSet64 / 1MB), ($app.PrivateMemorySize64 / 1MB))
    } finally {
        if (!$app.HasExited -and $app.Path -eq $binary) {
            $app.Kill()
            $app.WaitForExit()
        }
        $app.Dispose()
    }
}

try {
    Invoke-PulseTest $false
    Invoke-PulseTest $true
    # Configuring a token without --export-only must not open a dashboard.
    $bad = Start-Process -FilePath $binary -ArgumentList '--serve','--preview' -WindowStyle Hidden -PassThru
    try {
        if (!$bad.WaitForExit(5000) -or $bad.ExitCode -ne 2) { throw 'Expected invalid configuration to exit with 2' }
    } finally {
        if (!$bad.HasExited -and $bad.Path -eq $binary) { $bad.Kill(); $bad.WaitForExit() }
        $bad.Dispose()
    }
} finally { $env:PULSE_EXPORT_TOKEN = $oldToken }
