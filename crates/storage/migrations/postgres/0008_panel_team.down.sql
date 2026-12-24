-- Reverts 0008_panel_team.up.sql. No data is lost: the members stay as they
-- are, and nothing changes or removes them any more.

REVOKE UPDATE (role, staff_id), DELETE ON members FROM tempro_app;
