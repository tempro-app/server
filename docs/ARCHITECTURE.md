# Architecture

Short overview of the server.

> **Status:** this describes the target design. Today `tempro-core` contains
> `TimeRange`, `WeeklySchedule`, `Appointment` and the availability engine;
> the ports (`BookingRepo`, `Notifier`, `Clock`), the storage adapters and
> the `hub`, `hub-client`, `identity`, `jobs` and `notify` crates are not
> implemented yet. See the crate status table in the [README](../README.md).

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

## Availability engine (`tempro-core::availability`)

Pure functions over three inputs: the `BusinessCalendar` (time zone, opening
hours, `BookingPolicy`), one `ProfessionalAgenda` (weekly shifts, active
appointments, blocks) and a `ServiceTiming` (duration and buffer). A
`BookableDay` is prepared per professional and date and answers both
`available_starts` (what customers see) and `check_start` (what the booking
command validates) with the same predicates, so the listing is exactly the
set of grid starts the validator accepts.

### Rules

A start is accepted iff all of these hold (details in the module docs):

1. **Window:** `now + min_advance <= start <= now + max_advance`, inclusive.
2. **Working time:** the service lies inside one working range:
   business opening hours ∩ professional shifts − blocks, with touching
   intervals joined.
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
| Blocks (breaks, vacations) are removed from working time | The service never overlaps a block, exactly like it never runs past the end of a shift. |
| The persisted blocked range is always the full `[start, start + duration + buffer)`; `MayExceedClosing` never cuts it | A cut snapshot would lose the buffer forever: deleting the block or extending the shift that cut it would allow a back-to-back booking with no cleaning time. The snapshot never shrinks when schedules or blocks change. |
| Under `MayExceedClosing` the buffer may pass a shift end or closing, but not a block (`Rejection::Taken`) | Intentional asymmetry: the end of a shift is free time, a block is occupied time stored in the guarded table, so an overlap would also violate the storage constraint. `WithinWorkingHours` treats both the same (`BufferOutsideWorkingHours`). |
| Grid anchored to the business opening, absolute steps | Same grid for every professional; starts stay on the opening hours; no duplicated or missing starts on DST days. After a DST transition inside the opening hours wall-clock starts shift by the offset change modulo the step. |
| The grid is presentation only | It moves when the opening hours or the step change and different services interleave on it, so it cannot prevent double booking. Only the overlap guard does. |
| Off-grid starts are rejected (`Rejection::OffGrid`) | API clients cannot book arbitrary minutes; a client with a stale grid gets a clean rejection and fresh slots. |
| Durations, buffers, steps, schedule bounds and `Appointment` bounds are whole minutes | Every offered and persisted instant is a whole minute, whatever the blocks. |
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
appointments and blocks): `tenant_id`, `staff_id`, `kind` (`appointment` |
`block`),
`start_at`, `service_end` (appointments), `blocked_until` (snapshot from
`Appointment::blocked_range()`; for blocks, their end), `status`. Because the
engine never lets an appointment's blocked range overlap a block, blocks
share the same guard: creating a block over an active appointment fails
until the appointment is moved or cancelled, and the block command merges
overlapping blocks of the same professional before inserting. SQL columns
use the schema's `staff_id`; the core's "professional" is the same entity.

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

Row-level security scopes every row by `tenant_id`. SQLSTATE `23P01`
(exclusion violation) maps to the domain error "slot taken".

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

## Next phase: persistence decisions

Decisions the storage and API phase must implement. The core above already
provides `check_start`, `Appointment` and the overlap rule.

### Cancellation

- Soft status change `active` → `cancelled`; rows are never deleted (audit).
  The `EXCLUDE` predicate (`WHERE status = 'active'`) and the SQLite overlap
  query ignore cancelled rows, so the interval is freed in the same
  transaction and is bookable immediately.
- Who may cancel: the business (owner, admin, the staff member for their own
  agenda) and the customer through the `manage_token` link sent by email
  (only the hash is stored). The customer link respects the business's
  cancellation policy (minimum notice); the business can always cancel.
- Cancelling an already cancelled appointment succeeds without changes
  (naturally idempotent).

### Atomic rescheduling

One transaction: lock and re-read the appointment by `(tenant_id, id)`
(`SELECT ... FOR UPDATE` / inside `BEGIN IMMEDIATE`), rebuild the agenda
**without** that appointment, re-validate the new start with `check_start`,
then update `start_at`, `service_end` and `blocked_until` in place, so the
constraint checks the new range atomically against everything else. On
`23P01` or a failed check the transaction rolls back and the original
appointment stays untouched. Rescheduling keeps the original duration and
buffer snapshot (`service_snapshot_json`); only an explicit service change
takes the service's current timing.

### Idempotency

Booking, reschedule and cancel commands accept an `Idempotency-Key` header
(client-generated UUID). It is stored with `UNIQUE (tenant_id, key)`, a hash
of the request payload, the resulting appointment id and response, and an
expiry (24 h). A retry with the same key and payload returns the stored
response; the same key with a different payload returns `422`. The key is
written in the same transaction as the booking.

### Schedule, duration, buffer and step changes with existing bookings

- Existing appointments keep their snapshot and stay valid: they are never
  moved, shortened or cancelled automatically. New bookings use the new
  rules.
- Appointments that end up outside the new working time are surfaced to the
  business as conflicts to resolve by hand (a list endpoint), never
  auto-cancelled.
- Creating a block over an active appointment is rejected by the guard and
  reported with the conflicting appointments.
- Clients holding stale slots get `OffGrid` or `Taken` and must refresh.

### Phase plan

1. Schema and migrations for SQLite and PostgreSQL: `agenda_entries`
   (`tenant_id`, `staff_id`, `kind`, `booking_id`, `start_at`,
   `service_end`, `blocked_until`, `status`) plus the idempotency table.
2. PostgreSQL: `btree_gist`, the `EXCLUDE` constraint above and RLS by
   `tenant_id`.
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

## Quality gates

| Layer | Gate |
|---|---|
| `tempro-core` | 100% line coverage (CI fails below), property tests, mutation tests (`cargo-mutants`, run locally) |
| Adapters | Integration tests against real SQLite and PostgreSQL |
| Panel | Vitest + Testing Library, Playwright end-to-end tests planned |
| Everything | `rustfmt`, `clippy -D warnings` (pedantic), `cargo-deny` |

## API contract

`api/openapi.yaml` is the single source of truth for clients. The API is
versioned (`/v1`) and only grows within a version. `/v1/meta` reports the
server version and roles so clients can adapt to older instances.
