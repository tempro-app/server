# Contributing to the tempro server

Thanks for helping! This file covers this repository; the organization
[contributing guide](https://github.com/tempro-app/.github/blob/main/CONTRIBUTING.md)
and the [CLA](https://github.com/tempro-app/.github/blob/main/CLA.md) apply too.

## Get it running

Pick one (details in the [README Quick start](README.md#quick-start)):

- **No install:** open a GitHub Codespace or the dev container
  (`.devcontainer/`), then run `just dev`.
- **Native:** install [rustup](https://rustup.rs), Docker, Node 24 with pnpm
  and [just](https://just.systems), then:

  ```sh
  just doctor   # tells you what is missing
  just dev      # PostgreSQL + migrations + demo data, server (auto-reload) and panel
  ```

  The server answers on http://localhost:8080/healthz and the panel on
  http://localhost:5173. No `just`? The README lists the plain commands.

## Before you open a pull request

```sh
just check    # fmt, clippy -D warnings, cargo deny, panel lint + typecheck
just test     # every test, PostgreSQL included (uses the dev database)
```

- Work test-first: a failing test, the change, then the refactor.
- `tempro-core` keeps 100% line coverage (see the README, "Running tests").
- New migrations go in both `crates/storage/migrations/sqlite` and
  `crates/storage/migrations/postgres`; `just db-reset` replays them from
  scratch.
- PostgreSQL roles: requests never run as the schema owner. Migrations use
  `TEMPRO_MIGRATION_DATABASE_URL` (owner); the server uses
  `TEMPRO_DATABASE_URL`, a login member of `tempro_app` without superuser or
  `BYPASSRLS` (`tempro_dev` in development, `tempro_server` in
  `docker-compose.yml`). New tables need grants to `tempro_app` and a
  row-level security policy in the PostgreSQL migration; if you change the
  roles, update both `deploy/dev/postgres-init/01-roles.sql` and
  `deploy/postgres/roles.sql`.
- Documentation, code comments and UI text are in English.
- Use [Conventional Commits](https://www.conventionalcommits.org) for commit
  messages.

## Useful recipes

| Recipe | Purpose |
|---|---|
| `just dev` | Run everything for development. |
| `just server` / `just panel` | Run only one of them. |
| `just seed` | Apply migrations and insert the demo data. |
| `just db-reset` | Start again from an empty database. |
| `just down` | Stop the development database. |
