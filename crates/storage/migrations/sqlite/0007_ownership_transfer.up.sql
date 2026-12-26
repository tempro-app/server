-- Transferring the ownership of a business. See docs/ARCHITECTURE.md,
-- "Transferring the ownership". Mirrors PostgreSQL 0009.
--
-- Expand only: the previous binary never reads or writes the table. While it
-- still runs it may remove the recipient of an offer, which then counts as none.
-- Another role for the recipient does not matter.

CREATE TABLE ownership_transfers (
    tenant_id      BLOB NOT NULL REFERENCES tenants (id) CHECK (length(tenant_id) = 16),
    id             BLOB NOT NULL CHECK (length(id) = 16),
    -- What the owner does when somebody else becomes the owner.
    previous_owner TEXT NOT NULL CHECK (previous_owner IN ('admin', 'leaves')),

    -- An offer. No foreign keys to `members`: a member can always be removed.
    owner_id       BLOB CHECK (owner_id IS NULL OR length(owner_id) = 16),
    recipient_id   BLOB CHECK (recipient_id IS NULL OR length(recipient_id) = 16),
    requested_at   INTEGER,
    expires_at     INTEGER,

    -- A transfer that is done, kept some days for its notices: the previous
    -- owner may not be a member any more.
    completed_at   INTEGER,
    previous_email TEXT,
    new_email      TEXT,

    PRIMARY KEY (tenant_id, id),
    -- One or the other: an offer holds no addresses.
    CONSTRAINT ownership_transfers_state_check CHECK (
        (owner_id IS NULL) + (recipient_id IS NULL)
            + (requested_at IS NULL) + (expires_at IS NULL)
            = CASE WHEN completed_at IS NULL THEN 0 ELSE 4 END
        AND (previous_email IS NULL) + (new_email IS NULL)
            = CASE WHEN completed_at IS NULL THEN 2 ELSE 0 END
    )
) STRICT;

-- One offer per business at most.
CREATE UNIQUE INDEX ownership_transfers_offer_idx ON ownership_transfers (tenant_id)
    WHERE completed_at IS NULL;
