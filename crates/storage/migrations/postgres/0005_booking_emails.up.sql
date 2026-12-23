-- Tokens of the manage links sent by email. Only the hash of the token of a
-- booking is stored, so every email with a link gets a token of its own.
--
-- Expand only: the previous binary never reads or writes this table, so it
-- does not accept the links of emails. The settings it writes send none.

CREATE TABLE booking_email_tokens (
    tenant_id  uuid        NOT NULL,
    -- SHA-256 of the token; the token itself is never stored.
    token_hash bytea       NOT NULL,
    booking_id uuid        NOT NULL,
    -- The job that sent the email. Without a foreign key: jobs are deleted
    -- when they are done. One job stores a token per attempt.
    job_id     uuid        NOT NULL,
    purpose    text        NOT NULL,
    -- The start of the appointment the email was about.
    start_at   timestamptz NOT NULL,
    created_at timestamptz NOT NULL,
    PRIMARY KEY (tenant_id, token_hash),
    FOREIGN KEY (tenant_id, booking_id) REFERENCES bookings (tenant_id, id),
    CONSTRAINT booking_email_tokens_hash_check CHECK (octet_length(token_hash) = 32),
    CONSTRAINT booking_email_tokens_purpose_check
        CHECK (purpose IN ('confirmation', 'reminder', 'rescheduled', 'cancelled'))
);

-- Serves the foreign key and the search for an earlier reminder.
CREATE INDEX booking_email_tokens_booking_idx
    ON booking_email_tokens (tenant_id, booking_id, purpose, start_at);

-- Serves the limit of recent emails to one address.
CREATE INDEX booking_email_tokens_created_idx
    ON booking_email_tokens (tenant_id, created_at);

-- A token is never changed nor withdrawn: its email may have arrived.
GRANT SELECT, INSERT ON booking_email_tokens TO tempro_app;

ALTER TABLE booking_email_tokens ENABLE ROW LEVEL SECURITY;
ALTER TABLE booking_email_tokens FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON booking_email_tokens
    USING (tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid)
    WITH CHECK (tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid);

-- Which emails the customers of a business get: none until it chooses.
ALTER TABLE business_settings ADD COLUMN email_confirmation boolean NOT NULL DEFAULT false;
ALTER TABLE business_settings ADD COLUMN email_rescheduled boolean NOT NULL DEFAULT false;
ALTER TABLE business_settings ADD COLUMN email_cancelled boolean NOT NULL DEFAULT false;
-- Hours before the appointment. NULL: no reminder.
ALTER TABLE business_settings ADD COLUMN email_reminder_hours bigint
    CONSTRAINT business_settings_email_reminder_check
    CHECK (email_reminder_hours BETWEEN 1 AND 168);
