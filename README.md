# tempro server

Server of [tempro](https://github.com/tempro-app), an open-source (AGPL-3.0)
booking platform for hair salons and barbershops with 0% commission.

One Rust binary is meant to run everywhere: the multi-tenant cloud, the hub,
and self-hosted installs. Today it ships as a Docker image; native installers
for Windows, Linux and macOS are planned. In Kubernetes the same
image runs with different roles (`--role api|realtime|worker|hub`); self-hosted
installs run every role in one process (`--role all`).

> **Status: early development.** Nothing here is production ready yet.

## Repository layout

Design overview: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

| Path | Status | Contents |
|---|---|---|
| `crates/core` | working | Pure domain (no IO): time ranges, weekly schedules (DST aware), appointments, the availability engine (slot listing, single-start validation, "any professional", booking policies), business configuration, customer details, manage tokens, and the members of a business and how they sign in. The persistence-side double-booking guard is specified in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md). Strict TDD, 100% line coverage enforced in CI, mutation tested. |
| `crates/api` | working | HTTP adapter (axum): `/healthz`, `/readyz`, `/v1/meta`, the public booking API (`/v1/businesses/{slug}`: profile, availability, book, view, cancel, reschedule), and a layer that adds the business site security headers. Requests are limited per client address, and new bookings can require Cloudflare Turnstile. The same role serves the booking page (`/b/{slug}`) that uses it, and the panel API (`/v1/panel`): signing in, managing settings, services, professionals, opening hours, days off and members, and transferring the ownership. The agenda is planned. |
| `crates/sites` | started | Business website rendering: sandboxed MiniJinja templates, allowlist HTML sanitizer, trusted page head, theme stylesheet and security headers. Site routes are planned. |
| `crates/storage` | working | SQLite and PostgreSQL adapters for the core storage ports (business configuration, bookings, cancellation, rescheduling, blocks, idempotency, job queue, links of emails, members, sessions and transfers of the ownership) with embedded, reversible migrations. |
| `crates/turnstile` | working | Cloudflare Turnstile adapter of the human verification port. |
| `crates/identity` | planned | Token verification; OIDC issuance on the hub. |
| `crates/hub`, `crates/hub-client` | planned | Hub module and the client instances use to talk to it. |
| `crates/jobs` | working | Worker of the database-backed job queue: at-least-once delivery, retries with backoff, leases that survive a crash. |
| `crates/notify` | working | Emails to customers over SMTP: confirmation with a calendar file, reminder, change and cancellation, in Spanish and English. Also the codes to sign in to the panel, and the notices of a transfer of the ownership. |
| `crates/locale` | working | Languages, calling codes and how prices are written, for the pages and the emails, and dates and times for the emails. The pages format those in the browser. |
| `bin/tempro` | working | CLI: `serve` (applies migrations on start), `migrate` (and `migrate --down-to`), `schema-version`, `seed-demo`, `owner add`, `owner transfer`, `--version`. The `api` role serves the public booking API and the panel API; the `worker` role runs the job queue, which sends the emails; the `realtime` and `hub` roles are accepted but only serve the probes and `/v1/meta`. |
| `web/booking` | working | Browser and unit tests of the booking page. Its templates, scripts and styles are in `crates/api`, embedded in the binary without a build step. |
| `web/panel` | started | Business panel (Vite, React, TypeScript, Tailwind), in English and Spanish: signing in and out, and choosing a business. The pages to manage it are planned. They run from Vite for now: they are not embedded in the binary yet, so no release or image serves them. |
| `api/openapi.yaml` | working | HTTP contract of the endpoints above. |

## Requirements

- Rust (the exact toolchain is pinned in `rust-toolchain.toml`; `rustup` installs it automatically)
- Node.js 24+ and pnpm (only for `web/panel` and `web/booking`)
- Docker (optional)

## Quick start

Three ways in, from "just look at it" to "change the code":

