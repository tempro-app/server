-- Changing the configuration from the panel: its version and the days off. See
-- docs/ARCHITECTURE.md, "Managing the business from the panel".
--
-- Expand only: the previous binary never reads the column or the table. While
-- it still runs it offers days off as working days and does not count its own
-- configuration writes, which only its command line makes.

-- Bumped by every configuration write. A change from the panel says which
-- version it was based on, so nobody overwrites what they have not seen.
ALTER TABLE business_settings
    ADD COLUMN config_version bigint NOT NULL DEFAULT 0,
    ADD CONSTRAINT business_settings_config_version_check CHECK (config_version >= 0);

CREATE TABLE days_off (
    tenant_id uuid NOT NULL REFERENCES tenants (id),
    id        uuid NOT NULL,
    -- NULL: the whole business is closed.
    staff_id  uuid,
    -- Civil dates in the time zone of the business, both included.
    first_day date NOT NULL,
    last_day  date NOT NULL,
    -- Private: it may say something about the health of somebody.
    reason    text,
    PRIMARY KEY (tenant_id, id),
    FOREIGN KEY (tenant_id, staff_id) REFERENCES staff (tenant_id, id),
    CONSTRAINT days_off_range_check CHECK (last_day >= first_day),
    CONSTRAINT days_off_reason_check CHECK (length(reason) BETWEEN 1 AND 200)
);

-- A day off is created or deleted, never changed.
GRANT SELECT, INSERT, DELETE ON days_off TO tempro_app;

ALTER TABLE days_off ENABLE ROW LEVEL SECURITY;
ALTER TABLE days_off FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON days_off
    USING (tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid)
    WITH CHECK (tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid);
