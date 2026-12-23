-- Tokens of the manage links sent by email. Only the hash of the token of a
-- booking is stored, so every email with a link gets a token of its own.
-- Mirrors PostgreSQL 0005.
--
-- Expand only: the previous binary never reads or writes this table, so it
-- does not accept the links of emails.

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
    created_at INTEGER NOT NULL DEFAULT (unixepoch()),
    PRIMARY KEY (tenant_id, token_hash),
    FOREIGN KEY (tenant_id, booking_id) REFERENCES bookings (tenant_id, id),
    CONSTRAINT booking_email_tokens_hash_check CHECK (length(token_hash) = 32),
    CONSTRAINT booking_email_tokens_purpose_check
        CHECK (purpose IN ('confirmation', 'reminder', 'rescheduled'))
) STRICT;

-- Serves the foreign key and the search for an earlier reminder.
CREATE INDEX booking_email_tokens_booking_idx
    ON booking_email_tokens (tenant_id, booking_id, purpose, start_at);
