-- Managing the members of a business from its panel. See docs/ARCHITECTURE.md,
-- "Managing the members".
--
-- Only grants: until now nothing changed or removed a member. The email, which
-- is who the member is, stays out of reach. The policy `tenant_isolation`
-- limits both to the tenant of the transaction; `member_by_email` is only for
-- SELECT, so it opens no row to them.
--
-- Expand only: the previous binary never updates or deletes a member. SQLite
-- has no grants and needs no migration.

GRANT UPDATE (role, staff_id), DELETE ON members TO tempro_app;
