-- The panel: who may act on a business, and how they sign in with a code sent
-- by email. See docs/ARCHITECTURE.md, "Signing in to the panel".
--
-- Expand only: the previous binary never reads or writes these tables.

CREATE TABLE members (
    tenant_id  uuid        NOT NULL REFERENCES tenants (id),
    id         uuid        NOT NULL,
    -- In lower case: the application normalises it before it writes or looks.
    email      text        NOT NULL,
    role       text        NOT NULL,
    -- The professional the member is, if any.
    staff_id   uuid,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, id),
    -- The email first: it is also searched across businesses.
    CONSTRAINT members_email_key UNIQUE (email, tenant_id),
    FOREIGN KEY (tenant_id, staff_id) REFERENCES staff (tenant_id, id),
    CONSTRAINT members_email_check CHECK (octet_length(email) BETWEEN 3 AND 254),
    CONSTRAINT members_role_check CHECK (role IN ('owner', 'admin', 'professional'))
);

-- One owner per business at most.
CREATE UNIQUE INDEX members_owner_idx ON members (tenant_id) WHERE role = 'owner';

-- Serves the foreign key.
CREATE INDEX members_staff_idx ON members (tenant_id, staff_id);

-- Nothing changes or removes a member yet.
GRANT SELECT, INSERT ON members TO tempro_app;

ALTER TABLE members ENABLE ROW LEVEL SECURITY;
ALTER TABLE members FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON members
    USING (tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid)
    WITH CHECK (tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid);

-- Signing in starts with an email and no tenant. A transaction that sets
-- `app.member_email` sees the memberships of that email, in every business, and
-- nobody else's. It cannot write them.
CREATE POLICY member_by_email ON members FOR SELECT
    USING (email = NULLIF(current_setting('app.member_email', true), ''));

-- Requests for a code, also for emails that belong to nobody: the answer must
-- not tell them apart. Removed after a day.
CREATE TABLE panel_codes (
    id             uuid        NOT NULL PRIMARY KEY,
    -- A hash that says whose requests are counted together.
    slot           bytea       NOT NULL,
    email          text        NOT NULL,
    -- SHA-256 of what only the browser that asked knows.
    challenge_hash bytea       NOT NULL CONSTRAINT panel_codes_challenge_key UNIQUE,
    -- Over the hash above and the code. NULL until the email is written.
    code_hash      bytea,
    wrong          bigint      NOT NULL DEFAULT 0,
    asked_at       timestamptz NOT NULL,
    -- Used, replaced by a later request, or signed out everywhere.
    closed_at      timestamptz,
    CONSTRAINT panel_codes_hash_check CHECK (
        octet_length(slot) = 32
        AND octet_length(challenge_hash) = 32
        AND (code_hash IS NULL OR octet_length(code_hash) = 32)
    ),
    CONSTRAINT panel_codes_email_check CHECK (octet_length(email) BETWEEN 3 AND 254),
    CONSTRAINT panel_codes_wrong_check CHECK (wrong BETWEEN 0 AND 4294967295)
);

-- Serves the limit of codes, and closing the earlier ones.
CREATE INDEX panel_codes_slot_idx ON panel_codes (slot, asked_at);
-- Serves signing out everywhere.
CREATE INDEX panel_codes_email_idx ON panel_codes (email) WHERE closed_at IS NULL;
-- Serves the clean-up.
CREATE INDEX panel_codes_asked_idx ON panel_codes (asked_at);

CREATE TABLE panel_sessions (
    -- SHA-256 of the token in the cookie; the token itself is never stored.
    token_hash bytea       NOT NULL PRIMARY KEY,
    -- Not a member: one session serves every business of the email, and what it
    -- may do is read from `members` on each request.
    email      text        NOT NULL,
    created_at timestamptz NOT NULL,
    used_at    timestamptz NOT NULL,
    CONSTRAINT panel_sessions_hash_check CHECK (octet_length(token_hash) = 32),
    CONSTRAINT panel_sessions_email_check CHECK (octet_length(email) BETWEEN 3 AND 254)
);

-- Serves signing out everywhere.
CREATE INDEX panel_sessions_email_idx ON panel_sessions (email);
-- Serves the clean-up.
CREATE INDEX panel_sessions_used_idx ON panel_sessions (used_at);

-- Browsers that signed in before. They open nothing: they ask for codes in a
-- slot of their own.
CREATE TABLE panel_devices (
    token_hash bytea       NOT NULL PRIMARY KEY,
    email      text        NOT NULL,
    created_at timestamptz NOT NULL,
    CONSTRAINT panel_devices_hash_check CHECK (octet_length(token_hash) = 32),
    CONSTRAINT panel_devices_email_check CHECK (octet_length(email) BETWEEN 3 AND 254)
);

CREATE INDEX panel_devices_email_idx ON panel_devices (email);
CREATE INDEX panel_devices_created_idx ON panel_devices (created_at);

GRANT SELECT, INSERT, DELETE ON panel_codes, panel_sessions, panel_devices TO tempro_app;
GRANT UPDATE (code_hash, wrong, closed_at) ON panel_codes TO tempro_app;
GRANT UPDATE (used_at) ON panel_sessions TO tempro_app;
-- Never written again: the clean-up locks the rows, which takes some UPDATE.
GRANT UPDATE (created_at) ON panel_devices TO tempro_app;

-- These three belong to no tenant. Only the sign-in operations set
-- `set_config('app.panel_sign_in', 'on', true)` in their transaction; for
-- everybody else, whatever their tenant, the tables are empty.
ALTER TABLE panel_codes ENABLE ROW LEVEL SECURITY;
ALTER TABLE panel_codes FORCE ROW LEVEL SECURITY;
CREATE POLICY panel_sign_in ON panel_codes
    USING (current_setting('app.panel_sign_in', true) = 'on')
    WITH CHECK (current_setting('app.panel_sign_in', true) = 'on');
ALTER TABLE panel_sessions ENABLE ROW LEVEL SECURITY;
ALTER TABLE panel_sessions FORCE ROW LEVEL SECURITY;
CREATE POLICY panel_sign_in ON panel_sessions
    USING (current_setting('app.panel_sign_in', true) = 'on')
    WITH CHECK (current_setting('app.panel_sign_in', true) = 'on');
ALTER TABLE panel_devices ENABLE ROW LEVEL SECURITY;
ALTER TABLE panel_devices FORCE ROW LEVEL SECURITY;
CREATE POLICY panel_sign_in ON panel_devices
    USING (current_setting('app.panel_sign_in', true) = 'on')
    WITH CHECK (current_setting('app.panel_sign_in', true) = 'on');
