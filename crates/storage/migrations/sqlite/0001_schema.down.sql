-- Reverts 0001_schema.up.sql: drops every table AND ALL THEIR DATA.
--
-- `tempro migrate --down-to` refuses to go below version 1, so only the
-- tests run this script; it exists to prove that the up is fully described.
--
-- Children first: with foreign_keys = ON, dropping a referenced table that
-- still has referencing rows fails. Indexes and triggers go with their table.

DROP TABLE idempotency_keys;
DROP TABLE agenda_entries;
DROP TABLE staff;
DROP TABLE tenants;
