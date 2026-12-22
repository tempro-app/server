-- Configuration of a business (profile, policies, services, schedules) and
-- the bookings customers make through the public API.
--
-- Expand only: the previous binary keeps working. It inserts into `staff`
-- without the new columns, so they are nullable or have a default, and it
-- never writes `bookings`, so `agenda_entries.booking_id` gets no foreign key.

-- Public slug of a business. The slug is resolved BEFORE the tenant is known,
-- so no tenant-scoped policy can apply: this is the only table without
-- row-level security. It must never hold anything but the slug and the
-- tenant id, both public. The application role cannot change or delete a row.
CREATE TABLE business_slugs (
    slug      text NOT NULL PRIMARY KEY,
    tenant_id uuid NOT NULL UNIQUE REFERENCES tenants (id),
    CONSTRAINT business_slugs_slug_check CHECK (slug ~ '^[a-z0-9]+(-[a-z0-9]+)*$'
        AND length(slug) BETWEEN 3 AND 63)
);

CREATE TABLE business_settings (
    tenant_id             uuid   NOT NULL PRIMARY KEY REFERENCES tenants (id),
    name                  text   NOT NULL,
    time_zone             text   NOT NULL,
    currency              text   NOT NULL,
    locale                text   NOT NULL,
    slot_step_seconds     bigint NOT NULL,
    buffer_policy         text   NOT NULL,
    min_advance_seconds   bigint NOT NULL,
    max_advance_seconds   bigint NOT NULL,
    -- Notice a customer needs to cancel or move a booking.
    min_notice_seconds    bigint NOT NULL,
    max_active_per_phone  bigint NOT NULL DEFAULT 2,
    CONSTRAINT business_settings_buffer_policy_check
        CHECK (buffer_policy IN ('within_working_hours', 'may_exceed_closing')),
    CONSTRAINT business_settings_booking_window_check CHECK (
        slot_step_seconds > 0
        AND min_advance_seconds >= 0
        AND max_advance_seconds >= min_advance_seconds
    ),
    CONSTRAINT business_settings_customer_policy_check
        CHECK (min_notice_seconds >= 0 AND max_active_per_phone >= 1)
);

-- Opening hours: any number of intervals per ISO weekday (1 = Monday), as
-- minutes since midnight in the business time zone. The adapter guarantees
-- that intervals of one day do not overlap.
CREATE TABLE business_hours (
    tenant_id    uuid   NOT NULL REFERENCES tenants (id),
    weekday      bigint NOT NULL,
    start_minute bigint NOT NULL,
    end_minute   bigint NOT NULL,
    PRIMARY KEY (tenant_id, weekday, start_minute),
    CONSTRAINT business_hours_weekday_check CHECK (weekday BETWEEN 1 AND 7),
    CONSTRAINT business_hours_interval_check
        CHECK (start_minute >= 0 AND end_minute > start_minute AND end_minute < 1440)
);

-- Without a name a professional is not public: rows written by the previous
-- binary stay hidden until they are configured.
ALTER TABLE staff ADD COLUMN name text;
ALTER TABLE staff ADD COLUMN active boolean NOT NULL DEFAULT true;

-- Shifts of a professional, like `business_hours`.
CREATE TABLE staff_shifts (
    tenant_id    uuid   NOT NULL,
    staff_id     uuid   NOT NULL,
    weekday      bigint NOT NULL,
    start_minute bigint NOT NULL,
    end_minute   bigint NOT NULL,
    PRIMARY KEY (tenant_id, staff_id, weekday, start_minute),
    FOREIGN KEY (tenant_id, staff_id) REFERENCES staff (tenant_id, id),
    CONSTRAINT staff_shifts_weekday_check CHECK (weekday BETWEEN 1 AND 7),
    CONSTRAINT staff_shifts_interval_check
        CHECK (start_minute >= 0 AND end_minute > start_minute AND end_minute < 1440)
);

