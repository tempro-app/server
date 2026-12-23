-- Reverts 0005_panel_sign_in.up.sql.
--
-- LOSES DATA: the members of every business with their roles, so each owner has
-- to be added again (`tempro owner add`). Everybody is signed out, and codes on
-- their way stop working.
--
-- Policies, grants, indexes and constraints go with the tables.

DROP TABLE panel_devices;
DROP TABLE panel_sessions;
DROP TABLE panel_codes;
DROP TABLE members;
