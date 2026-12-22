-- Reverts 0001_schema.up.sql: drops every table AND ALL THEIR DATA.
--
-- `tempro migrate --down-to` refuses to go below version 1, so only the
-- tests run this script; it exists to prove that the up is fully described.
--
-- The btree_gist extension stays: the up creates it only IF NOT EXISTS, so it
-- may predate tempro and other objects of the database may depend on it. An
-- unused extension is harmless and the up accepts it.

DROP TABLE idempotency_keys;
-- Its indexes, constraints and trigger go with it.
DROP TABLE agenda_entries;
DROP FUNCTION agenda_entries_one_way_status();
DROP TABLE staff;
DROP TABLE tenants;