-- Services are deactivated, never deleted: bookings reference them.
CREATE TABLE services (
    tenant_id        uuid    NOT NULL REFERENCES tenants (id),
    id               uuid    NOT NULL,
    name             text    NOT NULL,
    duration_seconds bigint  NOT NULL,
    buffer_seconds   bigint  NOT NULL,
    -- Minor units of `business_settings.currency`.
    price_minor      bigint  NOT NULL,
    active           boolean NOT NULL DEFAULT true,
    PRIMARY KEY (tenant_id, id),
    CONSTRAINT services_timing_check CHECK (duration_seconds > 0 AND buffer_seconds >= 0),
    CONSTRAINT services_price_check CHECK (price_minor >= 0)
);

CREATE TABLE staff_services (
    tenant_id  uuid NOT NULL,
    staff_id   uuid NOT NULL,
    service_id uuid NOT NULL,
    PRIMARY KEY (tenant_id, staff_id, service_id),
    FOREIGN KEY (tenant_id, staff_id) REFERENCES staff (tenant_id, id),
    FOREIGN KEY (tenant_id, service_id) REFERENCES services (tenant_id, id)
);

CREATE INDEX staff_services_service_idx ON staff_services (tenant_id, service_id);

-- What a booking snapshots, written in the same transaction as its agenda
-- entry. Times, professional and status live only in `agenda_entries`
-- (`agenda_entries.booking_id = bookings.id`).
CREATE TABLE bookings (
    tenant_id         uuid        NOT NULL REFERENCES tenants (id),
    id                uuid        NOT NULL,
    service_id        uuid        NOT NULL,
    service_name      text        NOT NULL,
    price_minor       bigint      NOT NULL,
    currency          text        NOT NULL,
    -- Personal data.
    customer_name     text        NOT NULL,
    customer_phone    text        NOT NULL,
    customer_email    text,
    source            text        NOT NULL,
    -- SHA-256 of the manage token; the token itself is never stored.
    manage_token_hash bytea       NOT NULL,
    created_at        timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, id),
    FOREIGN KEY (tenant_id, service_id) REFERENCES services (tenant_id, id),
    CONSTRAINT bookings_manage_token_key UNIQUE (tenant_id, manage_token_hash),
    CONSTRAINT bookings_source_check CHECK (source IN ('online')),
    CONSTRAINT bookings_price_check CHECK (price_minor >= 0),
    CONSTRAINT bookings_manage_token_hash_check CHECK (octet_length(manage_token_hash) = 32)
);

-- Serves the limit of active bookings per phone.
CREATE INDEX bookings_phone_idx ON bookings (tenant_id, customer_phone);

GRANT SELECT, INSERT ON business_slugs TO tempro_app;
GRANT SELECT, INSERT, UPDATE ON business_settings, services TO tempro_app;
GRANT SELECT, INSERT, DELETE ON business_hours, staff_shifts, staff_services TO tempro_app;
GRANT SELECT, INSERT ON bookings TO tempro_app;

ALTER TABLE business_settings ENABLE ROW LEVEL SECURITY;
ALTER TABLE business_settings FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON business_settings
    USING (tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid)
    WITH CHECK (tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid);

ALTER TABLE business_hours ENABLE ROW LEVEL SECURITY;
ALTER TABLE business_hours FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON business_hours
    USING (tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid)
    WITH CHECK (tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid);

ALTER TABLE staff_shifts ENABLE ROW LEVEL SECURITY;
ALTER TABLE staff_shifts FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON staff_shifts
    USING (tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid)
    WITH CHECK (tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid);

ALTER TABLE services ENABLE ROW LEVEL SECURITY;
ALTER TABLE services FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON services
    USING (tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid)
    WITH CHECK (tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid);

ALTER TABLE staff_services ENABLE ROW LEVEL SECURITY;
ALTER TABLE staff_services FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON staff_services
    USING (tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid)
    WITH CHECK (tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid);

ALTER TABLE bookings ENABLE ROW LEVEL SECURITY;
ALTER TABLE bookings FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON bookings
    USING (tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid)
    WITH CHECK (tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid);
