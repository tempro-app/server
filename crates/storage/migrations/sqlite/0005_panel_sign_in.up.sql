-- The panel: who may act on a business, and how they sign in with a code sent
-- by email. See docs/ARCHITECTURE.md, "Signing in to the panel". Mirrors
-- PostgreSQL 0006.
--
-- Expand only: the previous binary never reads or writes these tables.

CREATE TABLE members (
    tenant_id  BLOB    NOT NULL REFERENCES tenants (id) CHECK (length(tenant_id) = 16),
    id         BLOB    NOT NULL CHECK (length(id) = 16),
    -- In lower case: the application normalises it before it writes or looks.
    email      TEXT    NOT NULL,
    role       TEXT    NOT NULL,
    -- The professional the member is, if any.
    staff_id   BLOB    CHECK (staff_id IS NULL OR length(staff_id) = 16),
    created_at INTEGER NOT NULL DEFAULT (unixepoch()),
    PRIMARY KEY (tenant_id, id),
    -- The email first: it is also searched across businesses.
    CONSTRAINT members_email_key UNIQUE (email, tenant_id),
    FOREIGN KEY (tenant_id, staff_id) REFERENCES staff (tenant_id, id),
    CONSTRAINT members_email_check CHECK (length(CAST(email AS BLOB)) BETWEEN 3 AND 254),
    CONSTRAINT members_role_check CHECK (role IN ('owner', 'admin', 'professional'))
) STRICT;

-- One owner per business at most.
CREATE UNIQUE INDEX members_owner_idx ON members (tenant_id) WHERE role = 'owner';

-- Serves the foreign key.
CREATE INDEX members_staff_idx ON members (tenant_id, staff_id);

-- Requests for a code, also for emails that belong to nobody: the answer must
-- not tell them apart. Removed after a day.
CREATE TABLE panel_codes (
    id             BLOB    NOT NULL PRIMARY KEY CHECK (length(id) = 16),
    -- A hash that says whose requests are counted together.
    slot           BLOB    NOT NULL,
    email          TEXT    NOT NULL,
    -- SHA-256 of what only the browser that asked knows.
    challenge_hash BLOB    NOT NULL CONSTRAINT panel_codes_challenge_key UNIQUE,
    -- Over the hash above and the code. NULL until the email is written.
    code_hash      BLOB,
    wrong          INTEGER NOT NULL DEFAULT 0,
    asked_at       INTEGER NOT NULL,
    -- Used, replaced by a later request, or signed out everywhere.
    closed_at      INTEGER,
    CONSTRAINT panel_codes_hash_check CHECK (
        length(slot) = 32
        AND length(challenge_hash) = 32
        AND (code_hash IS NULL OR length(code_hash) = 32)
    ),
    CONSTRAINT panel_codes_email_check CHECK (length(CAST(email AS BLOB)) BETWEEN 3 AND 254),
    CONSTRAINT panel_codes_wrong_check CHECK (wrong BETWEEN 0 AND 4294967295)
) STRICT;

-- Serves the limit of codes, and closing the earlier ones.
CREATE INDEX panel_codes_slot_idx ON panel_codes (slot, asked_at);
-- Serves signing out everywhere.
CREATE INDEX panel_codes_email_idx ON panel_codes (email) WHERE closed_at IS NULL;
-- Serves the clean-up.
CREATE INDEX panel_codes_asked_idx ON panel_codes (asked_at);

CREATE TABLE panel_sessions (
    -- SHA-256 of the token in the cookie; the token itself is never stored.
    token_hash BLOB    NOT NULL PRIMARY KEY CHECK (length(token_hash) = 32),
    -- Not a member: one session serves every business of the email, and what it
    -- may do is read from `members` on each request.
    email      TEXT    NOT NULL,
    created_at INTEGER NOT NULL,
    used_at    INTEGER NOT NULL,
    CONSTRAINT panel_sessions_email_check CHECK (length(CAST(email AS BLOB)) BETWEEN 3 AND 254)
) STRICT;

-- Serves signing out everywhere.
CREATE INDEX panel_sessions_email_idx ON panel_sessions (email);
-- Serves the clean-up.
CREATE INDEX panel_sessions_used_idx ON panel_sessions (used_at);

-- Browsers that signed in before. They open nothing: they ask for codes in a
-- slot of their own.
CREATE TABLE panel_devices (
    token_hash BLOB    NOT NULL PRIMARY KEY CHECK (length(token_hash) = 32),
    email      TEXT    NOT NULL,
    created_at INTEGER NOT NULL,
    CONSTRAINT panel_devices_email_check CHECK (length(CAST(email AS BLOB)) BETWEEN 3 AND 254)
) STRICT;

CREATE INDEX panel_devices_email_idx ON panel_devices (email);
CREATE INDEX panel_devices_created_idx ON panel_devices (created_at);
