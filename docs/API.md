# Pulse Local API v1

[OpenAPI 3.1.1](openapi.json) · [Prometheus configuration](../examples/prometheus.yml) · [PowerShell example](../examples/Gpus.ps1) · [中文使用说明](../README.md)

Use HTTP/1.1 on `http://127.0.0.1:49731`. These are read-only GET endpoints. A request reads the latest completed frame without triggering a new hardware poll. Poll once per second or less. Use the combined snapshot for values that must share the same timestamp. Two separate requests may span two frames.

| Path | Payload |
| --- | --- |
| `/api/v1/snapshot` | Host, all logical adapters, main sessions and matched resources |
| `/api/v1/gpus` | Adapter inventory and current sensor readings |
| `/api/v1/sessions` | Pseudonymous main sessions, status, matched processes and per-GPU figures |
| `/metrics` | Prometheus gauges for the host, adapters and counts by status |
| `/health` | Plain text `pulse-v2` or `pulse-export-v1` for listener availability |

### Reading a running dashboard

```powershell
$base = 'http://127.0.0.1:49731'
$frame = Invoke-RestMethod "$base/api/v1/snapshot" -Headers @{'X-Pulse'='1'}
$frame.gpus | Format-Table id, name, pci, utilization_percent, temperature_celsius
if ($frame.provider_ok) {
    $frame.sessions | Where-Object status -eq 'running' |
        Select-Object key, matched_processes, cpu_percent, working_set_bytes, gpus
}
curl.exe --fail "$base/metrics"
```

Use `X-Pulse: 1` on JSON requests. This marker has no secrecy. A standard local Prometheus scraper can read `/metrics` without custom headers. Requests from other browser origins, methods other than GET, missing markers on JSON, and invalid credentials return HTTP 403. An unknown path with valid headers returns 404. No CORS access is provided. The Host value must be `127.0.0.1` plus the actual port. Health requests do not keep the dashboard running.

The internal `/api/live` feed can contain titles, IDs, paths and process metadata. It is available to local programs in dashboard mode. Its shape can change and it is excluded from the integration contract. Do not forward the listener or publish dashboard captures.

### Standalone exporter

Start a new instance after the dashboard has exited. Both modes use the same port. `--export-only` runs until stopped and omits all dashboard routes, history and queries for titles, directories, models and projects. With a token set, JSON and metrics both require `Authorization: Bearer …`. The health check remains available. Never put tokens in a query string.

The following PowerShell 7.4+ example generates a temporary token for the child process only, tests one request and stops that instance. For continuous use keep the process alive and provide the same secret to the scraper. The sample does not print or persist the token.

```powershell
$token = [Convert]::ToHexString([Security.Cryptography.RandomNumberGenerator]::GetBytes(32))
$app = Start-Process .\Pulse.exe -ArgumentList '--export-only' -WindowStyle Hidden -PassThru -Environment @{PULSE_EXPORT_TOKEN=$token}
try {
    Start-Sleep -Seconds 3
    if ($app.HasExited) { throw "Exporter exited with code $($app.ExitCode)" }
    Invoke-RestMethod 'http://127.0.0.1:49731/api/v1/gpus' -Headers @{Authorization="Bearer $token"}
} finally {
    if (!$app.HasExited) { $app.Kill(); $app.WaitForExit() }
    $token = $null
}
```

The token must contain 16–256 ASCII letters, digits or characters from `-._~+/=`. A token set without `--export-only`, an empty token or an invalid value causes exit code 2. Port conflicts in exporter mode cause exit code 1. An already running service retains its original settings. With no token configured, exporter mode still hides dashboard data but other local programs can read the summaries. Local HTTP is intended for one trusted user.

### Reading the data

- Each JSON response includes `api_version`, the application `version`, UTC Unix `sampled_at_ms` and `provider_ok`. Ignore unknown fields within v1. When `provider_ok` is false, session rows may be stale, unknown or absent. Host and GPU sampling continue.
- Missing numeric measurements are `null`. Percentages use 0–100. Byte values are rounded to whole bytes from source counters. A byte unit does not imply byte-level sensor accuracy. Device and process samples can cover different time windows.
- `gpus[].id` is a 16-digit hexadecimal Windows adapter LUID. Join by ID within a boot. Never use a list position or a model name as a key. A reconnected device may have a different ID. `pci` is a bus, device and function string without a PCI segment. It can be null and is unsuitable as a universal serial number. `vendor_id` is an integer.
- `physical_count` is the driver-reported number of physical adapters behind the logical adapter, or null. A known linked group is kept as one entry with `partial=true`, capacity and identity only. An ordinary machine with four individually enumerated cards gets four independent entries. A machine with no detected adapter gets an empty array. Partial reads must not be interpreted as idle time.
- `dedicated_used_bytes`, `reserved_bytes` and `shared_used_bytes` are separate fields. Older NVIDIA drivers can include the reserve in dedicated usage. Shared limits draw on host memory. Do not sum them across cards or add them to physical RAM.
- A session `key` is scoped to a single run. Use it to correlate samples within that run. It is derived with a randomized per-process hash. No original thread ID, path, project, title, prompt, process name, PID or model is exported. GPU models, hardware addresses, usage and timing can still identify a machine or reveal activity.
- `matched_processes` is the number of observed local processes associated with the root session. The CPU percentage is normalized to the machine. Working sets may include shared pages. I/O is read and write throughput. Aggregates use available readings only. No matched process means null load and an empty GPU array. Per-session GPU entries are sparse. `peak_percent` is the maximum observed process utilization for that card. Dedicated and shared allocations are summed independently. Unattributed work is never divided across sessions.
- `status` reflects the root turn, while `active_agents` counts visible active descendants. A root may be completed even while a tool continues to run.

### Prometheus

The scraper reads [Prometheus text format 0.0.4](https://prometheus.io/docs/instrumenting/exposition_formats/). All series are gauges. Each family has only one of the following label sets.

| Series | Labels |
| --- | --- |
| `pulse_provider_up`, `pulse_cpu_utilization_ratio`, `pulse_memory_used_bytes`, `pulse_memory_capacity_bytes`, `pulse_gpu_adapters` | none |
| `pulse_sessions` | `status` |
| `pulse_gpu_partial`, `pulse_gpu_utilization_ratio`, `pulse_gpu_temperature_celsius`, `pulse_gpu_power_watts` | `gpu_id` |
| `pulse_gpu_dedicated_used_bytes`, `pulse_gpu_dedicated_capacity_bytes`, `pulse_gpu_reserved_bytes`, `pulse_gpu_shared_used_bytes`, `pulse_gpu_shared_limit_bytes` | `gpu_id` |

Ratios range from 0 to 1. Unsupported sensors are omitted. When `pulse_provider_up` is 0, session series are omitted to avoid reporting stale counts as live data. The exporter uses no labels for session keys or process names.

To display all GPUs in Grafana use `100 * pulse_gpu_utilization_ratio` with a legend of `{{gpu_id}}`. To display the busiest device keep its label with `topk(1, pulse_gpu_utilization_ratio)`. Use `pulse_sessions{status="running"}` to count running main sessions.
