-- Reverts 0007_panel_management.up.sql.
--
-- LOSES DATA: every day off, so those days can be booked again. The versions
-- of the configurations start again from 0.
--
-- The policy, the grants and the constraints go with the table and the column.

DROP TABLE days_off;
ALTER TABLE business_settings DROP COLUMN config_version;
