# Changelog

All notable changes to this project are documented here.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/)
and the project adheres to [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- Cargo workspace with `core`, `storage`, `api`, `identity`, `hub`,
  `hub-client`, `notify`, `jobs` crates and the `tempro` binary.
- `tempro-core`: `TimeRange` (half-open, validated) and `WeeklySchedule`
  (per-weekday civil intervals resolved to instants, DST aware).
- `tempro-api`: `/healthz`, `/readyz` and `/v1/meta`.
- `tempro` CLI: `serve --role <all|api|realtime|worker|hub>` (combinable),
  `migrate`, `--version`; configuration from file and environment.
- Business panel skeleton (Vite + React + TypeScript).
- Dockerfile (distroless, non-root) and Compose profiles `sqlite`, `postgres`, `proxy`.
- Graceful shutdown: `/readyz` turns unavailable on SIGTERM/Ctrl+C, optional
  drain delay, bounded drain timeout (`TEMPRO_SHUTDOWN__*`).
- `tempro-sites`: server-side protection for business website templates:
  sandboxed MiniJinja renderer (in-memory template sets, forced HTML
  autoescaping, no `safe` filter, fuel/recursion/output limits, `safe_url`
  filter), ammonia allowlist sanitizer for every rendered body, trusted
  document head, generated theme stylesheet and site security headers (strict
  CSP, `nosniff`, referrer and framing policies), with a regression suite of
  known template validator bypasses.
- `tempro-api`: `with_site_security_headers` layer for business site routes.
