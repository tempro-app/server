-- The job queue: work to do after a command, stored in its transaction.
--
-- Expand only: the previous binary never reads or writes this table.

CREATE TABLE jobs (
    -- Globally unique: a worker settles a job by its id, whatever the tenant.
    id           uuid        NOT NULL PRIMARY KEY,
    tenant_id    uuid        NOT NULL REFERENCES tenants (id),
    kind         text        NOT NULL,
    -- A JSON object of identifiers. Never names, phones, emails or tokens.
    payload      text        NOT NULL,
    run_at       timestamptz NOT NULL,
    -- Attempts started, counted by the claim.
    attempts     bigint      NOT NULL DEFAULT 0,
    max_attempts bigint      NOT NULL,
    -- Held by an attempt until then. NULL: nobody has it.
    locked_until timestamptz,
    -- Given up. The row stays for whoever investigates.
    failed_at    timestamptz,
    -- A stable code, never the message of an error.
    last_error   text,
    created_at   timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT jobs_kind_check CHECK (kind ~ '^[a-z][a-z0-9_.]*$' AND length(kind) <= 64),
    CONSTRAINT jobs_payload_check CHECK (jsonb_typeof(payload::jsonb) = 'object'),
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
        AND (last_error IS NULL
            OR (last_error ~ '^[a-z][a-z0-9_.]*$' AND length(last_error) <= 64))
    )
);

-- Serves the claim: due jobs that did not fail, oldest first.
CREATE INDEX jobs_due_idx ON jobs (run_at, id) WHERE failed_at IS NULL;

-- What a job is and whose it is never changes: only its progress does.
GRANT SELECT, INSERT, DELETE ON jobs TO tempro_app;
GRANT UPDATE (run_at, attempts, locked_until, failed_at, last_error) ON jobs TO tempro_app;

ALTER TABLE jobs ENABLE ROW LEVEL SECURITY;
ALTER TABLE jobs FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON jobs
    USING (tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid)
    WITH CHECK (tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid);

-- The worker serves every tenant. Its operations, and nothing else, set
-- `set_config('app.job_worker', 'on', true)` in their transaction. It opens
-- this table only, and with neither setting no row is visible. There is no
-- INSERT: a job is always stored on behalf of its tenant.
CREATE POLICY job_worker_select ON jobs FOR SELECT
    USING (current_setting('app.job_worker', true) = 'on');
CREATE POLICY job_worker_update ON jobs FOR UPDATE
    USING (current_setting('app.job_worker', true) = 'on')
    WITH CHECK (current_setting('app.job_worker', true) = 'on');
CREATE POLICY job_worker_delete ON jobs FOR DELETE
    USING (current_setting('app.job_worker', true) = 'on');
