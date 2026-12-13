# Contributing to Pulse

The release target is Windows x64 with the stable MSVC Rust toolchain. Use a Developer PowerShell with the Windows SDK, `rc.exe` and PowerShell 7.4+. Node.js 22+ runs the browser simulations and API contract checks. The Rust build and the JavaScript tests have no package dependencies.

```powershell
cargo fmt --all --check
cargo test --locked --offline
node --test tests/ui.test.cjs
cargo build --release --locked --offline
.\tests\Release.ps1
```

`Release.ps1` starts its own instances on 127.0.0.1:49732 and stops them after testing. Keep the port free. To verify a physical workstation with at least two adapters pass `-MinimumCards 2`. Point `CODEX_HOME` to an empty directory and set `PULSE_DISABLE_TAGS=1` to test without a session profile. Real session data is unnecessary for CI.

## Change boundaries

| Area | Entry point | Invariant |
| --- | --- | --- |
| Source integration | `src/provider.rs` | Read-only queries, cached session summaries, root mapping, separate minimal export query |
| Process accounting | `src/process.rs` | Current desktop, supported tool hosts, handle PID reuse, explicit opt-out |
| GPU sampling | `src/gpu.rs` | Bind by adapter identity, reject ambiguous hardware matches, preserve missing values |
| History | `src/frame.rs` | One aggregation for dashboard and API, time- and count-bounded history |
| Integration output | `src/api.rs`, `src/web.rs` | Allowlisted fields, versioned GET endpoints, local binding only |
| UI | `web/` | Preserve keyboard navigation and device selection through reorder and loss |

For a new session source, implement the metadata and summary projections together. Update the supported process hosts and identifier validation in the same change. Add synthetic fixtures for index absence, failed turns and child sessions. A display name change alone does not connect a new source.

For API changes, update `docs/openapi.json`, `docs/API.md` and the contract test together. Allow clients to ignore new optional properties. Use a new major URL version for incompatible changes. Keep metric labels bounded and omit unavailable readings.

Include the commands you ran and distinguish simulated topologies from physical hardware. Do not attach local databases, credentials, unredacted screenshots, profile paths or private feed captures. See [Security](SECURITY.md).
