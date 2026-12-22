-- Reverts 0002_tenant_isolation.up.sql.
--
-- DANGER: at version 1 there is NO TENANT ISOLATION, row-level security is
-- off. The grants go first, so the application role loses all access before
-- the policies disappear (fail closed): it cannot read or write anything
-- until 0002 is applied again. Never grant it access to the tables by hand at
-- this version.
--
-- The `tempro_app` role stays: roles belong to the whole cluster, this one
-- may predate the migration (deploy/postgres/roles.sql creates it too), other
-- databases may use it and the server login is a member of it.

REVOKE ALL ON tenants, staff, agenda_entries, idempotency_keys FROM tempro_app;

DROP POLICY tenant_isolation ON idempotency_keys;
ALTER TABLE idempotency_keys NO FORCE ROW LEVEL SECURITY;
ALTER TABLE idempotency_keys DISABLE ROW LEVEL SECURITY;

DROP POLICY tenant_isolation ON agenda_entries;
ALTER TABLE agenda_entries NO FORCE ROW LEVEL SECURITY;
ALTER TABLE agenda_entries DISABLE ROW LEVEL SECURITY;

DROP POLICY tenant_isolation ON staff;
ALTER TABLE staff NO FORCE ROW LEVEL SECURITY;
ALTER TABLE staff DISABLE ROW LEVEL SECURITY;

DROP POLICY tenant_isolation ON tenants;
ALTER TABLE tenants NO FORCE ROW LEVEL SECURITY;
ALTER TABLE tenants DISABLE ROW LEVEL SECURITY;
