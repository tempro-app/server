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
- `tempro-core`: availability engine. `Appointment` snapshots the service
  range and the blocked range applied at booking time; its bounds must be
  whole minutes.
- `tempro-core`: `BookableDay` lists the bookable starts of a service and
  validates a single start with the same rules: booking window, working time
  minus blocks, configurable buffer policy, business-wide grid and overlap
  with existing appointments. `check_start` builds the appointment with the
  validated `Appointment::new`, so a start that is not a whole minute (a
  business time zone with a seconds UTC offset) is rejected as `OffGrid`
  and never offered.
- `tempro-core`: the persisted blocked range always holds the full buffer;
  with `MayExceedClosing` the buffer may pass closing time but never a block.
- `tempro-core`: `any_professional_slots` ranks eligible professionals per
  start by service time booked on the calendar day and rejects repeated
  candidate ids.
- `docs/ARCHITECTURE.md`: the grid-independent double-booking guard that
  storage must enforce, and the persistence phase decisions (cancellation,
  atomic rescheduling, idempotency, schedule changes).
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

### Changed

- `tempro-core` (breaking): `WeeklySchedule` no longer owns a time zone;
  `WeeklySchedule::new` takes none and `WeeklySchedule::time_zone()` is
  removed.
- `tempro-core` (breaking): `WeeklySchedule::working_ranges(date, &TimeZone)`
  takes the time zone from the caller.
- `tempro-core` (breaking): schedule interval bounds (`DailyInterval::new`)
  must be whole minutes.
