-- Changing the configuration from the panel: its version and the days off. See
-- docs/ARCHITECTURE.md, "Managing the business from the panel". Mirrors
-- PostgreSQL 0007.
--
-- Expand only: the previous binary never reads the column or the table. While
-- it still runs it offers days off as working days and does not count its own
-- configuration writes, which only its command line makes.

-- Bumped by every configuration write. A change from the panel says which
-- version it was based on, so nobody overwrites what they have not seen.
ALTER TABLE business_settings
    ADD COLUMN config_version INTEGER NOT NULL DEFAULT 0 CHECK (config_version >= 0);

CREATE TABLE days_off (
    tenant_id BLOB NOT NULL REFERENCES tenants (id) CHECK (length(tenant_id) = 16),
    id        BLOB NOT NULL CHECK (length(id) = 16),
    -- NULL: the whole business is closed.
    staff_id  BLOB CHECK (staff_id IS NULL OR length(staff_id) = 16),
    -- Civil dates in the time zone of the business, both included, written
    -- YYYY-MM-DD: they sort as text.
    first_day TEXT NOT NULL CHECK (first_day IS date(first_day)),
    last_day  TEXT NOT NULL CHECK (last_day IS date(last_day)),
    -- Private: it may say something about the health of somebody.
    reason    TEXT,
    PRIMARY KEY (tenant_id, id),
    FOREIGN KEY (tenant_id, staff_id) REFERENCES staff (tenant_id, id),
    CONSTRAINT days_off_range_check CHECK (last_day >= first_day),
    CONSTRAINT days_off_reason_check CHECK (length(reason) BETWEEN 1 AND 200)
) STRICT;
