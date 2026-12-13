# Run on the same Windows host as Pulse. Supply secrets through the environment.
param([ValidateRange(1024,65535)][int]$Port=49731)
$ErrorActionPreference = 'Stop'
$headers = @{'X-Pulse'='1'}
if ($env:PULSE_EXPORT_TOKEN) { $headers = @{Authorization="Bearer $env:PULSE_EXPORT_TOKEN"} }
$frame = Invoke-RestMethod "http://127.0.0.1:$Port/api/v1/gpus" -Headers $headers -TimeoutSec 5
if ($frame.api_version -ne 1) { throw 'Unsupported API version' }
function ConvertTo-PulseMiB($Bytes) {
    if ($null -ne $Bytes) { [math]::Round($Bytes / 1MB, 1) }
}
foreach ($gpu in $frame.gpus) {
    [pscustomobject]@{
        Id = $gpu.id
        PCI = $gpu.pci
        Name = $gpu.name
        BusyPct = $gpu.utilization_percent
        DedicatedMiB = ConvertTo-PulseMiB $gpu.dedicated_used_bytes
        SharedMiB = ConvertTo-PulseMiB $gpu.shared_used_bytes
        Celsius = $gpu.temperature_celsius
        Watts = $gpu.power_watts
        Partial = $gpu.partial
    }
}
