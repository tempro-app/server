# Architecture

Short overview of the server.

> **Status:** this describes the target design. Today `tempro-core` contains
> the availability engine, the configuration and customer value objects and
> the ports; `tempro-storage` implements the storage ports for SQLite and
> PostgreSQL (see [Persistence implementation notes](#persistence-implementation-notes));
> `tempro-api` serves the [public booking API](#public-booking-api) and the
> [booking page](#booking-page) over them;
> `tempro-turnstile` verifies new bookings with Cloudflare;
> `tempro-jobs` runs the [job queue](#job-queue), and `tempro-notify` sends the
> [emails to customers](#emails-to-customers) from it. Members of a business can
> [sign in to the panel](#signing-in-to-the-panel), whose API manages
> [the business](#managing-the-business-from-the-panel) and
> [its members](#managing-the-members), and whose owner can
> [transfer it](#transferring-the-ownership). The [panel](#the-pages-of-the-panel)
> has its first pages. The agenda, realtime and the `hub`, `hub-client` and `identity`
> crates are not implemented yet. See the crate status table in the [README](../README.md).

## One binary, several roles

`tempro` is a modular monolith. The same binary runs:

- **Self-hosted**: every role in one process (`serve --role all`), SQLite by default.
- **Cloud (Kubernetes)**: one Deployment per role, same image:
  `api`, `realtime`, `worker`, `hub`. Roles can be combined (`--role api,realtime`).
- **Migrations**: `tempro migrate`, run as a Kubernetes Job before each rollout.
  They follow expand/contract, so a normal rollback only deploys the previous
  binary and leaves the schema alone. Every migration also has a down, run
  only by an explicit `tempro migrate --down-to <VERSION>`, which can lose the
  data written since the up.

Every role exposes `/healthz` (liveness) and `/readyz` (readiness: it also
fails while the database does not answer a ping within 2 seconds; the ping has
a connection of its own, so a busy pool is not an outage; on SQLite it reads
the file). Only the
`api` role serves the business endpoints and the booking page.
Pods are stateless: tokens for sessions, PostgreSQL `LISTEN/NOTIFY` between
replicas, `SELECT ... FOR UPDATE SKIP LOCKED` for the job queue.

## Hexagonal boundaries

```
             +-------------------- adapters --------------------+
  HTTP ----> | api (axum)        storage (sqlx)     notify       |
  CLI  ----> | bin/tempro        hub-client         jobs         |
             | turnstile (hyper)                                 |
             +-----------------------+--------------------------+
                                     | depends on
                                     v
                         core (pure domain, ports)
```

- `tempro-core` has **no** IO, async runtime, HTTP or database dependency.
  It defines value objects (`TimeRange`, `WeeklySchedule`, ...), domain
  services (availability) and **ports** (traits) such as `BookingStore`,
  `JobQueue`, `HumanVerifier`, `EmailSender`, `Clock`.
- Adapters implement ports and depend on core, never the other way around.
- `tempro-locale` is pure too: languages, calling codes and how prices are
  written, for the pages and the emails, and dates and times for the emails. The
  pages format dates and times in the browser, with `Intl`.
- All time logic uses `jiff`: civil times in the business time zone are
  converted to absolute instants with explicit DST handling.

## Availability engine (`tempro-core::availability`)

Pure functions over three inputs: the `BusinessCalendar` (time zone, opening
hours, days the business is closed, `BookingPolicy`), one `ProfessionalAgenda`
(weekly shifts, days off, active appointments, blocks) and a `ServiceTiming` (duration and buffer). A
`BookableDay` is prepared per professional and date and answers both
`available_starts` (what customers see) and `check_start` (what the booking
command validates) with the same predicates, so the listing is exactly the
set of grid starts the validator accepts.

### Rules

A start is accepted iff all of these hold (details in the module docs):

1. **Window:** `now + min_advance <= start <= now + max_advance`, inclusive.
2. **Working time:** the service lies inside one working range:
   business opening hours ∩ professional shifts − blocks, with touching
   intervals joined. A day off of the business or of the professional leaves
   none on that date.
3. **Buffer** (`BufferPolicy`, business-wide): the blocked range is always
   the full `[start, start + duration + buffer)`. `WithinWorkingHours`
   requires it to end inside that working range; `MayExceedClosing` lets the
   buffer run past the end of the range into time nobody works (closing,
   end of shift, break). The service itself always ends inside working time.
4. **Grid:** `start = anchor + k * step`, anchor = first opening instant of
   the business that date, `k >= 0`, absolute time.
5. **Free:** the new blocked range overlaps no block and no existing
   appointment's blocked range.

### Decisions

| Decision | Reason |
|---|---|
| Appointments snapshot `start`, `service_end`, `blocked_until` (`Appointment`) | Changing a service's duration or buffer never changes existing bookings; the engine never re-derives an old booking's buffer. |
| Blocks (breaks, absences of part of a day) are removed from working time | The service never overlaps a block, exactly like it never runs past the end of a shift. |
| The persisted blocked range is always the full `[start, start + duration + buffer)`; `MayExceedClosing` never cuts it | A cut snapshot would lose the buffer forever: deleting the block or extending the shift that cut it would allow a back-to-back booking with no cleaning time. The snapshot never shrinks when schedules or blocks change. |
| Under `MayExceedClosing` the buffer may pass a shift end or closing, but not a block (`Rejection::Taken`) | Intentional asymmetry: the end of a shift is free time, a block is occupied time stored in the guarded table, so an overlap would also violate the storage constraint. `WithinWorkingHours` treats both the same (`BufferOutsideWorkingHours`). |
| Grid anchored to the business opening, absolute steps | Same grid for every professional; starts stay on the opening hours; no duplicated or missing starts on DST days. After a DST transition inside the opening hours wall-clock starts shift by the offset change modulo the step. |
| A day off empties the working time of its dates and touches nothing else (`DayOff`, civil dates in the time zone of the business) | The anchor still comes from the opening hours, so the grid of the other professionals does not move. Being dates, they survive a change of time zone and days of 23 or 25 hours. |
| The grid is presentation only | It moves when the opening hours or the step change and different services interleave on it, so it cannot prevent double booking. Only the overlap guard does. |
| Off-grid starts are rejected (`Rejection::OffGrid`) | API clients cannot book arbitrary minutes; a client with a stale grid gets a clean rejection and fresh slots. |
| Durations, buffers, steps, schedule bounds and `Appointment` bounds are whole minutes | Every offered and persisted instant is a whole minute, whatever the blocks; with a UTC offset that has seconds every grid point is `OffGrid`, so nothing is offered. |
| `WeeklySchedule` has no time zone; the business provides it | A business and its professionals can never disagree on the time zone. |
| "Any professional" ranks candidates by booked service time on the calendar day (business time zone, 23/25 h on DST days, including appointments outside the current working time), then id; repeated candidate ids are rejected | Spreads the load; deterministic order the booking command can retry in; a repeated id is a caller bug. |

### Known limitations

- Working intervals end at 23:59 at the latest (24:00 is not representable),
  so the last minute of a day is never bookable and overnight shifts are not
  supported.
- Ambiguous wall-clock bounds in a fall-back fold resolve to the earlier
  instant: an interval `[01:00, 02:30)` on the fall-back night ends at the
  first 02:30. Bounds inside a spring-forward gap resolve to the transition.
- With a split opening (09:00-14:00, 16:10-20:00) the afternoon follows the
  morning grid (16:15, 16:30, ...).

## Double-booking protection (storage contract)

The core decides *whether a start is acceptable*; storage guarantees that
two active appointments of one professional never overlap, **independently
of any grid, step, service or schedule version**. The rule is
`Appointment::conflicts_with`: half-open blocked ranges `[start,
blocked_until)` overlap; adjacency is not a conflict. Every adapter must
enforce exactly that inside the booking transaction.

**Persisted per agenda entry** (one table, `agenda_entries`, for
appointments and blocks): `id`, `tenant_id`, `staff_id`, `kind`
(`appointment` | `block`), `booking_id` (appointments: the booking that owns
them), `start_at`, `service_end` (appointments), `blocked_until` (snapshot
from `Appointment::blocked_range()`; for blocks, their end), `status`
(`active` | `cancelled`). SQL columns use the schema's `staff_id`; the core's
"professional" is the same entity.

Table constraints (both backends):

- `tenant_id`, `staff_id`, `kind`, `start_at`, `blocked_until` and `status`
  are `NOT NULL`; `service_end` is `NOT NULL` for appointments.
- `FOREIGN KEY (tenant_id, staff_id) REFERENCES staff (tenant_id, id)`, so a
  row can never land in another tenant's partition of the overlap guard.
- `CHECK (kind IN ('appointment', 'block'))` and
  `CHECK (status IN ('active', 'cancelled'))`: an unknown status would
  escape the `status = 'active'` predicate.
- `CHECK (blocked_until > start_at)`; for appointments
  `CHECK (blocked_until >= service_end AND service_end > start_at)`.
  `tstzrange(start_at, NULL)` would block the agenda forever.

Because the engine never lets an appointment's blocked range overlap a
block, blocks share the same guard: creating a block over an active
appointment fails until the appointment is moved or cancelled. The block
command merges overlapping blocks of the same professional before
inserting; that read-then-write runs serialized per professional (lock the
staff row with `SELECT ... FOR UPDATE`, or an advisory lock keyed by
`(tenant_id, staff_id)`; SQLite is already serialized by `BEGIN
IMMEDIATE`), or retries the merge on `23P01`.

**PostgreSQL:**

```sql
CREATE EXTENSION IF NOT EXISTS btree_gist;
ALTER TABLE agenda_entries ADD CONSTRAINT agenda_entries_no_overlap
  EXCLUDE USING gist (
    tenant_id WITH =,
    staff_id WITH =,
    tstzrange(start_at, blocked_until, '[)') WITH &&
  ) WHERE (status = 'active');
```

Row-level security scopes every row by `tenant_id`, and only holds when:

- every tenant table has `ENABLE ROW LEVEL SECURITY` **and** `FORCE ROW
  LEVEL SECURITY` (otherwise the table owner bypasses it);
- each policy has both `USING (tenant_id = current_setting('app.tenant_id')::uuid)`
  and the same `WITH CHECK`, so rows cannot be written into another tenant;
- the application role is neither the table owner nor a superuser and has
  no `BYPASSRLS`; the RLS tests run as that same role;
- the tenant is set per transaction with `SET LOCAL app.tenant_id` (or
  `set_config('app.tenant_id', ..., true)`), never per session, so a pooled
  connection cannot carry another tenant's context.

There are two exceptions, each a policy of its own that only one kind of
transaction turns on, always with `set_config(..., true)`:

- the job worker serves every tenant: it sets `app.job_worker`, and only `jobs`
  has policies for it (see [Job queue](#job-queue));
- signing in starts without a tenant: it sets `app.member_email`, which shows the
  memberships of that one email, or `app.panel_sign_in`, for three tables that
  belong to no tenant (see [Signing in to the panel](#signing-in-to-the-panel)).

SQLSTATE `23P01` (exclusion violation) maps to the domain error "slot
taken".

**SQLite:** `BEGIN IMMEDIATE` (single writer) → reload the agenda and
re-run `BookableDay::check_start` → `SELECT` any active entry of the same
tenant and professional with `start_at < :blocked_until AND :start <
blocked_until` → `INSERT` → `COMMIT`. Every query is scoped by `tenant_id`.

**Booking command (both backends):** inside the transaction, re-validate
with the current schedules, appointments and blocks (`check_start`), then
insert the returned `Appointment`. For "any professional", try the
candidates of the chosen `OpenSlot` in order; on a conflict move to the
next one (PostgreSQL: one `SAVEPOINT` per attempt). If all fail, return
"slot taken" with freshly computed slots. Availability queries may read
stale data; that can only cause a rejection at commit, never an overlap,
because the constraint (or the serialized check) is the source of truth.

**Required adapter tests:** 100 concurrent bookings of the same interval
store exactly one; concurrent overlapping bookings on different grids
(e.g. 30 min at 09:15 and at 09:20) store exactly one; concurrent "any
professional" bookings never overlap per professional; the same
professional id in two tenants never conflicts, and no query reads across
tenants.

## Public booking API

A customer without an account sees a business, books with a name and a phone,
and manages the booking with a secret token. The endpoints, their fields and
every error code are in [`api/openapi.yaml`](../api/openapi.yaml).

> Phones are not verified, so the limit of bookings per phone does not stop
> someone from filling an agenda with many numbers. The two protections below
> make that slow and expensive: configure both before a real business is
> reachable from the internet.

**Layers.** `tempro-core` holds the value objects (`Slug`, `PhoneNumber`,
`CustomerName`, `ManageToken`, ...), the policies and the ports. The handlers
of `tempro-api` only translate HTTP; the use cases (`business/flow.rs`) are
generic over the ports, and the clock and the randomness are injected (`Clock`,
`Entropy`), so every test is deterministic.

**Client address.** `client.rs` starts from the peer of the TCP connection.
Only when that is a trusted proxy (`TEMPRO_TRUSTED_PROXIES`, empty by default)
does it walk `X-Forwarded-For` from right to left, all header lines together,
over trusted addresses to the first other one. A malformed entry ends the walk
at the last valid address. The leftmost value is never trusted for being
leftmost: the client writes it. A range that trusts every address is refused.
When the peer is unknown (a wiring mistake) all requests share one counter and
an error is logged once; the limit never turns itself off.

**Rate limit.** A middleware of the `/v1/businesses/`, `/b/` and `/v1/panel/`
routes, before the body is read and before the store is used. Reads and writes have a GCRA counter
each (`governor`) per IPv4 address or IPv6 /64. Counters that are full again
are dropped every 10 seconds; while 100,000 clients are remembered, every
client uses one of 4,096 shared counters, so memory is bounded and nobody goes
unlimited. Refusals are logged as counts, at most once a minute. The
counters are local to the process: a restart or a blue/green switch resets
them, and with several replicas the effective limit is multiplied. A shared
store would be needed to change that. Defaults allow for shared addresses
(shop Wi-Fi, mobile CGNAT): 60 reads then 120 per minute, 10 writes then 10
per minute.

**Human verification.** `HumanVerifier` is a port of `tempro-core`;
`tempro-turnstile` implements it with Cloudflare Turnstile, and without its
keys there is no verifier. Only creating a booking asks for it, in this
order: validate the request, resolve the slug, look for a replay, verify,
book. Tokens are good for one use, so:

- a genuine retry replays before anything is verified, without a new token;
- identical simultaneous requests send Cloudflare the same `idempotency_key`,
  derived from the business, the `Idempotency-Key` and the token, so none of
  them counts as a second use. The business takes part so that one token
  cannot serve several;
- when the verification of a keyed request fails, the replay is looked up once
  more: its twin may have finished meanwhile.

The token is not part of the payload hash. It is refused (`403`) when it is
missing, invalid, expired, spent, from another hostname (if hostnames are
configured) or from an action other than `booking`; an absent action passes,
because the test keys send none. A wrong hostname or action is also logged, at
most once a minute, because it may be a mistake of the operator. When
Cloudflare does not answer, or complains about our secret or request, bookings
fail closed with `503`; the latter is logged as an error. Limits: 3 s to connect, 5 s in total, one repetition, no
redirects, replies up to 16 KiB. The adapter uses `hyper` with `rustls`, `ring`
and the root certificates of the system, like `sqlx`. The server
refuses to start with a secret key and no site key, or the other way round.

**From slug to tenant.** `business_slugs` holds only a public slug and a
tenant id. It is the one table without row-level security, because it is read
before there is a tenant; the application role can read and insert, not change
or delete. A slug never changes and is never reused. Everything else is
tenant-scoped.

**Configuration.** Settings, opening hours, services, professionals and their
shifts are read in one snapshot together with each `config_version`. Every
write of the configuration bumps the version of the professionals it affects,
in the same transaction. A booking command made with an older version fails
with `StaleConfiguration`; the API reloads and retries a few times, then
answers `503`. Services are deactivated, never deleted. A professional without
a public name (created before this API existed) is not listed.

**Bookings.** The `bookings` row is written in the transaction of the agenda
entry. It snapshots the service, the price and the customer's details, and
keeps the source and the token hash. Status and times live only in
`agenda_entries`. There is no customers table yet.

**Manage token.** 32 random bytes, shown once as 64 hexadecimal digits; only
the SHA-256 is stored, and it is looked up inside the tenant. It travels in the
`Authorization` header, never in a URL. It expires 7 days after the
appointment ends (`MANAGE_TOKEN_GRACE`); the expiry is derived from the agenda
entry, so it follows a reschedule. A missing, malformed, unknown, expired or
foreign token gets the same `401`.

**Rules checked inside the transaction.** The minimum notice for customers,
and the maximum of future active bookings per phone (2 by default). On
PostgreSQL two professionals are two different locks, so the phone has an
advisory transaction lock of its own. Locks are always taken in the order
idempotency key, staff rows by ascending id, phone; nothing is locked after
the phone, so commands cannot deadlock each other. The phone is checked only
once a professional can really take the start: any other start gets the same
answer whether or not the phone is at its limit. Writes of the configuration
lock the tenant's configuration first and then the staff rows, in the same
ascending order; bookings never take the first one.

**Repeated requests.** The payload hash covers the normalized request, so
another spelling of the same phone or instant is the same request. A replay is
looked up before the start or the service is checked: it works after the slot has passed or
the service is gone. It never resends the token (`manage_token: null`), so a
client that loses the first response cannot manage that booking online. When
the database is lost during the `COMMIT`, nobody knows whether the change was
stored: the answer is `500 outcome_unknown`, not a `503` that invites a retry,
and only the same key makes repeating it safe.

**Privacy.** Types with personal data or secrets redact their `Debug`. Error
messages never echo the request and `5xx` never say what failed. A test runs
every endpoint at the `TRACE` level and searches the logs, those of the
database drivers included, for tokens, names, phones and emails. Every
response of these endpoints is `Cache-Control: no-store`.

## Booking page

`/b/{slug}` books and `/b/{slug}/booking` shows, moves or cancels a booking.
They are part of `tempro-api` (`pages.rs`) and of the `api` role.

**Rendering.** Askama templates, checked at compile time and escaped by
default, render the name, the services and the professionals, so the first
response is useful before any script. What the scripts need travels in a
`<script type="application/json">` block with `<`, `>`, `&`, U+2028 and U+2029
escaped. The language is Spanish or English, from the locale of the business;
error pages of an unknown business follow `Accept-Language`. Dates and times
are always in the time zone of the business, and the page says so when the
device is in another.

**Scripts.** Plain ES modules in `crates/api/assets`, without a framework or a
build, typed with JSDoc and checked by `web/booking`. They only call the public
API. The server drops comment lines and indentation, and a test keeps all of them together
under 15 KB with gzip. Text from the business or the customer is never parsed
as HTML.

**Assets and blue/green.** An asset has a fixed path and the hash of its
content in the query (`/assets/book.js?v=...`), also in the imports between
modules. Any version of the server answers with the content it has: `immutable`
for a year if the hash is that of its content, `no-cache` otherwise. During a
switch a page may therefore load a script of the other version, but never keeps
it.

**Manage token.** It is only in the fragment of the link
(`/b/{slug}/booking#<token>`), which browsers do not send, and goes to the API
in the `Authorization` header. The device also keeps it in `localStorage` until
the link expires or the booking is cancelled. The customer's name, phone and
email are kept there without expiry. "Forget my details" removes everything.

**Email address.** The form only asks for one where the business sends some
email and there is a mail server. Elsewhere the server puts an empty hidden list
in the place of the field, whose value is always empty: the scripts are the
same, and an address remembered from an earlier booking is neither shown nor
sent. It stays remembered for when there are emails again; clearing the visible
field forgets it. The JSON API accepts an address in any case.

**Writes.** Each has an `Idempotency-Key` that is kept, across reloads too,
while the content is the same; `sessionStorage` holds it with the content, so
with the customer's details, until it succeeds or is forgotten. If the result is
unknown and the customer confirms something else, the page first offers to
check the earlier booking, by repeating it with its key, or to book anyway. A
key older than 23 hours is not repeated, because the server forgets it after 24:
then the page sends the customer to the business instead of checking. When the
answer with the token was lost, the page says that the booking exists but
has no link.

**Moving.** Availability counts the booking being moved as busy, so times that
overlap it are not offered.

**QR code.** `/b/{slug}/qr.svg` encodes `{public_url}/b/{slug}?src=qr`. The
address comes only from `TEMPRO_PUBLIC_URL`, never from the request, because a
printed code cannot be corrected; without the setting the route is a 404.
`src=qr` changes nothing on the page: it is there to count visits by channel
later.

**Headers.** `default-src 'none'` and only this server for the rest, nothing
inline, no framing. `challenges.cloudflare.com` is allowed for scripts and
frames only with the Turnstile keys. Pages are `no-store`; those that manage a
booking are also `noindex`.

## Job queue

Work that must happen after a command, such as an email, is a row of `jobs`
written in the transaction of that command. It exists if and only if the
command does, and a restart does not lose it. The `worker` role runs it. There
is no other service to operate, on SQLite or on PostgreSQL.

**Kinds.** Today the [emails to customers](#emails-to-customers) that each
business chose, the codes to [sign in](#signing-in-to-the-panel) and what the
[transfer of a business](#transferring-the-ownership) needs. Without a mail
server the API stores no job, and the worker takes only
`panel.ownership_forget`, which removes addresses and sends nothing: there may
have been a mail server before. So the worker always polls. While nothing is due
that writes nothing.

**Pieces.** `tempro-core` has the values (`NewJob`, `JobKind`, `JobPayload`),
the retry policy (a pure function) and the port `JobQueue`; `tempro-storage`
implements it; `tempro-jobs` has the worker, over the port only.
`BookRequest`, `RescheduleRequest` and `CancelRequest` carry the `jobs` to
store. A command that fails or replays stores none, nor does one that changes
nothing: cancelling what was already cancelled, or moving an appointment to the
start it has.

**Payloads** hold identifiers only, never a name, a phone, an email or a
token. `JobPayload::of_ids` is the only way to make a new one; what is read
back is another type, `StoredPayload`, which a new job does not accept. `Debug`
redacts both and logs never show them. Handlers read the current rows. Error
codes are constants of the source, so `last_error` has no personal data either.

**Life of a job**

| Step | Effect on the row |
|---|---|
| Claim | Due (`run_at`), not failed, not held: `attempts + 1` and `locked_until`, ordered by `run_at` and `id`, committed before the handler runs |
| Done | Deleted |
| Failed, attempts left | `run_at` moves (exponential backoff with a cap and jitter), the lease is freed |
| Failed for good, or last attempt | `failed_at` and `last_error`; the row stays |
| No answer | Claimed again when the lease ends; if that was the last attempt, marked as failed with `lease_expired` |

**Guarantees**

- *At least once.* A handler may run again after it did its work, if the
  process stops or the database is lost before the row is deleted. After its
  last attempt it is marked as failed instead, even if the work was done.
  Handlers pass the job id, the same in every attempt, as the idempotency key,
  except for the codes to sign in: each attempt sends another code.
- *One holder.* The result of an attempt is accepted only with its id and its
  attempt number. A worker that lost its lease is told so and changes nothing.
- *No endless loop.* An attempt counts when it is claimed, so a job that kills
  the process is given up after its last attempt. A claim whose answer is lost
  uses an attempt too, although nothing ran.
- *Blue/green.* A worker claims only the kinds it has handlers for, so the old
  version never takes, or fails, a kind that only the new one knows.

**The worker** claims only as many jobs as it can start. Each handler has a
time limit; it is stopped when it takes longer. A handler that panics fails
that attempt only. Errors of the storage are logged and waited out. Every call
to the queue has 25 seconds, more than SQLite may wait for a connection (5) and
the write lock (15). If the result of a job cannot be stored, the worker insists
until the lease ends, so the lease must outlast the time limit by two calls and
the pause between them (55 seconds), checked when the settings are built. A
call without an answer may have worked: the next one then changes nothing.
Defaults: a poll every 2 seconds, 4 jobs at a time, 1 minute per attempt, leases
of 2 minutes. Retries wait 30 seconds, then twice as long each time up to 1
hour, minus a random part of up to half: the first comes after 15 to 30 seconds.

**Shutdown.** The first signal stops claiming at once; running jobs may go on
for the drain delay plus the timeout of the server, and are then dropped. A
second signal drops them immediately. When their lease ends they run again, or
are marked as failed if that was their last attempt.

**PostgreSQL.** `FOR UPDATE SKIP LOCKED`. The worker serves every tenant, so
besides the tenant policy `jobs` has policies to select, update and delete
that apply while `app.job_worker` is `on`, set with `set_config(..., true)`
by the operations of the queue only. It opens no other table and cannot
insert; a handler works in a normal transaction of the tenant of its job, except
that of the codes to sign in, whose transaction also opens the tables of
[the panel](#signing-in-to-the-panel). With neither setting no row is visible.
The application role can update the columns of the progress, not the kind, the
payload or the tenant.
These transactions, those that prepare an email, those of `tempro owner` and, in
the panel, a request for a code, signing out everywhere and a change of the
configuration, the members or the owner, wait 10 seconds at most for a lock (`lock_timeout`, local to the transaction), less than the limit of a
call: a blocked worker lets go of its connection and tries again.

**SQLite.** `BEGIN IMMEDIATE`, after a read that finds something due: an idle
worker never takes the write lock.

**Limits**

- Panics are contained because the binary is built with `panic = "unwind"`;
  it does not compile otherwise. A stack overflow or a lack of memory still
  ends the whole process, API included when it shares it.
- The message of a panic goes to the standard error output as plain text, not
  through the logs. It must not hold personal data.
- A job whose process died waits for its lease (2 minutes), and jobs dropped
  at a shutdown too.
- Leases compare the clocks of the workers; keep them synchronized.
- There is no order between jobs, no priority and no notification: a job
  waits up to one poll interval.
- Failed jobs are never deleted, and are only visible in the logs and with SQL.

## Emails to customers

A customer who left an email can get a confirmation, a reminder, and a message
when the booking moves or is cancelled. The operator of the server provides the
mail server; each business decides which of them its customers get.

**Preferences.** `EmailPreferences`, part of the settings of a business: the
confirmation, the change and the cancellation, each on or off, and how long
before the appointment the reminder is sent, from 1 to 168 whole hours, if at
all. Everything is off until the business chooses, also in settings from before
the emails and in those saved by the previous version. Owners and admins choose
in [the settings](#changing-the-settings), and none at all is a choice too. The
demo business has all of them, with a reminder 24 hours before.

**Pieces.** `tempro-core` (`booking_email`) decides which jobs a command stores
and whether an email still makes sense when its turn comes; both are pure
functions. `tempro-storage` implements `BookingEmailStore`; `tempro-notify` has
the handlers, the content and `EmailSender` over SMTP (`lettre`, with `rustls`
and the certificates of the system).

**Storing.** The API adds the jobs to the command when there is a mail server,
the customer left an address and the business wants the email: the message, due
at once, and for a new start also a reminder, unless the start is closer than
that. The payload is the booking id.

**Sending.** The transaction that prepares the email reads the booking and the
preferences again, and the current state decides. Turning an email off thus
also stops those that wait. Nothing ever searches for an older job to delete it:

| Email | Not sent when |
|---|---|
| Any | The booking or its email is gone, the business turned it off, or the appointment began |
| Confirmation, change | The booking is cancelled, or the address reached the limit below |
| Reminder | It is cancelled, it is too early, less than 30 minutes are left, or another job already reminded of this start |
| Cancellation | The booking is not cancelled, or the address reached the limit below |

A late confirmation therefore tells the current time, not the first one. A
reminder that was held up, or whose appointment moved closer, is not sent
minutes before the start. Those 30 minutes are the same for every lead: a job
keeps the time of the lead it was stored for, so a longer one chosen meanwhile
must not make it late.

**A reminder that is too early** is not lost: the appointment moved to a later
start, or the business chose a shorter lead. The same transaction stores another
job for the right time, always in the future, so jobs never follow each other
without a wait. There may then be several jobs for one start, and the rule of
the earlier reminder leaves one email. A job that already tried to send for this
start goes on trying, even if the lead is shorter now.

**Limit per address.** Whoever books can give the address of somebody else and
move the booking, or book and cancel, again and again. So a confirmation, a
change or a cancellation is not sent when 20 jobs stored a token for one of
those in the last 24 hours, for any booking of the business with the same
address, in upper or lower case. Reminders do not count. Attempts of one job
count once, and a job that was let through is never stopped by the limit later:
its retries always go on. Emails about different bookings prepared at the same
moment do not see each other, so the limit may be exceeded by a few: as many as
jobs run at once.

**Manage links.** Only the hash of a manage token is stored, so an email cannot
repeat the one the customer already has. Each attempt makes a new token, stores
its hash in `booking_email_tokens`, commits, and only then sends. All the tokens
of a booking are equivalent and stop working at the same moment; none is
replaced or withdrawn, because its email may have arrived. A cancellation has no
link: the hash it stores is of a random token that nobody ever sees, and only
records the email for the limit. Deciding, checking
for an earlier reminder and storing the hash are one transaction, which locks
the appointment, so two reminders cannot both pass. The previous version of the
server does not know this table: after a rollback the links of emails are not
accepted until the newer version is back.

**Delivery** is at least once, so an email can be repeated: when the connection
is lost after the server accepted it, nobody knows. The `Message-ID` comes from
the job id and is the same in every attempt. An attempt takes 30 seconds at
most, half the limit of a handler, plus 2 to say goodbye: what the server said
about the email stands, even if it never answers to `QUIT`. What may pass (no connection, time out,
4xx, a refused login or a missing extension, which someone can correct) is tried
12 times, over two and a half to five hours because the waits have a random part; any other 5xx is final. Codes such as `smtp_connection` are
all that is stored or logged: the words of the mail server may repeat the
address of the customer.

**Content.** Text and HTML, from Askama templates that escape by default, in the
language and the time zone of the business. Nothing remote: no images, scripts
or tracking. The sender shows the name of the business. The name of the
customer is not in it: anybody can book with the address of someone else, and
the name would carry their words to that person. The calendar file has the same
`UID` as the one of the booking page, and both have a `SEQUENCE` that grows with
time (seconds since 2025), so
calendars move the event instead of adding another; it has no link.

**Limits**

- A booking made while there were no reminders (the business had them off, there
  was no mail server, or the version had no emails) has none until it moves.
  One that had a reminder waiting and is moved to a later start meanwhile keeps
  it; moved to an earlier one, it may get none.
- A longer lead applies to the bookings made or moved from then on. A reminder
  that already waits is sent at its first time.
- Addresses with letters outside ASCII need a mail server with `SMTPUTF8`.
- The calendar file of the page uses the clock of the device; if that is wrong,
  a calendar may take an older file for the newest.
- A message accepted by the mail server and returned later is not noticed.

## Signing in to the panel

A member signs in with a code of six digits sent by email; there are no
passwords. The endpoints are under `/v1/panel` in the `api` role, and
[the panel](#the-pages-of-the-panel) uses them. The rules are in `tempro-core` (`member`,
`sign_in`), behind the ports `SignInStore` and `MemberStore`; the email is in
`tempro-notify`, and the cookies and checks of each request in
`tempro-api::panel`.

**Members.** An email with a role in one business; the same email can be in
several. `professional`: only their own agenda, through the optional link to a
staff row. `admin`: manages the business. `owner`: everything, also naming
admins. A unique index allows one owner per business. The operator adds that
one with `tempro owner add`; the others are [managed from the
panel](#managing-the-members), where the owner can also [give the business to
another member](#transferring-the-ownership).

**Codes.** Whoever asks for a code gets a *challenge*, 32 random bytes that only
that browser has, and the member gets the code. Signing in takes both.
`panel_codes` has the SHA-256 of the challenge and a hash over that and the
code. So:

- a copy of the database opens nothing: the code can be found from its hash, as
  any six digits can, but not the challenge;
- knowing the email of a member is not enough to guess codes, nor to use up the
  5 attempts of the code that the member is about to write.

A code works once, for 10 minutes from the request, and until another is asked
for. Attempts are counted under a lock on the row, and the hashes are compared in
constant time. Wrong, expired, used and replaced codes get one answer.

**The email.** The job has only the id of the request. The worker makes the code
when it is about to send it and stores its hash, so the code is never in the
database, not even while it waits. If sending is repeated the email has another
code, and the last one works; each has its own `Message-ID`, so mail programs
do not hide the later one. The subject does not have the code, because phones
show it while locked. These emails do not depend on what the business chose for
its customers. Without a mail server the answer is `503 sign_in_unavailable`.

**Who is a member is not told.** Any email gets the same answer, row, count and
limit; for a member there is one more row, the job, and the answer takes at least
250 ms to hide it.

**Limits.** The limits per address of the public API count here too, together
with it. Besides, each email gets 5 codes an hour and 15 a day, counted in the
database. Asking beyond that does not cancel the last code. So that a stranger
cannot use up the codes of a member, a browser that signed in before with that
email has its own count, known by a cookie that opens nothing (`panel_devices`,
180 days). Only the 10 newest browsers of an email are remembered.

With 5 attempts for each code, somebody who never signed in with an email
guesses 75 times a day at most, from any number of addresses. The 10 browsers
have as many each: 825 a day for one email with the same browsers. Another
browser takes the place of one only by signing in, that is, by reading the
emails, and then there is nothing to guess. Sign-ins at the same moment do not
wait for each other and may leave more than 10, until the next one.

**Sessions.** 32 random bytes in a cookie, and their SHA-256 in
`panel_sessions`. They end after 7 days without use, 30 days after signing in,
or when signing out, of one browser or of all. Signing in always makes a new one
and ends the one the browser had. Signing out everywhere also closes the codes
already sent, and a sign-in or a request for a code under way does not survive
it. Failing to store the last use of a session is logged and does not end it. A
session belongs to an email; memberships and roles are read on every request
(`SignedIn` and `Acting` in `panel::access`), so removing a member takes effect
at once. In a business the caller is no member
of the answer is `404`, as if it did not exist; with a role that is not enough,
`403`.

**Cookies.** `__Host-tempro_session` and `__Host-tempro_device`: `Secure`,
`HttpOnly`, `SameSite=Strict`, `Path=/`. The panel therefore needs HTTPS. Only
when `TEMPRO_PUBLIC_URL` is `http://` on `localhost`, `127.0.0.1` or `[::1]` they
lose the prefix and `Secure`, which not every browser accepts there; the server
says so when it starts.

**Other sites.** Every request but `GET` must say that it comes from a page of
this server, with `Sec-Fetch-Site: same-origin` or, without it, an `Origin` equal
to `TEMPRO_PUBLIC_URL`, and declare a JSON body. A layer checks it for every
route of the panel, so a new endpoint cannot forget it.

**Row-level security.** `members` is isolated by tenant like any other table.
Finding the businesses of an email comes before there is a tenant, so a second
policy, only for `SELECT`, shows the rows whose email is `app.member_email`. A
`SECURITY DEFINER` function would not avoid it: with `FORCE ROW LEVEL SECURITY`
its owner needs a policy too. The three `panel_*` tables have no tenant; they are
empty unless the transaction sets `app.panel_sign_in`.

**Clean-up.** Each request for a code removes up to 100 rows of each kind that
ended: codes after a day, sessions 7 days after their last use, and browsers
after 180 days. There is nothing to schedule. It comes last in the transaction:
it keeps rows of anybody locked, and must not wait for a lock meanwhile.

**Limitations.**

- Somebody who keeps asking for codes for an email, 5 an hour, keeps its member
  from signing in on a new browser meanwhile. Sessions, and browsers that signed
  in before, go on.
- Somebody who can read the database at that moment, and not only a copy of it,
  can ask for a code and find it. The server has no secret outside the database.
- If sending is tried again after the mail server took the message, the code
  that arrived stops working before the new one arrives.
- A browser that several members share has its own count only for the last one
  who signed in.
- The email is in the language of one of the businesses of the member, the first
  with settings; in English if none has them.
- A member whose mail server delays the message more than 10 minutes gets a code
  that no longer works.

## The pages of the panel

`web/panel` is a React application built by Vite for the path `/panel/`. It is
not embedded in the binary yet: it runs from Vite, which passes `/v1` on to the
server, so that both have one origin as they will have then. It has the screens to
sign in and out, and the frame of each business at `/panel/{slug}`.

**Policy.** The build works with `script-src 'self'; style-src 'self'` and no
other origin: nothing inline, no fonts or images from elsewhere. That is why the
dialog is the one of the browser; the libraries for it write inline styles.
`vite preview` sends the policy and the browser tests fail if something breaks it.

**Who is signed in.** No script can read the cookies, so the page asks
`GET /v1/panel/session` when it opens. Only `401 not_signed_in` leads to
the screens to sign in; any other failure offers to try again, because a server
that does not answer has not ended the session. The page stores nothing about
the session.

**Several tabs** share the cookie, so another one may sign out or sign in
somebody else. The page reads the session again when it becomes visible or comes
back from the back/forward cache: it shows another person or other businesses,
says so when the person changed, and goes to the screen for the email when the
session ended. An outage changes nothing there, and an answer that arrives
during or after another action is dropped. Before signing out everywhere it reads
the session once more, and does nothing if it is of somebody else. Between that
and the request there is still a moment in which it could change; the API has
no way to say whose session is meant. Signing out only here has no such check:
it ends the session of this browser, whoever has it, and claims no more.

**Results in doubt.** When the answer of a sign-in is lost or is
`outcome_unknown`, the page reads the session before saying that it failed, and
takes only one of the email that was written. The same goes for signing out.
After signing out everywhere it only claims what the server confirmed, also when
an earlier try was in doubt. A code asked for in doubt may arrive, but its
challenge was in the lost answer: the page says that it will not work and that
another one is needed.

**The attempt to sign in** survives a reload, because phones may reload a page
that was in the background while its user reads the email. The page keeps the
email, the challenge and when it expires in `sessionStorage`: only for that tab,
never in `localStorage`, an address or a log, and never the code. Another code
replaces it. It is removed when somebody signs in or out, when a session is found
on load, when the email is changed, and when it expires: at the time the server
said, but at most 10 minutes later by the clock of the device. A device whose
clock is more ahead than that stores nothing, and signs in as long as the page is
not reloaded; the same without storage. What does not have the right shape is
removed and ignored.

The price is that a script running in the page could read the challenge there.
It does not sign in without the code of the email, and such a script could read
as well what is written in the page; the policy above is what keeps it out.

**Addresses.** A business that does not exist and one of somebody else show the
same message, as in the API.

## Managing the business from the panel

An owner or an admin changes the settings, the services, the professionals, the
opening hours and the days off under `/v1/panel/businesses/{slug}`. There are no
pages for it yet. The rules are in `tempro-core` (`settings`, `configuration`, `days_off`), behind the
port `ConfigurationStore`; the endpoints are in
`tempro-api::panel::configuration` and `panel::settings`.

| Endpoint | What it does |
|---|---|
| `GET /configuration` | Everything below, inactive services and professionals too, the days off that have not ended, whether this server can send emails, and the `version` |
| `PUT /settings` | Replaces the [settings](#changing-the-settings) |
| `POST /services`, `PUT /services/{id}` | Adds a service, or replaces all of it |
| `POST /staff`, `PUT /staff/{id}` | The same for a professional, with the services they perform and their shifts |
| `PUT /hours` | Replaces the opening hours |
| `POST /days-off`, `DELETE /days-off/{id}` | Adds or removes a day off |

**Who.** All of them, reading too, need `Permission::ManageBusiness`: `401`
without a session, `404` for who is no member, `403` with another role. The
extractor `Managing` checks it before the version and the body, so nobody else
learns anything from the answer to them. The checks of other sites, the size of
the body and the limits per address are layers of every route of the panel.

**Nobody overwrites what they have not seen.** `business_settings.config_version`
goes up with every write of the configuration, also those of the command line
and the demo. A change says in `If-Match: "7"` which version it is based on, and
it is compared under the configuration lock, in the transaction of the write. If
it is another, nothing is written and the answer is `412 configuration_changed`;
without the header it is `428 version_required`. The answer to a change has the
new version, for the next one. A `POST` that is sent twice is therefore stored
once. The version is a field of the body and there is no `ETag`, because a proxy
that compresses may turn a strong one into a weak one, which `If-Match` never
matches.

**Services and professionals are never deleted**, only made inactive, because
appointments point to them. The server makes the ids. An unknown id and one of
another business get the same answer. A professional who was registered but never
configured (only the storage port does that) is not shown and cannot be changed.
Adding one registers and configures them in one transaction.

**Days off.** Whole days, both ends included, for the business (a holiday) or for
one professional (a vacation), stored as civil dates in `days_off`. They may
overlap, and may have begun already. An absence of part of a day is a block. The
engine applies them, so the public availability, booking and rescheduling agree.
Existing appointments stay as they are. The answer to a new one has
`affected_appointments`: the active ones that start on those days and have not
begun, also those of inactive professionals. The transaction first locks the
staff rows and bumps their versions, and then counts. A booking under way is
either stored before, and counted, or computed again with the day off.

The reason is private, since it may be about somebody's health. Only the panel
reads it, with a query of its own; its type hides it from `Debug`, and neither
reasons nor names are logged.

**Limits**, for what the panel writes. What is stored already, or written through
the storage port, may exceed them and still loads. The first time the panel
edits a service, a professional, the hours or the settings beyond them, it has to bring them
within, because a `PUT` replaces the whole of it: as it was, it is refused.

| What | At most | Error |
|---|---|---|
| Services, inactive ones too | 200 | `409 limit_reached` |
| Professionals, inactive ones too | 100 | `409 limit_reached` |
| Days off that have not ended, of everybody | 500 | `409 limit_reached` |
| Members, the owner included | 200 | `409 limit_reached` |
| Step between starts | 5 minutes to 4 hours | `422 invalid_booking_policy` |
| How far ahead one can book | 366 days | `422 invalid_booking_policy` |
| Notice to cancel or move | 366 days | `422 invalid_customer_policy` |
| Upcoming bookings of one phone | 50 | `422 invalid_customer_policy` |
| Duration of a service | 12 hours | `422 invalid_service` |
| Buffer | 4 hours | `422 invalid_service` |
| Price | 10,000,000 minor units | `422 invalid_service` |
| Intervals on one weekday, in the hours or in shifts | 6 | `422 invalid_schedule` |
| Length of a day off | 366 days | `422 invalid_day_off` |
| Last day of a day off | 1,830 days ahead, and not in the past | `422 invalid_day_off` |
| Reason | 200 characters | `422 invalid_reason` |

Adding a day off deletes those of the business that have ended, so they do not
pile up and there is nothing to schedule.

**A stuck professional.** A change waits 10 seconds at most for each lock. Then
nothing is written and the answer is `503 temporarily_unavailable`: it holds the
configuration while it waits for the staff rows, so waiting for longer would stop
every other change too.

**During a deployment** the previous binary still offers days off as working days
until it stops, and its `tempro` command line does not raise the version. A
booking it takes on a day off is kept, like any made before it.

**Limitations.**

- Shortening the hours or a shift, or making somebody inactive, does not say how
  many appointments it leaves outside.
- There are no special opening hours for one date.

### Changing the settings

`PUT /settings` takes the object `settings` of `GET /configuration`: public name,
locale, step between starts, buffer policy, how soon and how far ahead one can
book, notice to cancel or move, bookings per phone, and the emails. Every field is
required, because one that a client forgets must not turn an email on or off. The
slug, the time zone and the currency are only read: links, stored hours and
prices depend on them.

**The emails** are chosen one by one: confirmation, change, cancellation, and the
hours before a reminder, or `null`. Without a mail server the choice is kept for
when there is one, and `emails_available` is `false`. An email that is turned off
is not sent any more, also where it was waiting, since the job
[asks again](#emails-to-customers) when it runs.

**Decided when it is written.** `Team::check_manager` runs in the transaction of
the write, under the configuration lock, on the members read there. An admin who
is removed or demoted while their change waits does not make it.

**Bookings under way.** Another step, buffer policy, advance, notice or number of
bookings per phone raises the version of every professional, so a booking computed
with the old ones is computed again. Another name, locale or choice of emails
does not: it neither waits for bookings nor makes them start again.
`SettingsChange::affects_bookings` decides it. Existing appointments never
change, also those that the new settings would not allow.

**Why these limits.** The availability tries every step of every day for every
professional, so a step of one minute costs five times one of five. Beyond
4 hours or 366 days it is more likely a mistake than a wish. The notice may be as
long as the advance, which means that nobody cancels online. The number per phone
exists against abuse, so it cannot be turned off.

**Limitations.**

- A booking made while there were no reminders gets none, unless it moves. A
  longer time before the appointment does not bring forward a reminder that
  already waits.
- A cancellation under way may still use the notice from before the change.
- Durations are shown in whole minutes. Only the storage port can store seconds,
  and the next change drops them.
- Saving the same settings again raises the version too.

### Managing the members

| Endpoint | What it does |
|---|---|
| `GET /members` | Everybody with their role and professional, and the `version` |
| `POST /members` | Adds a member: email, role and professional, if any |
| `PUT /members/{id}` | Replaces the role and the professional |
| `DELETE /members/{id}` | Removes the member |

They need `Permission::ManageBusiness` and use the same version as the rest of
the configuration, so everything above about who gets in and `If-Match` holds. A
change raises `config_version` but not the versions of the staff rows: no booking
depends on it. The email never changes, because it is who the member is. Nobody
is told that they were added or removed.

**Who may change whom.** `Permission::NameAdmins`, which only the owner has, is
needed when the member is an admin or the owner before the change, or an admin
after it. An admin therefore manages professionals only, and cannot change their
own row. The ownership does not move here: nobody is given the role `owner`
(`422 invalid_role`), and the owner cannot be removed or get another role
(`409 owner_required`). It is [transferred](#transferring-the-ownership). The owner may be a professional too, and only they say
which one.

**Decided when it is written.** `Team::check` in `tempro-core` is the whole
decision. It runs in the transaction of the write, under the configuration lock,
with the members read there, and gets the id of whoever asks, not their role. So
an admin who is removed or demoted while their change waits does not make it.

**A professional is one member at most** (`409 staff_already_linked`). It has to
be one that the panel shows, active or not; any other id, also of another
business, is `404 staff_not_found`. No constraint enforces the single link: it is
checked under the lock. `tempro owner add` takes the same lock and raises the
version, if the business has settings.

**Other businesses.** Adding an email that belongs to another business is like
adding any other, and says nothing about it. Removing a member deletes the row
and keeps their sessions, which belong to the email and may serve other
businesses; here the next request is `404`. A code already sent opens nothing for
who is no member anywhere.

**Row-level security.** The application role may delete members and update only
`role` and `staff_id`. The policy that shows the memberships of an email is only
for `SELECT`, so it lets nobody write in another business.

**Limitations.**

- During a deployment, `tempro owner add` of the previous binary neither takes
  the lock nor raises the version.
- The limit does not apply to `tempro owner add`, which adds only the owner.

### Transferring the ownership

There is always one owner. They offer the ownership to another member, whatever
their role, and it changes hands when that member accepts. To give the business
to somebody new, the owner first [adds them as a member](#managing-the-members).
The rules are in `tempro-core` (`ownership`), behind the port `OwnershipStore`;
the endpoints are in `tempro-api::panel::ownership`.

| Endpoint | Who | What it does |
|---|---|---|
| `GET /ownership-transfer` | Any member | The open offer, for its owner and its recipient; `null` for the others and when there is none |
| `POST /ownership-transfer` | The owner | Offers it to `member_id`; `previous_owner` says whether the owner stays as an admin (`admin`) or stops being a member (`leaves`) |
| `DELETE /ownership-transfer/{id}` | Both | The owner cancels the offer, or the recipient declines it |
| `POST /ownership-transfer/{id}/accept` | The recipient | Makes them the owner |

**The offer.** It lasts 7 days, and a business has one at most
(`409 transfer_pending`). It counts as none when it expires, when whoever made it
is not the owner any more or when its recipient is not a member any more; the next
one takes its place. For the other members the answer is that of an offer that
does not exist (`404 transfer_not_found`), and `GET` does not tell them that there
is one.

**The change** is one transaction. The previous owner becomes an admin or is
removed, and then the recipient becomes the owner, because the index allows one
owner at every statement. Both keep their professional, if they are still
members. Sessions stay, but roles are read on every request, so the previous owner
has the permissions of an admin, or none, from the next one on.

**A recent sign-in.** Offering and accepting need a session that began at most 10
minutes ago, or up to a minute ahead, by the clock of another server. With an
older one the answer is `403 recent_sign_in_required`, and the client signs in
again and repeats the request. So a stolen session that is older cannot give the
business away nor take it: that takes a code from the email. Cancelling and declining do not need it, because they change nothing else.

**Decided when it is written.** `Ownership` in `tempro-core` is the whole decision.
It runs in the transaction of the write, under the configuration lock, with the
members and the offer read there. So of two that accept, cancel or offer at once
one is refused, a recipient who is removed cannot accept, and an offer does not
survive a transfer by the operator. There is no `If-Match`: the id of the member,
whose email never changes, and the id of the offer say what is agreed on. A
transfer raises `config_version`, so a panel that is open gets
`412 configuration_changed`, but not the versions of the staff rows.

**Emails.** With an offer, the recipient gets an invitation and the owner a
notice, in case it was not them. When it is done, the new and the previous owner
get one each. Like the codes to sign in, they are about the account of a member
and do not depend on the emails that the business chose. They are in the language
of the business. They have no link, because the panel has no page for it yet.

A job holds the id of the transfer only. The handler reads the offer, and sends
nothing when it is over. The previous owner may not be a member when their email
is sent, so a transfer that is done leaves a row in `ownership_transfers` with both
addresses, written with the jobs. The job `panel.ownership_forget` deletes it 7
days later, unless one of the two emails is neither sent nor given up, because no
worker with a mail server ran meanwhile. Then it stores another job for the next
day, with all its attempts, in the transaction that looked. 30 days after the
transfer it deletes the row regardless, and an email that was still waiting is
not sent. Every worker has this job, also without a mail server. A transfer made
without the settings of one stores no jobs and no such row. An offer holds ids and no address, and its row is deleted
when it is cancelled, declined, accepted or replaced; one that expires stays until
then, unseen.

**When the owner lost access**, whoever runs the server gives the business to
somebody else:

```sh
tempro owner transfer --business my-salon --email luis@example.com
```

It happens at once, without an offer or a recent sign-in: whoever can run it can
write in the database anyway. Somebody who is not a member becomes one, and the
limit of members counts them after the previous owner has left. The previous owner
stays as an admin, or is removed with `--remove-previous`, which is what an account
that somebody else controls needs. An open offer is dropped. Both get the emails
of a transfer that is done, sent by the worker of the server, when the command
runs with its mail settings; without them it says that nobody is told.

**Row-level security.** The table is isolated by tenant like any other. The
application role may insert and delete its rows, not change them. It has no
foreign keys to `members`, so removing a member always works, also from the
previous binary during a deployment.

**Limitations.**

- There are no passkeys nor codes of an application yet. Whoever controls the
  mailbox of the owner can offer the business, and whoever controls the mailbox
  of the recipient can accept it.
- An offer that is cancelled while its email is being sent cannot stop it.
- An owner who offers and cancels again and again sends that many emails to the
  member. Only the limits per address and the recent sign-in slow it down.
- An offer that expires sends no email.
- If the job that deletes the addresses is itself given up, after 12 attempts that
  fail, they stay until somebody deletes the row.
- The recovery of a business through the hub, with the identity verified and a
  wait of 7 days, does not exist yet.

## Persistence decisions

What the storage and API layers implement on top of `check_start`,
`Appointment` and the overlap rule.

### Cancellation

- Soft status change `active` → `cancelled`; rows are never deleted (audit).
  The `EXCLUDE` predicate (`WHERE status = 'active'`) and the SQLite overlap
  query ignore cancelled rows, so the interval is freed in the same
  transaction and is bookable immediately.
- Who may cancel: the business (owner, admin, the staff member for their own
  agenda) and the customer with the `manage_token` returned once by the
  booking request or with that of any of its emails (only hashes are stored).
  Customers are bound by the minimum notice of the business; the business can always
  cancel. Only the customer side has an endpoint today.
- Cancelling an already cancelled appointment succeeds without changes
  (naturally idempotent); the update is guarded by `status = 'active'`.
- Status transitions are one-way (`active` → `cancelled`). There is no
  restore: rebooking creates a new entry through the guarded booking flow,
  because on SQLite only the overlap `SELECT` protects a row turning active.

### Atomic rescheduling

One transaction: lock and re-read the appointment by `(tenant_id, id)`
(`SELECT ... FOR UPDATE` / inside `BEGIN IMMEDIATE`) and require `status =
'active'` (a cancelled appointment cannot be rescheduled), rebuild the agenda
**without** that appointment, re-validate the new start with `check_start`,
then update `start_at`, `service_end` and `blocked_until` in place, so the
constraint checks the new range atomically against everything else. On
SQLite the overlap `SELECT` excludes the appointment itself (`AND id <>
:id`); the row is updated, never deleted and reinserted. On `23P01` or a
failed check the transaction rolls back and the original appointment stays
untouched. Rescheduling keeps the original duration and buffer snapshot
(`service_end - start_at` and `blocked_until - service_end` of the stored
row); only an explicit service change takes the service's current timing.

### Idempotency

Booking, reschedule and cancel commands accept an `Idempotency-Key` header
(client-generated UUID). Keys are unique per `(tenant_id, scope, key)`, where
`scope` is the caller (business user, or the booking a manage token opened), and stored
with a hash of the request payload, the resulting appointment id and
response, and an expiry (24 h).

- The key is claimed first, in the same transaction as the command:
  `INSERT ... ON CONFLICT DO NOTHING`. If the insert claimed nothing, the
  command does not run; the request waits for the other transaction and
  reads its stored response. A `23505` on the key maps to "return the
  stored response", never to an error.
- A retry with the same key and payload returns the stored response; the
  same key with a different payload returns `422`.
- Failed outcomes are not stored: the transaction rolls back, releasing the
  key, so a retry runs the command again.
- The stored response never contains secrets: no plaintext `manage_token`.
  Store only what the response needs (ids and times); the
  token stays hashed, and a replay does not resend it.

### Schedule, duration, buffer and step changes with existing bookings

- Existing appointments keep their snapshot and stay valid: they are never
  moved, shortened or cancelled automatically. New bookings use the new
  rules.
- Appointments that end up outside the new working time are surfaced to the
  business as conflicts to resolve by hand (a list endpoint), never
  auto-cancelled.
- Creating a block over an active appointment is rejected by the guard and
  reported with the conflicting appointments. A day off is not: it is stored,
  and says how many appointments it affects.
- Clients holding stale slots get `OffGrid` or `Taken` and must refresh.

### Acceptance criteria (mandatory)

The persistence phase is not done until every item holds on both backends
unless stated otherwise. They complete the contract above; they do not
replace it.

- [x] **Agenda loading by interval intersection.** Appointments and blocks
  for a `BookableDay` are loaded with `start_at < :window_end AND
  blocked_until > :window_start` (window as documented on
  `ProfessionalAgenda`), never by neighbouring days or by start date.
  Indexed: PostgreSQL gist on `(tenant_id, staff_id, tstzrange(start_at,
  blocked_until))` (the `EXCLUDE` index serves it), btree on `(tenant_id,
  staff_id, start_at, blocked_until)` on SQLite.
- [x] **Bounded block-merge retries.** Retries of the block merge on
  `23P01` are bounded. A race with a concurrent block is retried; an
  overlap with an active appointment fails immediately with the domain
  error listing the conflicting appointments.
- [x] **SQLite connection setup.** `PRAGMA foreign_keys = ON` on every
  connection, a busy timeout, every write in `BEGIN IMMEDIATE`, and the
  overlap `SELECT` runs on block inserts too, not only on bookings.
- [x] **Idempotency scoping and expiry.** Keys are scoped by tenant and
  operation, plus the caller where there is one (anonymous bookings: tenant
  plus manage context), and bound to the payload hash. The claim respects
  expiry: an expired key is reclaimed atomically in the claiming statement
  and never replays its stale response. Concurrent duplicates receive the
  stored response.
- [x] **Atomicity under failures and concurrency.** Any failure inside a
  command rolls back everything, including the idempotency claim.
  Configuration changes (schedules, services, booking policy) race safely
  with bookings: the booking transaction re-validates against a consistent
  snapshot, or locks the staff/configuration row the change also locks.
- [x] **"Any professional" on PostgreSQL** uses one `SAVEPOINT` per
  candidate and rolls back to it after `23P01` before trying the next one.
- [x] **Real-database tests** on PostgreSQL and SQLite cover concurrency,
  cancellation, rescheduling, idempotency (including expiry and concurrent
  duplicates) and multi-tenant isolation, with RLS exercised as the
  non-owner application role.

### Phase plan

Steps 1 to 7 are implemented; see the notes below for deviations.

1. Schema and migrations for SQLite and PostgreSQL: `agenda_entries`
   (`id`, `tenant_id`, `staff_id`, `kind`, `booking_id`, `start_at`,
   `service_end`, `blocked_until`, `status`) with the constraints above,
   plus the idempotency table.
2. PostgreSQL: `btree_gist`, the `EXCLUDE` constraint above and forced RLS
   by `tenant_id` under the preconditions above.
3. SQLite: the `BEGIN IMMEDIATE` flow above.
4. Map `23P01` and the SQLite overlap hit to `Rejection::Taken`.
5. Storage port traits in `tempro-core` (the layout above: core defines
   ports, `tempro-storage` implements them); no IO in core.
6. Required adapter tests, on both backends: 100 concurrent bookings of the
   same interval store 1; concurrent overlapping bookings on different grids
   store 1; concurrent "any professional" assignments never overlap per
   professional; reschedule atomicity (a failed reschedule leaves the
   original intact); idempotent retries; tenant isolation (the same
   `staff_id` in two tenants never conflicts, RLS denies cross-tenant reads
   and writes).
7. CI: today it runs the shared Rust workflow (four OSes, SQLite is
   enough there) and core coverage, but no PostgreSQL. Add a Linux job with
   a `postgres` service container for the PostgreSQL adapter tests.

### Persistence implementation notes

What shipped for the phase plan above, and where it differs from the text.

**Layout.** `tempro-core::ports` defines the traits (no IO, no async runtime:
methods return `impl Future + Send`) and the request/response types.
`tempro-storage` has one migration directory per backend
(`migrations/sqlite`, `migrations/postgres`, embedded with `sqlx::migrate!`)
and one command engine shared by both adapters (`SqliteStore`,
`PostgresStore`); only the SQL of each backend differs. Run the PostgreSQL
migrations as the schema owner (`migrate_postgres`), and connect the
application as a member of `tempro_app` (created by the migration, no
`BYPASSRLS`, owns nothing).

**Reverting.** Each version is a pair `NNNN_name.up.sql` +
`NNNN_name.down.sql`. `revert_postgres` and `revert_sqlite` first check every
applied version above the target (known to the binary, same checksum as its
up, has a down) and refuse before changing anything; then they run the downs
newest first. Each down commits together with its bookkeeping row, one
transaction per version: if one fails, the newer ones stay reverted and
running it again resumes there. PostgreSQL holds the sqlx migration lock for
the whole operation; SQLite has no such lock, so stop the server first. The
downs keep the `tempro_app` role and the `btree_gist` extension, which may
predate the migrations. Below 0002 there is no row-level security: its down
revokes the grants first, so the application role cannot read anything (fail
closed).

**Deviations and additions.**

- *Serialization per professional on PostgreSQL.* Bookings, reschedules and
  block merges lock the staff row (`SELECT ... FOR UPDATE`), and so does a
  configuration change. The `EXCLUDE` constraint remains the guard, but two
  concurrent inserts of overlapping ranges deadlock on each other's
  uncommitted index entries and PostgreSQL resolves that only after
  `deadlock_timeout` (1 s), which starved the pool in the concurrency tests.
  Candidates of an "any professional" booking are locked up front in
  ascending id order to avoid lock cycles. A deadlock victim (`40P01`) of a
  writer that bypasses the lock is rolled back to the savepoint and
  re-validated; a rescheduling victim is reported as `Taken`.
- *Configuration versions.* `staff.config_version` implements the "lock the staff/configuration
  row the change also locks" option: callers pass the version they read, a
  stale one fails with `StaleConfiguration`, and `bump_config_version` takes
  the same lock. `business_settings.config_version` is another one, of the whole
  business, for the [panel](#managing-the-business-from-the-panel). A
  configuration write takes the configuration lock first and then the staff rows
  in ascending id order; bookings never take the first.
- *RLS policy expression.* `tenant_id = NULLIF(current_setting('app.tenant_id',
  true), '')::uuid`: the same predicate, but a missing or empty setting
  matches no row instead of raising a cast error.
- *Agenda loading on PostgreSQL* is written as the equivalent range overlap
  `tstzrange(start_at, blocked_until, '[)') && tstzrange(:window_start,
  :window_end, '[)')` so the `EXCLUDE` gist index serves it (verified with
  `EXPLAIN`); SQLite uses `start_at < :window_end AND blocked_until >
  :window_start` on `(tenant_id, staff_id, start_at, blocked_until)`.
- *Time representation.* `sqlx` has no `jiff` support: instants cross the
  adapter boundary as whole epoch seconds (`timestamptz` through
  `to_timestamp`/`EXTRACT(EPOCH ...)` on PostgreSQL, `INTEGER` on SQLite).
- *Schema.* `staff` has `PRIMARY KEY (tenant_id, id)` (plus the named
  `UNIQUE`), because a staff id is only unique inside its tenant. Appointments
  require `booking_id`; blocks forbid `service_end` and `booking_id`. A
  trigger on both backends forbids restoring a cancelled entry. The
  idempotency table is `(tenant_id, operation, caller, idempotency_key)`;
  its response column holds a typed record of identifiers and times, and the
  manage token never reaches storage: `bookings` holds its hash.
- *Block merge* joins overlapping blocks only; touching blocks stay separate.
  Merged blocks are cancelled (never deleted) and a new block holds the union.
- *"Any professional" exhaustion* returns `Rejection::Taken`; the caller
  recomputes slots with `BusinessDirectory::load_agendas`.
- *Expand only.* The migration of the public API adds tables, and to `staff`
  a nullable `name` and a defaulted `active`: the previous binary keeps
  working on the new schema.
- *Tests.* The PostgreSQL tests read `TEMPRO_TEST_POSTGRES_URL` (a superuser
  URL; each test creates and drops its own database and connects as
  `tempro_app`). When it is unset they are skipped, unless
  `TEMPRO_REQUIRE_POSTGRES_TESTS` is set, which the dedicated CI job does:
  the shared four-OS workflow has no PostgreSQL, so `CI=true` alone cannot
  be the trigger. Locally:
  `docker run -d --name tempro-pg-test -e POSTGRES_PASSWORD=test -p
  55432:5432 postgres:18-alpine`, then
  `TEMPRO_TEST_POSTGRES_URL=postgres://postgres:test@localhost:55432/postgres
  cargo test --workspace`.
- *TLS.* `sqlx` uses `tls-rustls-ring-native-roots`: the bundled
  `webpki-roots` are licensed CDLA-Permissive-2.0, which `deny.toml` does not
  allow.

## Quality gates

| Layer | Gate |
|---|---|
| `tempro-core` | 100% line coverage (CI fails below), property tests, mutation tests (`cargo-mutants`, CI fails if a mutant survives) |
| Adapters | Integration tests against real SQLite and PostgreSQL; every response in the API tests is checked against `api/openapi.yaml`; the real binary runs a whole booking on both databases, and again from the links of the emails it sends to a mail server of the test, signs in to the panel with the code of one, and manages the business there |
| Booking page | Rust tests of the HTML, headers and caching; Vitest for phones, dates and calendar files; Playwright and axe on the real binary (Chromium in CI) |
| Panel | Vitest + Testing Library, with coverage thresholds; Playwright and axe on its build and the real binary, with the codes of the emails it sends (Chromium in CI) |
| Everything | `rustfmt`, `clippy -D warnings` (pedantic), `cargo-deny`, at most 600 lines per source file (shared `file-length` workflow, settings in `.file-length.json`) |

## API contract

`api/openapi.yaml` is the single source of truth for clients. The API is
versioned (`/v1`) and only grows within a version. `/v1/meta` reports the
server version and roles so clients can adapt to older instances.
