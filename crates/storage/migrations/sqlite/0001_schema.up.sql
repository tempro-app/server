-- Persistence schema (SQLite). See docs/ARCHITECTURE.md, "Double-booking
-- protection (storage contract)". Identifiers are 16-byte UUID blobs and
-- instants are whole seconds since the Unix epoch. The overlap guard is the
-- `SELECT` run inside `BEGIN IMMEDIATE` by the adapter; SQLite has no
-- exclusion constraints.

CREATE TABLE tenants (
    id         BLOB    NOT NULL PRIMARY KEY CHECK (length(id) = 16),
    created_at INTEGER NOT NULL DEFAULT (unixepoch())
) STRICT;

-- A staff id is only unique inside its tenant.
CREATE TABLE staff (
    tenant_id      BLOB    NOT NULL REFERENCES tenants (id) CHECK (length(tenant_id) = 16),
    id             BLOB    NOT NULL CHECK (length(id) = 16),
    -- Bumped by every configuration change so booking transactions can
    -- detect a stale configuration.
    config_version INTEGER NOT NULL DEFAULT 0 CHECK (config_version >= 0),
    PRIMARY KEY (tenant_id, id),
    UNIQUE (tenant_id, id)
) STRICT;

CREATE TABLE agenda_entries (
    id            BLOB    NOT NULL CHECK (length(id) = 16),
    tenant_id     BLOB    NOT NULL CHECK (length(tenant_id) = 16),
    staff_id      BLOB    NOT NULL CHECK (length(staff_id) = 16),
    kind          TEXT    NOT NULL,
    booking_id    BLOB    CHECK (booking_id IS NULL OR length(booking_id) = 16),
    start_at      INTEGER NOT NULL,
    service_end   INTEGER,
    blocked_until INTEGER NOT NULL,
    status        TEXT    NOT NULL DEFAULT 'active',
    created_at    INTEGER NOT NULL DEFAULT (unixepoch()),
    PRIMARY KEY (tenant_id, id),
    FOREIGN KEY (tenant_id, staff_id) REFERENCES staff (tenant_id, id),
    CONSTRAINT agenda_entries_kind_check CHECK (kind IN ('appointment', 'block')),
    CONSTRAINT agenda_entries_status_check CHECK (status IN ('active', 'cancelled')),
    CONSTRAINT agenda_entries_range_check CHECK (blocked_until > start_at),
    CONSTRAINT agenda_entries_appointment_check CHECK (
        kind <> 'appointment' OR (
            service_end IS NOT NULL
            AND booking_id IS NOT NULL
            AND service_end > start_at
            AND blocked_until >= service_end
        )
    ),
    CONSTRAINT agenda_entries_block_check CHECK (
        kind <> 'block' OR (service_end IS NULL AND booking_id IS NULL)
    )
) STRICT;

-- Serves the overlap SELECT and the agenda loading query.
CREATE INDEX agenda_entries_staff_time_idx
    ON agenda_entries (tenant_id, staff_id, start_at, blocked_until);

CREATE INDEX agenda_entries_booking_idx ON agenda_entries (tenant_id, booking_id)
    WHERE booking_id IS NOT NULL;

-- Status transitions are one-way: on SQLite only the overlap SELECT protects
-- a row turning active, so a restore must be impossible.
CREATE TRIGGER agenda_entries_one_way_status
    BEFORE UPDATE OF status ON agenda_entries
    WHEN OLD.status = 'cancelled' AND NEW.status <> 'cancelled'
BEGIN
    SELECT RAISE(ABORT, 'agenda entry is cancelled and cannot be restored');
END;

CREATE TABLE idempotency_keys (
    tenant_id       BLOB    NOT NULL REFERENCES tenants (id) CHECK (length(tenant_id) = 16),
    operation       TEXT    NOT NULL,
    caller          TEXT    NOT NULL,
    idempotency_key BLOB    NOT NULL CHECK (length(idempotency_key) = 16),
    payload_hash    BLOB    NOT NULL CHECK (length(payload_hash) = 32),
    appointment_id  BLOB,
    -- Identifiers and times only; never a manage token or link.
    response        TEXT,
    created_at      INTEGER NOT NULL,
    expires_at      INTEGER NOT NULL,
    PRIMARY KEY (tenant_id, operation, caller, idempotency_key),
    CONSTRAINT idempotency_keys_operation_check
        CHECK (operation IN ('book', 'reschedule', 'cancel')),
    CONSTRAINT idempotency_keys_expiry_check CHECK (expires_at > created_at)
) STRICT;

CREATE INDEX idempotency_keys_expires_idx ON idempotency_keys (expires_at);
