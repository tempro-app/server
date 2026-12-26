-- Transferring the ownership of a business. See docs/ARCHITECTURE.md,
-- "Transferring the ownership".
--
-- Expand only: the previous binary never reads or writes the table. While it
-- still runs it may remove the recipient of an offer, which then counts as none.
-- Another role for the recipient does not matter.

CREATE TABLE ownership_transfers (
    tenant_id      uuid        NOT NULL REFERENCES tenants (id),
    id             uuid        NOT NULL,
    -- What the owner does when somebody else becomes the owner.
    previous_owner text        NOT NULL,

    -- An offer. No foreign keys to `members`: a member can always be removed.
    owner_id       uuid,
    recipient_id   uuid,
    requested_at   timestamptz,
    expires_at     timestamptz,

    -- A transfer that is done, kept some days for its notices: the previous
    -- owner may not be a member any more.
    completed_at   timestamptz,
    previous_email text,
    new_email      text,

    PRIMARY KEY (tenant_id, id),
    CONSTRAINT ownership_transfers_previous_owner_check
        CHECK (previous_owner IN ('admin', 'leaves')),
    -- One or the other: an offer holds no addresses.
    CONSTRAINT ownership_transfers_state_check CHECK (
        num_nonnulls(owner_id, recipient_id, requested_at, expires_at)
            = CASE WHEN completed_at IS NULL THEN 4 ELSE 0 END
        AND num_nonnulls(previous_email, new_email)
            = CASE WHEN completed_at IS NULL THEN 0 ELSE 2 END
    )
);

-- One offer per business at most.
CREATE UNIQUE INDEX ownership_transfers_offer_idx ON ownership_transfers (tenant_id)
    WHERE completed_at IS NULL;

-- A row is created or deleted, never changed.
GRANT SELECT, INSERT, DELETE ON ownership_transfers TO tempro_app;

ALTER TABLE ownership_transfers ENABLE ROW LEVEL SECURITY;
ALTER TABLE ownership_transfers FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON ownership_transfers
    USING (tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid)
    WITH CHECK (tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid);
