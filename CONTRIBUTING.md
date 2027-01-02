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

  The booking page is on http://localhost:8080/b/demo and the panel on
  http://localhost:5173/panel/ ([how to sign
  in](README.md#signing-in-to-the-panel)). No `just`? The README lists the plain commands.

## Before you open a pull request

```sh
just check    # fmt, clippy -D warnings, cargo deny, lint + typecheck of the web packages
just test     # every test, PostgreSQL included (uses the dev database)
just test-pages  # the booking page in Chromium, if you touched it or its API
just test-panel  # the same for the panel
```

The browser tests use ports 4180 and 4181, and those of the panel 4190 to 4192;
set `E2E_PORT` to use another one and those after it, for example to run two at
once.

- Work test-first: a failing test, the change, then the refactor.
- `tempro-core` keeps 100% line coverage (see the README, "Running tests").
- New migrations go in both `crates/storage/migrations/sqlite` and
  `crates/storage/migrations/postgres`, each as a pair `NNNN_name.up.sql` +
  `NNNN_name.down.sql`; `just db-reset` replays them from scratch. See
  [Migrations](#migrations).
- PostgreSQL roles: requests never run as the schema owner. Migrations use
  `TEMPRO_MIGRATION_DATABASE_URL` (owner); the server uses
  `TEMPRO_DATABASE_URL`, a login member of `tempro_app` without superuser or
  `BYPASSRLS` (`tempro_dev` in development, `tempro_server` in
  `docker-compose.yml`). New tables need grants to `tempro_app` and a
  row-level security policy in the PostgreSQL migration; if you change the
  roles, update both `deploy/dev/postgres-init/01-roles.sql` and
  `deploy/postgres/roles.sql`.
- The scripts of the booking page (`crates/api/assets`) have no build: the server
  only drops comment lines and indentation and adds versions to the imports. So
  no line starts with a `/* */` comment followed by code, and a new module goes
  into `SOURCES` (`crates/api/src/pages/assets.rs`) after those it imports. Keep
  them small (a test enforces 15 KB with gzip) and never put data into the page
  as HTML. `web/booking` lints, type-checks and tests them.
- The panel (`web/panel`) has to work under a Content-Security-Policy without
  inline scripts or styles and without other origins: `pnpm preview` and the
  browser tests send one. Its components in `src/components/ui` follow
  [shadcn/ui](https://ui.shadcn.com); add only those that are used. Its texts
  are in `src/text`, in both languages.
- Documentation and code comments are in English. The booking page speaks
  English and Spanish, so a new text needs both: those of the templates are in
  `crates/api/src/pages/text.rs`, those of the scripts in `crates/api/text`.
- Use [Conventional Commits](https://www.conventionalcommits.org) for commit
  messages.

## Migrations

- **The up follows expand/contract.** The previous release must keep working
  on the new schema: add first, and remove only in a later release, once
  nothing uses the old shape. Having a down does not change this rule.
- **The down restores the previous schema exactly**: tables, columns,
  indexes, constraints, triggers, functions, policies and grants. The storage
  tests fail when an up or a down is missing or has no statement, and they
  walk every version up, down and up again on both backends comparing the
  schema, so a new migration needs no new test for this. If there is nothing
  to undo in the schema, write `SELECT 1;` and a comment saying why.
- **What a down is for**: an operator who decides to go back with
  `tempro migrate --down-to <VERSION>` (the highest version to keep).
  A normal rollback does not run it; it only deploys the previous binary.
- **A down can lose data**: whatever was written since the up into what the
  up added is gone. Say in a comment at the top what is lost.
- In a down, do not use `IF EXISTS`: a missing object means the database is
  not what the migration left, and failing is right. Do not drop what may
  predate the migration or is shared: roles (cluster-wide) and extensions.
- Each down and its bookkeeping row commit in one transaction, one per
  version. A script starting with `-- no-transaction` gives that up and can
  stop half-way; avoid it unless PostgreSQL requires it.
- Never edit an up that was released: databases store its checksum, and both
  `migrate` and `--down-to` reject a different one.

## Useful recipes

| Recipe | Purpose |
|---|---|
| `just dev` | Run everything for development. |
| `just server` / `just panel` | Run only one of them. |
| `just test-pages` / `just test-panel` | Test the booking page or the panel in a browser. |
| `just seed` | Apply migrations and insert the demo data. |
| `just db-reset` | Start again from an empty database. |
| `just down` | Stop the development database. |
