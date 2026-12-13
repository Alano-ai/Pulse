# Security and privacy

Pulse is a local monitor for a trusted Windows desktop. It opens an IPv4 loopback HTTP listener. It has no remote listener, remote configuration, write API or background uploader. Do not expose it through a proxy, tunnel or port forward.

- The default dashboard has no user authentication. Its internal `/api/live` response includes session IDs, display names, paths, project names, models, process names and PIDs. A local application can send the request marker. Browser origin checks do not isolate local users.
- `--export-only` disables the dashboard and private feed. Set `PULSE_EXPORT_TOKEN` in the exporter's environment to require a bearer token for the versioned data and metrics. The health check is intentionally public. Restart to rotate a token. A previously running dashboard keeps its original configuration.
- Session keys are temporary pseudonyms. Timing, hardware details, usage and status remain sensitive. Review any downloaded snapshot before sharing it. Prometheus may persist metrics outside the Pulse process.
- The source adapter opens local SQLite indexes read-only. Matching reads a known tag from supported tool hosts in the monitored user session. Set `PULSE_DISABLE_TAGS=1` before launch to disable this association. Unmatched resources do not get assigned to a conversation.

## Reporting

Use the repository's private vulnerability reporting channel when enabled, or contact the maintainer privately. Include the app version, Windows build, launch mode, observed impact and steps using synthetic data. Do not post tokens, real session records or memory dumps in a public issue.
