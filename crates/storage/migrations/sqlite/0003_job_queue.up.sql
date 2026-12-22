-- The job queue: work to do after a command, stored in its transaction.
-- Mirrors PostgreSQL 0004.
--
-- Expand only: the previous binary never reads or writes this table.

CREATE TABLE jobs (
    -- Globally unique: a worker settles a job by its id, whatever the tenant.
    id           BLOB    NOT NULL PRIMARY KEY CHECK (length(id) = 16),
    tenant_id    BLOB    NOT NULL REFERENCES tenants (id) CHECK (length(tenant_id) = 16),
    kind         TEXT    NOT NULL,
    -- A JSON object of identifiers. Never names, phones, emails or tokens.
    payload      TEXT    NOT NULL,
    run_at       INTEGER NOT NULL,
    -- Attempts started, counted by the claim.
    attempts     INTEGER NOT NULL DEFAULT 0,
    max_attempts INTEGER NOT NULL,
    -- Held by an attempt until then. NULL: nobody has it.
    locked_until INTEGER,
    -- Given up. The row stays for whoever investigates.
    failed_at    INTEGER,
    -- A stable code, never the message of an error.
    last_error   TEXT,
    created_at   INTEGER NOT NULL DEFAULT (unixepoch()),
    CONSTRAINT jobs_kind_check CHECK (
        kind GLOB '[a-z]*' AND kind NOT GLOB '*[^a-z0-9_.]*' AND length(kind) <= 64
    ),
    CONSTRAINT jobs_payload_check CHECK (json_valid(payload) AND json_type(payload) = 'object'),
    CONSTRAINT jobs_attempts_check CHECK (
        max_attempts BETWEEN 1 AND 4294967295
        AND attempts BETWEEN 0 AND max_attempts
    ),
    -- Only a started job is held, and a failed one is not.
    CONSTRAINT jobs_lease_check CHECK (
        locked_until IS NULL OR (attempts > 0 AND failed_at IS NULL)
    ),
    CONSTRAINT jobs_error_check CHECK (
        (failed_at IS NULL OR last_error IS NOT NULL)
        AND (last_error IS NULL OR (
            last_error GLOB '[a-z]*' AND last_error NOT GLOB '*[^a-z0-9_.]*'
            AND length(last_error) <= 64
        ))
    )
) STRICT;

-- Serves the claim: due jobs that did not fail, oldest first.
CREATE INDEX jobs_due_idx ON jobs (run_at, id) WHERE failed_at IS NULL;
