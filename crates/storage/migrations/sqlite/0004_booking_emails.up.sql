-- Tokens of the manage links sent by email. Only the hash of the token of a
-- booking is stored, so every email with a link gets a token of its own.
-- Mirrors PostgreSQL 0005.
--
-- Expand only: the previous binary never reads or writes this table, so it
-- does not accept the links of emails. The settings it writes send none.

CREATE TABLE booking_email_tokens (
    tenant_id  BLOB    NOT NULL,
    -- SHA-256 of the token; the token itself is never stored.
    token_hash BLOB    NOT NULL,
    booking_id BLOB    NOT NULL,
    -- The job that sent the email. Without a foreign key: jobs are deleted
    -- when they are done. One job stores a token per attempt.
    job_id     BLOB    NOT NULL CHECK (length(job_id) = 16),
    purpose    TEXT    NOT NULL,
    -- The start of the appointment the email was about.
    start_at   INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (tenant_id, token_hash),
    FOREIGN KEY (tenant_id, booking_id) REFERENCES bookings (tenant_id, id),
    CONSTRAINT booking_email_tokens_hash_check CHECK (length(token_hash) = 32),
    CONSTRAINT booking_email_tokens_purpose_check
        CHECK (purpose IN ('confirmation', 'reminder', 'rescheduled', 'cancelled'))
) STRICT;

-- Serves the foreign key and the search for an earlier reminder.
CREATE INDEX booking_email_tokens_booking_idx
    ON booking_email_tokens (tenant_id, booking_id, purpose, start_at);

-- Serves the limit of recent emails to one address.
CREATE INDEX booking_email_tokens_created_idx
    ON booking_email_tokens (tenant_id, created_at);

-- Which emails the customers of a business get: none until it chooses.
ALTER TABLE business_settings ADD COLUMN email_confirmation INTEGER NOT NULL DEFAULT 0
    CHECK (email_confirmation IN (0, 1));
ALTER TABLE business_settings ADD COLUMN email_rescheduled INTEGER NOT NULL DEFAULT 0
    CHECK (email_rescheduled IN (0, 1));
ALTER TABLE business_settings ADD COLUMN email_cancelled INTEGER NOT NULL DEFAULT 0
    CHECK (email_cancelled IN (0, 1));
-- Hours before the appointment. NULL: no reminder.
ALTER TABLE business_settings ADD COLUMN email_reminder_hours INTEGER
    CONSTRAINT business_settings_email_reminder_check
    CHECK (email_reminder_hours BETWEEN 1 AND 168);
