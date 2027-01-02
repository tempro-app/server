# Changelog

All notable changes to this project are documented here.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/)
and the project adheres to [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Security

- The public booking API limits requests per client address
  (`TEMPRO_RATE_LIMIT__*`): `429 rate_limited` with `Retry-After`. **Behind a
  proxy set `TEMPRO_TRUSTED_PROXIES`**: without it `X-Forwarded-For` is ignored
  and all visitors share the limit of the proxy.
- New bookings can require Cloudflare Turnstile
  (`TEMPRO_TURNSTILE__SECRET_KEY`, `TEMPRO_TURNSTILE__HOSTNAMES`; off by
  default). `POST .../bookings` accepts `turnstile_token` and may answer
  `403 verification_failed` or `503 verification_unavailable`.
- **Upgrade:** Turnstile now needs `TEMPRO_TURNSTILE__SITE_KEY` beside the
  secret key. The server does not start with only one of them.
- `docker-compose.yml` (`postgres` profile): tempro now serves requests as
  `tempro_server`, a non-owner member of `tempro_app` without superuser or
  `BYPASSRLS`, so row-level tenant isolation holds; the owner `tempro` only
  runs migrations (`TEMPRO_MIGRATION_DATABASE_URL`). The new one-shot
  `postgres-roles` service creates or updates the roles from
  `deploy/postgres/roles.sql` on every start, idempotently.
  **Upgrade:** add `TEMPRO_APP_DB_PASSWORD` to `.env`; the `postgres` profile
  refuses to start without it, or when it equals `POSTGRES_PASSWORD` or
  contains characters that are not URL-safe.

### Added

- The first pages of the panel, in `web/panel`: signing in with a code, signing
  out of this browser or of all, and choosing a business, in English and
  Spanish. They run from Vite (`just dev`, <http://localhost:5173/panel/>); the
  server does not serve them yet.
- Owners and admins manage the business under `/v1/panel/businesses/{slug}`:
  services, professionals with their shifts, opening hours, and days off (the
  holidays of the business and the vacations of a professional). Each change
  says in `If-Match` which version it is based on, so nobody overwrites the
  change of somebody else. There are no pages for it yet.
- Owners and admins change the settings of the business with
  `PUT /v1/panel/businesses/{slug}/settings`: name, locale, how customers book,
  move and cancel, and which emails they get, each on its own, or none. The
  configuration now has `slug`, `settings` and `emails_available`, which says
  whether the server has a mail server. New error codes: `invalid_locale`,
  `invalid_booking_policy`, `invalid_customer_policy`, `invalid_reminder`.
- Owners and admins manage the members of the business, under
  `/v1/panel/businesses/{slug}/members`: who signs in, with which role and as
  which professional. Only the owner adds, changes or removes admins. It takes
  effect with the next request of the member.
- The owner can transfer the business to another member, under
  `/v1/panel/businesses/{slug}/ownership-transfer`. The offer lasts 7 days; the
  recipient accepts or declines it, and the owner may cancel it. The previous
  owner stays as an admin or leaves, as the offer says. Offering and accepting
  need a sign-in of the last 10 minutes. Both get an email when it is offered and
  when it is done. New error codes: `transfer_not_found`,
  `recent_sign_in_required`, `already_owner`, `transfer_pending`.
- `tempro owner transfer --business <slug> --email <email> [--remove-previous]`
  names another owner at once, for when the owner lost access.
- Migrations PostgreSQL 0009 and SQLite 0007: the `ownership_transfers` table.
  They only add. Reverting them drops the open offers and the notices that were
  not sent yet; who the owner is stays as it is.
- Migration PostgreSQL 0008: lets the application remove members and change
  their role and professional. It only grants; SQLite needs none.
- The public availability, booking and rescheduling respect the days off.
  Appointments that were there stay, and adding a day off says how many it
  affects.
- Migrations PostgreSQL 0007 and SQLite 0006: the `days_off` table and
  `business_settings.config_version`. They only add. While the previous version
  still runs, or after a rollback to it, it takes bookings on days off.
  Reverting them deletes the days off.
- Signing in to the business panel with a code of six digits sent by email,
  under `/v1/panel`: ask for a code, sign in, see the session, and sign out of
  this browser or of all. Members have a role: owner, admin or professional.
  It needs a mail server (`TEMPRO_SMTP__*`) and a
  `TEMPRO_PUBLIC_URL` with `https://`; without the first the answer is
  `503 sign_in_unavailable` and everything else works as before.
- `tempro owner add --business <slug> --email <email>` adds the first owner of a
  business. The demo business has `owner@example.com`.
- Migrations PostgreSQL 0006 and SQLite 0005: `members`, `panel_codes`,
  `panel_sessions` and `panel_devices`. They only add. Reverting them removes
  every member, owners included, and signs everybody out.
- Emails to customers who leave an address when they book: confirmation with a
  calendar file, reminder, change and cancellation, in Spanish or English, with
  a link that manages the booking. No server sends any until
  `TEMPRO_SMTP__HOST` and `TEMPRO_SMTP__FROM` are set; they also need
  `TEMPRO_PUBLIC_URL`. Delivery is at least once, so an email may be repeated.
  Bookings made before that get no reminder until they are moved. One address
  gets a limited number of them a day from each business.
- Each business chooses which of those emails its customers get, and how many
  hours before the appointment the reminder is sent (1 to 168). All are off by
  default, and are set with the panel API; the demo business has them on. The
  booking page only asks for an email address where some email can be sent.
- Migrations PostgreSQL 0005 and SQLite 0004: the `booking_email_tokens` table
  and the emails each business chose, in `business_settings`. They only add.
  After a rollback the previous version keeps working but does not accept the
  links of emails until the newer one is back. Reverting them makes those links
  stop working for good and forgets the choices.
- QR code of the booking page at `/b/{slug}/qr.svg`, to print. It needs the
  new setting `TEMPRO_PUBLIC_URL`, the address visitors use.
- Job queue in the database, run by the `worker` role: work stored in the
  transaction of a booking command is not lost when the server restarts, and
  is retried with backoff when it fails. Without a mail server no emails are
  stored, and the worker only looks for finished transfers to forget.
- Migrations PostgreSQL 0004 and SQLite 0003: the `jobs` table. They only add.
  Reverting them deletes the jobs that did not run and the record of the
  failed ones.
- Booking page at `/b/{slug}`, in the `api` role: a customer books from a phone
  with a name and a phone number, and views, moves or cancels the booking with
  a private link (`/b/{slug}/booking#<token>`). Spanish and English, light and
  dark, with a strict Content-Security-Policy, and the Turnstile widget when it
  is configured. Try it at `/b/demo`.
- Public booking API under `/v1/businesses/{slug}`, in the `api` role: public
  profile, availability, booking with a name and a phone, and viewing,
  cancelling and rescheduling with a secret manage token shown once. Accepts
  `Idempotency-Key`; every error has one JSON shape with a stable code. See
  `api/openapi.yaml`.
- Migrations PostgreSQL 0003 and SQLite 0002: business settings, opening
  hours, services, staff shifts and bookings. They only add, so the previous
  version keeps working on the new schema. Reverting them deletes that data,
  customer details of the bookings included.
- The demo business is bookable at `/b/demo` and `/v1/businesses/demo`. Seeding again
  completes a database seeded by an earlier version and never overwrites
  edits.
- Every migration has a down (`NNNN_name.up.sql` + `NNNN_name.down.sql`).
  `tempro migrate --down-to <VERSION>` reverts the applied migrations newer
  than `VERSION`, and `tempro schema-version` prints the highest one of the
  binary. **Reverting can lose data written since the migration**; a normal
  rollback does not run it, and migrations still follow expand/contract.
  Existing databases need no action: the up scripts did not change.
- `tempro serve` applies pending migrations on start
  (`TEMPRO_MIGRATE_ON_START`, default `true`); `tempro migrate` runs the
  embedded SQLite or PostgreSQL migrations. PostgreSQL migrations can run as
  the schema owner (`TEMPRO_MIGRATION_DATABASE_URL`) while the server
  connects as a member of `tempro_app`.
- `tempro seed-demo` and `TEMPRO_SEED_DEMO=true`: idempotent demo business
  with two professionals, for development and evaluation.
- Contributor setup: `justfile` (`just dev`, `test`, `check`, `db-reset`,
  `down`, `doctor`), `compose.dev.yml` (PostgreSQL 18 on 127.0.0.1:55432),
  a dev container with a PostgreSQL sidecar (Codespaces ready),
  `compose.try.yml` and `CONTRIBUTING.md`.
- `image` workflow: publishes `ghcr.io/tempro-app/tempro:edge` and
  `:sha-<short>` (linux/amd64) on every push to `main`.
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
- `tempro-core`: storage ports (`BookingStore`, `BlockStore`, `AgendaReader`,
  `StaffRegistry`) with typed identifiers, request types, idempotency types
  and `StorageError`; no IO and no async runtime dependency.
- `tempro-storage`: SQLite and PostgreSQL adapters for the ports with embedded
  migrations. Double-booking guard (PostgreSQL `EXCLUDE` constraint with
  `btree_gist`, SQLite `BEGIN IMMEDIATE` plus the overlap `SELECT`), forced
  row-level security for a non-owner application role, one-way cancellation,
  atomic in-place rescheduling that keeps the snapshot, serialized block
  merging with bounded retries and a conflict list, agenda loading by interval
  intersection, "any professional" booking with one savepoint per candidate,
  and idempotency keys (claim, replay, 422 on a different payload, 24 h expiry
  reclaimed atomically, rolled back with the command).
- CI: `postgres-adapter` job running the storage tests against a
  `postgres:18` service container.

### Changed

- A panic no longer ends the server (`panic = "unwind"` in release builds): the
  request gets a `500` in the usual shape, `outcome_unknown` if it could have
  changed something, and a job counts as a failed attempt.
- `/readyz` answers `503` while the database does not answer within 2 seconds,
  in every role. Unknown addresses and methods answer with the JSON error
  shape.
- The binary carries a time zone database, used where the system has none.
- `tempro-core` (breaking): `WeeklySchedule` no longer owns a time zone;
  `WeeklySchedule::new` takes none and `WeeklySchedule::time_zone()` is
  removed.
- `tempro-core` (breaking): `WeeklySchedule::working_ranges(date, &TimeZone)`
  takes the time zone from the caller.
- `tempro-core` (breaking): schedule interval bounds (`DailyInterval::new`)
  must be whole minutes.
