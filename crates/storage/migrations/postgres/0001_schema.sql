-- Persistence schema (PostgreSQL). See docs/ARCHITECTURE.md, "Double-booking
-- protection (storage contract)".

CREATE EXTENSION IF NOT EXISTS btree_gist;

CREATE TABLE tenants (
    id         uuid        PRIMARY KEY,
    created_at timestamptz NOT NULL DEFAULT now()
);

-- A staff id is only unique inside its tenant: the same value may exist in
-- two tenants without any relation between them.
CREATE TABLE staff (
    tenant_id      uuid   NOT NULL REFERENCES tenants (id),
    id             uuid   NOT NULL,
    -- Bumped by every configuration change (schedule, services, policy) so
    -- booking transactions can detect a stale configuration.
    config_version bigint NOT NULL DEFAULT 0 CHECK (config_version >= 0),
    PRIMARY KEY (tenant_id, id),
    CONSTRAINT staff_tenant_id_id_key UNIQUE (tenant_id, id)
);

-- Appointments and blocks share one table so one constraint guards both.
CREATE TABLE agenda_entries (
    id            uuid        NOT NULL,
    tenant_id     uuid        NOT NULL,
    staff_id      uuid        NOT NULL,
    kind          text        NOT NULL,
    booking_id    uuid,
    start_at      timestamptz NOT NULL,
    service_end   timestamptz,
    blocked_until timestamptz NOT NULL,
    status        text        NOT NULL DEFAULT 'active',
    created_at    timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, id),
    -- A row can never land in another tenant's partition of the guard.
    FOREIGN KEY (tenant_id, staff_id) REFERENCES staff (tenant_id, id),
    CONSTRAINT agenda_entries_kind_check CHECK (kind IN ('appointment', 'block')),
    -- An unknown status would escape the `status = 'active'` predicate.
    CONSTRAINT agenda_entries_status_check CHECK (status IN ('active', 'cancelled')),
    -- tstzrange(start_at, NULL) would block the agenda forever.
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
);

-- The double-booking guard: two active entries of one professional of one
-- tenant never overlap, whatever grid, step or service produced them. The
-- index also serves the agenda loading query (interval intersection).
ALTER TABLE agenda_entries ADD CONSTRAINT agenda_entries_no_overlap
    EXCLUDE USING gist (
        tenant_id WITH =,
        staff_id WITH =,
        tstzrange(start_at, blocked_until, '[)') WITH &&
    ) WHERE (status = 'active');

CREATE INDEX agenda_entries_booking_idx ON agenda_entries (tenant_id, booking_id)
    WHERE booking_id IS NOT NULL;

-- Status transitions are one-way: there is no restore.
CREATE FUNCTION agenda_entries_one_way_status() RETURNS trigger
    LANGUAGE plpgsql AS $$
BEGIN
    IF OLD.status = 'cancelled' AND NEW.status <> 'cancelled' THEN
        RAISE EXCEPTION 'agenda entry % is cancelled and cannot be restored', OLD.id
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER agenda_entries_one_way_status
    BEFORE UPDATE OF status ON agenda_entries
    FOR EACH ROW EXECUTE FUNCTION agenda_entries_one_way_status();

CREATE TABLE idempotency_keys (
    tenant_id       uuid        NOT NULL REFERENCES tenants (id),
    operation       text        NOT NULL,
    -- The caller scope: business user, customer manage context or anonymous.
    caller          text        NOT NULL,
    idempotency_key uuid        NOT NULL,
    payload_hash    bytea       NOT NULL,
    appointment_id  uuid,
    -- Identifiers and times only; never a manage token or link.
    response        text,
    created_at      timestamptz NOT NULL,
    expires_at      timestamptz NOT NULL,
    PRIMARY KEY (tenant_id, operation, caller, idempotency_key),
    CONSTRAINT idempotency_keys_operation_check
        CHECK (operation IN ('book', 'reschedule', 'cancel')),
    CONSTRAINT idempotency_keys_payload_hash_check CHECK (octet_length(payload_hash) = 32),
    CONSTRAINT idempotency_keys_expiry_check CHECK (expires_at > created_at)
);

CREATE INDEX idempotency_keys_expires_idx ON idempotency_keys (expires_at);
