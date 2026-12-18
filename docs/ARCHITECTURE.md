# Architecture

Short overview of the server.

> **Status:** this describes the target design. Today only `TimeRange` and
> `WeeklySchedule` exist in `tempro-core`; the ports (`BookingRepo`,
> `Notifier`, `Clock`) and the `hub`, `hub-client`, `identity`, `jobs` and
> `notify` crates are not implemented yet. See the crate status table in the
> [README](../README.md).

## One binary, several roles

`tempro` is a modular monolith. The same binary runs:

- **Self-hosted**: every role in one process (`serve --role all`), SQLite by default.
- **Cloud (Kubernetes)**: one Deployment per role, same image:
  `api`, `realtime`, `worker`, `hub`. Roles can be combined (`--role api,realtime`).
- **Migrations**: `tempro migrate`, run as a Kubernetes Job before each rollout.

Every role exposes `/healthz` (liveness) and `/readyz` (readiness).
Pods are stateless: tokens for sessions, PostgreSQL `LISTEN/NOTIFY` between
replicas, `SELECT ... FOR UPDATE SKIP LOCKED` for the job queue.

## Hexagonal boundaries

```
             +-------------------- adapters --------------------+
  HTTP ----> | api (axum)        storage (sqlx)     notify       |
  CLI  ----> | bin/tempro        hub-client         jobs         |
             +-----------------------+--------------------------+
                                     | depends on
                                     v
                         core (pure domain, ports)
```

- `tempro-core` has **no** IO, async runtime, HTTP or database dependency.
  It defines value objects (`TimeRange`, `WeeklySchedule`, ...), domain
  services (availability) and **ports** (traits) such as `BookingRepo`,
  `Notifier`, `Clock`.
- Adapters implement ports and depend on core, never the other way around.
- All time logic uses `jiff`: civil times in the business time zone are
  converted to absolute instants with explicit DST handling.

## Quality gates

| Layer | Gate |
|---|---|
| `tempro-core` | 100% line coverage (CI fails below), property tests, mutation tests planned |
| Adapters | Integration tests against real SQLite and PostgreSQL |
| Panel | Vitest + Testing Library, Playwright end-to-end tests planned |
| Everything | `rustfmt`, `clippy -D warnings` (pedantic), `cargo-deny` |

## API contract

`api/openapi.yaml` is the single source of truth for clients. The API is
versioned (`/v1`) and only grows within a version. `/v1/meta` reports the
server version and roles so clients can adapt to older instances.
