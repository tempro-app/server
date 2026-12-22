-- Configuration of a business (profile, policies, services, schedules) and
-- the bookings customers make through the public API.
--
-- Expand only: the previous binary keeps working. It inserts into `staff`
-- without the new columns, so they are nullable or have a default, and it
-- never writes `bookings`, so `agenda_entries.booking_id` gets no foreign key.

-- Public slug of a business, resolved before the tenant is known. Holds
-- nothing but the slug and the tenant id, both public.
CREATE TABLE business_slugs (
    slug      TEXT NOT NULL PRIMARY KEY CHECK (length(slug) BETWEEN 3 AND 63),
    tenant_id BLOB NOT NULL UNIQUE REFERENCES tenants (id) CHECK (length(tenant_id) = 16)
) STRICT;

CREATE TABLE business_settings (
    tenant_id             BLOB    NOT NULL PRIMARY KEY REFERENCES tenants (id)
                                  CHECK (length(tenant_id) = 16),
    name                  TEXT    NOT NULL,
    time_zone             TEXT    NOT NULL,
    currency              TEXT    NOT NULL,
    locale                TEXT    NOT NULL,
    slot_step_seconds     INTEGER NOT NULL,
    buffer_policy         TEXT    NOT NULL,
    min_advance_seconds   INTEGER NOT NULL,
    max_advance_seconds   INTEGER NOT NULL,
    -- Notice a customer needs to cancel or move a booking.
    min_notice_seconds    INTEGER NOT NULL,
    max_active_per_phone  INTEGER NOT NULL DEFAULT 2,
    CONSTRAINT business_settings_buffer_policy_check
        CHECK (buffer_policy IN ('within_working_hours', 'may_exceed_closing')),
    CONSTRAINT business_settings_booking_window_check CHECK (
        slot_step_seconds > 0
        AND min_advance_seconds >= 0
        AND max_advance_seconds >= min_advance_seconds
    ),
    CONSTRAINT business_settings_customer_policy_check
        CHECK (min_notice_seconds >= 0 AND max_active_per_phone >= 1)
) STRICT;

-- Opening hours: any number of intervals per ISO weekday (1 = Monday), as
-- minutes since midnight in the business time zone. The adapter guarantees
-- that intervals of one day do not overlap.
CREATE TABLE business_hours (
    tenant_id    BLOB    NOT NULL REFERENCES tenants (id) CHECK (length(tenant_id) = 16),
    weekday      INTEGER NOT NULL,
    start_minute INTEGER NOT NULL,
    end_minute   INTEGER NOT NULL,
    PRIMARY KEY (tenant_id, weekday, start_minute),
    CONSTRAINT business_hours_weekday_check CHECK (weekday BETWEEN 1 AND 7),
    CONSTRAINT business_hours_interval_check
        CHECK (start_minute >= 0 AND end_minute > start_minute AND end_minute < 1440)
) STRICT;

-- Without a name a professional is not public: rows written by the previous
-- binary stay hidden until they are configured.
ALTER TABLE staff ADD COLUMN name TEXT;
ALTER TABLE staff ADD COLUMN active INTEGER NOT NULL DEFAULT 1 CHECK (active IN (0, 1));

-- Shifts of a professional, like `business_hours`.
CREATE TABLE staff_shifts (
    tenant_id    BLOB    NOT NULL,
    staff_id     BLOB    NOT NULL,
    weekday      INTEGER NOT NULL,
    start_minute INTEGER NOT NULL,
    end_minute   INTEGER NOT NULL,
    PRIMARY KEY (tenant_id, staff_id, weekday, start_minute),
    FOREIGN KEY (tenant_id, staff_id) REFERENCES staff (tenant_id, id),
    CONSTRAINT staff_shifts_weekday_check CHECK (weekday BETWEEN 1 AND 7),
    CONSTRAINT staff_shifts_interval_check
        CHECK (start_minute >= 0 AND end_minute > start_minute AND end_minute < 1440)
) STRICT;

-- Services are deactivated, never deleted: bookings reference them.
CREATE TABLE services (
    tenant_id        BLOB    NOT NULL REFERENCES tenants (id) CHECK (length(tenant_id) = 16),
    id               BLOB    NOT NULL CHECK (length(id) = 16),
    name             TEXT    NOT NULL,
    duration_seconds INTEGER NOT NULL,
    buffer_seconds   INTEGER NOT NULL,
    -- Minor units of `business_settings.currency`.
    price_minor      INTEGER NOT NULL,
    active           INTEGER NOT NULL DEFAULT 1 CHECK (active IN (0, 1)),
    PRIMARY KEY (tenant_id, id),
    CONSTRAINT services_timing_check CHECK (duration_seconds > 0 AND buffer_seconds >= 0),
    CONSTRAINT services_price_check CHECK (price_minor >= 0)
) STRICT;

CREATE TABLE staff_services (
    tenant_id  BLOB NOT NULL,
    staff_id   BLOB NOT NULL,
    service_id BLOB NOT NULL,
    PRIMARY KEY (tenant_id, staff_id, service_id),
    FOREIGN KEY (tenant_id, staff_id) REFERENCES staff (tenant_id, id),
    FOREIGN KEY (tenant_id, service_id) REFERENCES services (tenant_id, id)
) STRICT;

CREATE INDEX staff_services_service_idx ON staff_services (tenant_id, service_id);

-- What a booking snapshots, written in the same transaction as its agenda
-- entry. Times, professional and status live only in `agenda_entries`
-- (`agenda_entries.booking_id = bookings.id`).
CREATE TABLE bookings (
    tenant_id         BLOB    NOT NULL REFERENCES tenants (id) CHECK (length(tenant_id) = 16),
    id                BLOB    NOT NULL CHECK (length(id) = 16),
    service_id        BLOB    NOT NULL,
    service_name      TEXT    NOT NULL,
    price_minor       INTEGER NOT NULL,
    currency          TEXT    NOT NULL,
    -- Personal data.
    customer_name     TEXT    NOT NULL,
    customer_phone    TEXT    NOT NULL,
    customer_email    TEXT,
    source            TEXT    NOT NULL,
    -- SHA-256 of the manage token; the token itself is never stored.
    manage_token_hash BLOB    NOT NULL CHECK (length(manage_token_hash) = 32),
    created_at        INTEGER NOT NULL DEFAULT (unixepoch()),
    PRIMARY KEY (tenant_id, id),
    FOREIGN KEY (tenant_id, service_id) REFERENCES services (tenant_id, id),
    CONSTRAINT bookings_manage_token_key UNIQUE (tenant_id, manage_token_hash),
    CONSTRAINT bookings_source_check CHECK (source IN ('online')),
    CONSTRAINT bookings_price_check CHECK (price_minor >= 0)
) STRICT;

-- Serves the limit of active bookings per phone.
CREATE INDEX bookings_phone_idx ON bookings (tenant_id, customer_phone);