| I want to... | Do this | Needs |
|---|---|---|
| See it running | `docker compose -f compose.try.yml up` | Docker |
| Work on it on my machine | `just dev` | Rust (rustup), Docker, Node 24 + pnpm, [just](https://just.systems) |
| Work on it without installing anything | Open in a dev container or GitHub Codespaces | Docker + VS Code, or a browser |

### Try it (no build)

```sh
docker compose -f compose.try.yml up          # then open http://localhost:8080/b/demo
docker compose -f compose.try.yml down -v   # remove it and its data
```

This pulls `ghcr.io/tempro-app/tempro:edge` (the latest build of `main`),
stores its data in SQLite and inserts a demo business. Without Compose:

```sh
docker run --rm -p 127.0.0.1:8080:8080 -e TEMPRO_SEED_DEMO=true ghcr.io/tempro-app/tempro:edge
```

Then open <http://localhost:8080/b/demo> and book. The page uses a public JSON
API that you can also call yourself (use one of the returned starts):

```sh
api=http://localhost:8080/v1/businesses/demo
haircut=00000000-0000-4000-8000-00de00000201
curl "$api"
curl "$api/availability?service_id=$haircut&from=$(date +%F)&days=7"
curl "$api/bookings" -H 'Content-Type: application/json' -d '{
  "service_id": "'$haircut'", "start": "<start>",
  "customer": { "name": "Ana", "phone": "+34600111222" } }'
curl "$api/booking" -H "Authorization: Bearer <manage_token>"
curl -X POST "$api/booking/cancel" -H "Authorization: Bearer <manage_token>"
```

### Develop natively: `just dev`

```sh
just doctor   # what is installed, and how to install what is missing
just dev      # database + migrations + demo data, then server and panel
```

`just dev` starts PostgreSQL 18 (`compose.dev.yml`, `127.0.0.1:55432`),
applies the migrations, inserts the demo business, then runs the server on
http://localhost:8080 (rebuilt and restarted on every change with
[cargo-watch](https://github.com/watchexec/cargo-watch); without it, plain
`cargo run`) and the panel on http://localhost:5173/panel/ (Vite, proxies the API; to sign
in it needs [a mail server](#signing-in-to-the-panel)).
Ctrl+C stops both; the database keeps running until `just down`.

| Recipe | What it does |
|---|---|
| `just dev` | Everything above. |
| `just test` | All Rust tests (PostgreSQL tests included, against the dev database) and the unit tests of the web packages. |
| `just test-pages` | The booking page in Chromium, against the real server on SQLite. |
| `just test-panel` | The same for the panel. |
| `just check` | `cargo fmt --check`, clippy with warnings as errors, `cargo deny` (if installed), lint and typecheck of the web packages. |
| `just db-reset` | Delete the dev database and start again with fresh demo data. |
| `just down` | Stop the dev database (data is kept). |
| `just doctor` | Check the toolchain. |

Install `just` with `cargo install --locked just` (or `winget install Casey.Just`,
`brew install just`), and `cargo install --locked cargo-watch` for auto-reload.
The justfile works in PowerShell on Windows and in `sh` elsewhere.

**Without `just`**, the same steps by hand (Linux/macOS shell; on PowerShell
set the variables with `$env:NAME = "value"`):

```sh
docker compose -f compose.dev.yml up -d --wait
export TEMPRO_DATABASE_URL=postgres://tempro_dev:tempro_dev@127.0.0.1:55432/tempro
export TEMPRO_MIGRATION_DATABASE_URL=postgres://tempro:tempro@127.0.0.1:55432/tempro
export TEMPRO_SEED_DEMO=true
cargo run -- serve                                # terminal 1 (migrates + seeds on start)
pnpm --dir web/panel install && pnpm --dir web/panel dev   # terminal 2

# Tests, PostgreSQL ones included
TEMPRO_TEST_POSTGRES_URL=postgres://tempro:tempro@127.0.0.1:55432/postgres \
TEMPRO_REQUIRE_POSTGRES_TESTS=1 cargo test --workspace --locked

docker compose -f compose.dev.yml down -v         # stop and delete the dev database
```

**Database roles in development.** Like production, the server never
connects as the owner of the schema: migrations run as `tempro` (the owner,
`TEMPRO_MIGRATION_DATABASE_URL`) and the server connects as `tempro_dev`, a
login member of the non-owner `tempro_app` role (`TEMPRO_DATABASE_URL`), so
row-level security applies. Both roles and their development-only
passwords are created by `deploy/dev/postgres-init/01-roles.sql`.

### Dev container / Codespaces

Open the repository in VS Code and choose **Reopen in Container**, or
create a codespace on GitHub. `.devcontainer/` provides the pinned Rust
toolchain, Node 24, pnpm, `just`, `cargo-watch`, `psql` and a PostgreSQL
sidecar. The first creation builds everything (prebuilt codespaces skip
it); every start applies the migrations and the demo data. Then run
`just dev`; ports 8080 (server) and 5173 (panel) are forwarded.

## Running tests

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo nextest run --workspace --all-features --locked   # or: cargo test --workspace --locked

# File length limit (needs tempro-app/.github checked out next to this repository)
node ../.github/scripts/file-length.mjs .

# Domain coverage (requires cargo-llvm-cov); same gate as CI
cargo llvm-cov --package tempro-core --locked --fail-under-lines 100 --summary-only

# Domain mutation testing (requires cargo-mutants); same gate as CI: no mutant may survive
cargo mutants --package tempro-core --file 'crates/core/src/**/*.rs'
# On Windows add --gitignore true (node_modules symlinks under web/ break the copy)
```

Coverage is measured in lines and regions on the stable toolchain. Branch
coverage (`--branch`) needs a nightly toolchain and is not part of the stable
gate.

```sh
# Panel
cd web/panel
pnpm install
pnpm lint && pnpm typecheck && pnpm test --run

# Its build, in a browser and against the real binary, with the codes of its emails
cargo build --bin tempro
pnpm exec playwright install chromium
pnpm e2e
```

```sh
# Booking page, in a browser and against the real binary
cargo build --bin tempro
cd web/booking
pnpm install && pnpm exec playwright install chromium
pnpm lint && pnpm typecheck && pnpm test --run && pnpm e2e
BROWSERS=chromium,firefox,webkit pnpm e2e   # after installing the other two
```

## Running locally

```sh
cargo run -- serve --role all          # http://localhost:8080/healthz (SQLite in ./data)
TEMPRO_SEED_DEMO=true cargo run -- serve  # with the demo business: http://localhost:8080/b/demo
cargo run -- serve --role api,realtime # roles can be combined
cargo run -- --help
```

Configuration comes from defaults, an optional TOML file (`--config tempro.toml`)
and `TEMPRO_*` environment variables (nested keys use `__`, e.g.
`TEMPRO_LOG__FORMAT=json`). See [.env.example](.env.example).

| Variable | Default | Meaning |
|---|---|---|
| `TEMPRO_DATABASE_URL` | `sqlite://data/tempro.db?mode=rwc` | Database. On PostgreSQL, a member of the non-owner `tempro_app` role. |
| `TEMPRO_MIGRATION_DATABASE_URL` | `TEMPRO_DATABASE_URL` | PostgreSQL only: the schema owner, used to apply migrations. |
| `TEMPRO_MIGRATE_ON_START` | `true` | Apply pending migrations when `serve` starts. Set `false` where `tempro migrate` runs as a separate step (Kubernetes Job). |
| `TEMPRO_SEED_DEMO` | `false` | Insert the demo business on start (idempotent). Development and evaluation only. |
| `TEMPRO_PUBLIC_URL` | none | The address visitors open the server at, such as `https://book.example`: `http` or `https`, a host and an optional port, without a path. Needed for the [QR code](#qr-code) and for [emails](#emails-to-customers). [Signing in to the panel](#signing-in-to-the-panel) needs `https`. |
| `TEMPRO_TRUSTED_PROXIES` | none | Proxies whose `X-Forwarded-For` is believed: IP addresses or CIDR ranges, separated by commas. See [Behind a proxy](#behind-a-proxy). |
| `TEMPRO_RATE_LIMIT__READ_BURST`, `TEMPRO_RATE_LIMIT__READ_PER_MINUTE` | `60`, `120` | `GET` requests under `/v1/businesses/`, `/v1/panel/` and `/b/` one client may make at once, and regains per minute. |
| `TEMPRO_RATE_LIMIT__WRITE_BURST`, `TEMPRO_RATE_LIMIT__WRITE_PER_MINUTE` | `10`, `10` | The same for bookings, cancellations and changes, and for signing in. |
| `TEMPRO_TURNSTILE__SECRET_KEY` | none | Secret key of a Cloudflare Turnstile widget. Unset: bookings are not verified. Set it together with the site key. A blank variable counts as unset, so it does not turn off a key set in the file. |
| `TEMPRO_TURNSTILE__SITE_KEY` | none | Public site key of the same widget, for the booking page. The server does not start with only one of the two keys. |
| `TEMPRO_TURNSTILE__HOSTNAMES` | any | Sites whose tokens are accepted, separated by commas: bare host names such as `book.example`, without scheme, port, path or wildcard. |
| `TEMPRO_SMTP__HOST` | none | Mail server for the [emails to customers](#emails-to-customers) and the codes to [sign in to the panel](#signing-in-to-the-panel). Without any `TEMPRO_SMTP__` setting no email is sent. |
| `TEMPRO_SMTP__FROM` | none | Address of the sender, such as `bookings@book.example`, without a name: customers see the name of the business. Required with the host. |
| `TEMPRO_SMTP__TLS` | `starttls` | `starttls` (required, never skipped), `implicit` (TLS from the start) or `none`. |
| `TEMPRO_SMTP__PORT` | `587`, `465`, `25` | By default the usual one for each value of `TEMPRO_SMTP__TLS`. |
| `TEMPRO_SMTP__USERNAME`, `TEMPRO_SMTP__PASSWORD` | none | Login of the mail server, both or neither. Refused with `TEMPRO_SMTP__TLS=none`, unless the server is on the same machine. |

### QR code

`/b/{slug}/qr.svg` is a QR code that opens the booking page of the business,
ready to print at any size. It needs `TEMPRO_PUBLIC_URL`; without it the answer
is `404`. **Set the final domain before printing**: a printed code keeps the
address it was made with. The address is never taken from the request.

### Emails to customers

With a mail server, customers who leave an email when they book can get a
confirmation with a calendar file, a reminder, and a message when the booking is
moved or cancelled. They are in the language and time zone of the business. All
but the cancellation have a private link that manages the booking, so whoever
can read the email can also move or cancel it.

**Each business chooses** which of them its customers get, and how many hours
before the appointment the reminder is sent (1 to 168). They are all off until
it does, sending none is fine, and turning one off also stops those that wait.
Owners and admins choose with the panel API, which [has no pages for it
yet](docs/ARCHITECTURE.md#changing-the-settings). The demo business has them all
on, with a reminder 24 hours before. The booking page does not ask for an email
address when no email can be sent.

```sh
TEMPRO_PUBLIC_URL=https://book.example      # required: the links start with it
TEMPRO_SMTP__HOST=smtp.example.com
TEMPRO_SMTP__USERNAME=...
TEMPRO_SMTP__PASSWORD=...
TEMPRO_SMTP__FROM=bookings@book.example
```

The server does not start with incomplete or invalid settings. It does not
connect to the mail server at start: a wrong password shows in the logs as
`smtp_authentication` when the first email is sent. Set the same values for
the `api` role, which leaves the emails in the queue, and for the `worker`
role, which sends them.

- An email may arrive twice, for example if the connection is lost just after
  the mail server accepted it. Both copies have the same `Message-ID`.
- If the mail server fails, sending is tried again for two and a half to five
  hours, and then given up (see the failed jobs in the logs).
- A reminder that is late is only sent while at least 30 minutes are left before
  the appointment.
- Bookings made before the mail server was configured, or while the business
  had reminders off, get no reminder unless they are moved afterwards.
- An address gets at most about 20 emails about new, moved or cancelled bookings
  from one business in 24 hours, reminders apart, so nobody can fill the mailbox of somebody else.
- After a rollback to a version without emails, the links of the emails
  already sent do not open the booking until the newer version is back. The
  link shown when booking always works.

In development, `docker compose -f compose.dev.yml --profile mail up -d --wait`
starts [Mailpit](https://mailpit.axllent.org), which shows every email at
<http://127.0.0.1:8025> and delivers none. Use `TEMPRO_SMTP__HOST=127.0.0.1`,
`TEMPRO_SMTP__PORT=1025`, `TEMPRO_SMTP__TLS=none`, any sender, and
`TEMPRO_PUBLIC_URL=http://127.0.0.1:8080`. A demo business created by an earlier
version keeps its settings, so it sends none: use a new database.

### Signing in to the panel

The people of a business sign in with a code sent to their email, so it needs the
mail server of the previous section and `TEMPRO_PUBLIC_URL` with `https://`.
The pages are in `web/panel` and run from Vite, for development; the server does
not serve them yet. The API is under `/v1/panel` (see
[`api/openapi.yaml`](api/openapi.yaml)). Whoever runs the server adds the first
owner of each business:

```sh
tempro owner add --business my-salon --email ana@example.com
```

Run it with the same settings as the server, which can be running. It never
replaces anything: it fails if there is no such business, if it already has an
owner or if the email is already a member.

A code works once, for 10 minutes, in the browser that asked for it. A session
ends after 7 days without use, and 30 days after signing in. How it is protected,
and what it does not cover, is in
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md#signing-in-to-the-panel).

Owners and admins then manage the settings, services, professionals, opening hours, days off
and the other members: see [Managing the business from the
panel](docs/ARCHITECTURE.md#managing-the-business-from-the-panel). Only the owner
names admins.

The owner can offer the business to another member, who becomes the owner by
accepting within 7 days. When the owner lost access, whoever runs the server names
another one, who may be new:

```sh
tempro owner transfer --business my-salon --email luis@example.com
```

It takes effect at once. The previous owner stays as an admin, or is removed with
`--remove-previous`. Both get an email if the command runs with the mail settings
of the server: see [Transferring the
ownership](docs/ARCHITECTURE.md#transferring-the-ownership).

**In development**, start Mailpit and use the settings above with
`TEMPRO_PUBLIC_URL=http://localhost:8080`: only with `http://` on this machine
the cookies work without HTTPS. The demo business has the owner
`owner@example.com`. Codes are never logged: read them at
<http://127.0.0.1:8025>.

```sh
docker compose -f compose.dev.yml --profile mail up -d --wait
export TEMPRO_PUBLIC_URL=http://localhost:8080
export TEMPRO_SMTP__HOST=127.0.0.1 TEMPRO_SMTP__PORT=1025 TEMPRO_SMTP__TLS=none
export TEMPRO_SMTP__FROM=panel@book.example
just dev      # then open http://localhost:5173/panel/
```

Vite sends the API to `http://localhost:8080`, or to `PANEL_API` if it is set.
Without the pages:

```sh
panel=http://localhost:8080/v1/panel
json='Content-Type: application/json'; page='Sec-Fetch-Site: same-origin'
curl "$panel/sign-in/code" -H "$json" -H "$page" -d '{"email": "owner@example.com"}'
curl "$panel/sign-in" -c cookies -H "$json" -H "$page" \
  -d '{"challenge": "<challenge>", "code": "<code>"}'
curl "$panel/session" -b cookies
curl -X POST "$panel/sign-out" -b cookies -c cookies -H "$json" -H "$page"
```

### Protection against abuse

**Rate limit.** Each client address has one allowance for reading and another
for writing; beyond it the answer is `429` with `Retry-After`. An IPv6 /64
counts as one client, so whoever controls a larger block, such as a /48, has
one allowance for each /64 in it. Zero is refused at start; an empty variable
counts as unset. Refusals are logged at most once a minute, as a count
without addresses. Customers share addresses (the Wi-Fi of the shop, the CGNAT of a mobile operator), so think twice before
lowering the limit for writes. The counters live in memory: a restart forgets
them, and each replica or blue/green slot counts on its own, so N replicas
allow up to N times as much. Health, readiness, `/v1/meta` and `/assets/` are not limited.

**Turnstile.** With both keys, creating a booking needs a `turnstile_token`
from a widget rendered with `action: "booking"`; nothing else does. The server
must reach `challenges.cloudflare.com` over HTTPS. If it cannot, bookings are
refused with `503`: it fails closed. The start-up log says whether
verification is on. The booking page shows the widget, and only then does its
Content-Security-Policy allow Cloudflare; any other client of the API has to
show its own. For development use the
[test keys](https://developers.cloudflare.com/turnstile/troubleshooting/testing/)
of Cloudflare (their hostname is `example.com`), never in production.

#### Behind a proxy

By default the client is whoever opens the connection and forwarding headers
are ignored. Behind a proxy that makes **all visitors share one limit**, so
name the proxy in `TEMPRO_TRUSTED_PROXIES`. The header is then read from the
right, skipping trusted addresses; the first other one is the client, so what
a client writes into it has no effect. Entries must be plain addresses, without
ports.

Trust only addresses that nobody but your proxy can connect from. With the
`proxy` profile of `docker-compose.yml`, Caddy is on the Docker network of the
project:

```sh
docker network inspect <project>_default -f '{{range .IPAM.Config}}{{.Subnet}} {{end}}'
```

Trusting that subnet has a catch: connections to the **published port** of
tempro can arrive from the gateway of the same network, so whoever can reach
that port could forge its address. It is acceptable while `TEMPRO_HTTP_BIND`
is `127.0.0.1` (only programs on the host reach it) and unsafe with `0.0.0.0`.
This is why nothing is trusted by default.

### Schema version and reverting migrations

```sh
tempro schema-version           # highest migration of this binary, e.g. 3; opens no database
tempro migrate --down-to 1      # reverts every applied migration newer than 1
```

**`--down-to` can lose data**: whatever was written since those migrations
into what they added is gone. Back up and stop the server first. A normal
rollback does not run it: migrations follow expand/contract, so the schema
stays and only the binary goes back. Start that older binary with
`TEMPRO_MIGRATE_ON_START=false` and skip `tempro migrate`: both fail when the
database has a migration the binary does not know.

Run it with the binary that applied the migrations (an older one does not
have their downs and refuses), before deploying the older one, and as the
schema owner (`TEMPRO_MIGRATION_DATABASE_URL`). It refuses, without changing
anything, version 0, a version it does not know, and migrations whose content
differs from its own. On PostgreSQL, version 1 has no tenant isolation: the
application role loses all access until the migrations are applied again.

## Docker

```sh
cp .env.example .env    # edit it; .env is never committed
docker compose up -d    # profile from COMPOSE_PROFILES: sqlite, postgres, proxy
```

Choose exactly one of `sqlite` or `postgres` (they share the published port
and the data volume); `proxy` adds Caddy with automatic HTTPS. The
`postgres` profile refuses to start until `POSTGRES_PASSWORD` and
`TEMPRO_APP_DB_PASSWORD` are set, differ, and use only URL-safe characters
(`openssl rand -hex 32` produces suitable values). tempro applies pending
migrations when it starts.

> **With the `proxy` profile you must also set `TEMPRO_TRUSTED_PROXIES`** in
> `.env`, as explained in [Behind a proxy](#behind-a-proxy). It is empty by
> default, and then all visitors share one rate limit: a single busy client
> makes the server answer `429` to everybody.

PostgreSQL roles in the `postgres` profile:

- `tempro` (`POSTGRES_PASSWORD`) owns the schema and is a superuser in the
  official image. tempro uses it only to run migrations
  (`TEMPRO_MIGRATION_DATABASE_URL`).
- `tempro_server` (`TEMPRO_APP_DB_PASSWORD`) is the login tempro serves
  requests with (`TEMPRO_DATABASE_URL`): a member of `tempro_app`, not a
  superuser, no `BYPASSRLS`, owns nothing, so row-level tenant isolation
  holds.

The one-shot `postgres-roles` service creates or updates both `tempro_app` and
`tempro_server` from `deploy/postgres/roles.sql` on every `docker compose up`,
so keep the `deploy/` directory next to `docker-compose.yml`. It is
idempotent: it also works on a `postgres-data` volume created by an earlier
version, and a changed `TEMPRO_APP_DB_PASSWORD` takes effect on the next
`docker compose up -d`. Changing `POSTGRES_PASSWORD` in `.env` does not
change it inside an existing volume; run `ALTER ROLE tempro PASSWORD ...` in
`psql` as well.

Upgrading an existing `postgres` install: add `TEMPRO_APP_DB_PASSWORD` to
`.env` (see `.env.example`), update `docker-compose.yml` and `deploy/`, then
`docker compose up -d`. No data migration is needed.

| Variable | Default | Meaning |
|---|---|---|
| `TEMPRO_HTTP_BIND` | `127.0.0.1` | Host address tempro's plain HTTP port is published on. Keep the default so it is never exposed to the network; set `0.0.0.0` only to reach tempro without the proxy, for example inside a salon's trusted LAN. |
| `TEMPRO_HTTP_PORT` | `8080` | Host port for it (the container always listens on 8080). |
| `TEMPRO_SHUTDOWN__DRAIN_DELAY_SECS` | `0` | Seconds to keep serving after `/readyz` turns unavailable on shutdown. |
| `TEMPRO_SHUTDOWN__TIMEOUT_SECS` | `20` | Upper bound, in seconds, for in-flight requests once the listener closes. |

On shutdown (SIGTERM or Ctrl+C) `/readyz` turns unavailable first, the server
keeps serving for the drain delay, then it stops accepting connections and
waits at most the shutdown timeout for in-flight requests. A second signal
exits immediately. Compose gives the containers a 30 s `stop_grace_period`
before Docker kills them; keep it above drain delay + timeout.

The image (`ghcr.io/tempro-app/tempro`) is distroless, runs as a non-root user
and works with a read-only root filesystem; only `/data` is writable.

## Security of business sites

Business websites are rendered from templates contributed to the
[templates repository](https://github.com/tempro-app/templates). Its validator
is only an early warning for contributors; the server treats every template as
untrusted and protects each page with three independent layers
(`crates/sites`):

1. **Sandboxed rendering.** Templates are loaded from an in-memory set (no
   filesystem loader, so `include`/`extends`/`import` cannot leave the set and
   names with `..`, absolute paths or backslashes are rejected). HTML
   autoescaping is forced, the `safe` filter is removed, missing values are
   errors (truthiness checks of optional fields still work), and fuel,
   recursion and output size limits stop runaway templates. A `safe_url`
   filter is available to template authors.
2. **Allowlist sanitizer.** Every rendered body passes through
   [ammonia](https://github.com/rust-ammonia/ammonia) with an allowlist of
   layout, text, list, table and image elements. Only `https:`, `tel:` and
   `mailto:` URLs, fragments and same-site relative URLs survive (checked after
   entity decoding, so whitespace, tabs and mixed case cannot hide
   `javascript:`). Scripts, event handlers, `<style>` and `style`, iframes
   (maps are plain links), forms, SVG, MathML, `<meta>`, `<base>` and
   `<link>` are removed, and links get `rel="noopener noreferrer"`. The
   template's `<head>` is discarded: the server builds the document head from
   validated data, and theme options (colors) are served as a generated
   stylesheet instead of inline CSS.
3. **Security headers.** Site responses carry a strict
   Content-Security-Policy (`default-src 'none'`; images, styles and fonts only
   from the server; `base-uri`, `form-action` and `frame-ancestors` set to
   `'none'`), `X-Content-Type-Options: nosniff`, `Referrer-Policy:
   same-origin`, `X-Frame-Options: DENY` and same-origin COOP/CORP.

A regression suite (`crates/sites/tests`) replays every known bypass of the
templates validator, renders the real `classic-barber` template and runs a
property test with hostile business data.

## Contributing

Start with [CONTRIBUTING.md](CONTRIBUTING.md) (setup in two minutes, the
checks to run) and the organization [contributing guide](https://github.com/tempro-app/.github/blob/main/CONTRIBUTING.md).
Contributions require signing the [CLA](https://github.com/tempro-app/.github/blob/main/CLA.md).
We work test-first: write the failing test, make it pass, then refactor.

## License

[GNU Affero General Public License v3.0](LICENSE).
