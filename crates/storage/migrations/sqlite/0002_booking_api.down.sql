-- Reverts 0002_booking_api.up.sql.
--
-- LOSES DATA: the profile, policies, services and schedules of every
-- business, and the customer, service, price and manage token of every
-- booking. The appointments themselves stay in `agenda_entries` (times,
-- professional and status), without anything that says who they are for.
--
-- Children first (foreign_keys = ON). Indexes go with their table.

DROP TABLE bookings;
DROP TABLE staff_services;
DROP TABLE services;
DROP TABLE staff_shifts;
ALTER TABLE staff DROP COLUMN active;
ALTER TABLE staff DROP COLUMN name;
DROP TABLE business_hours;
DROP TABLE business_settings;
DROP TABLE business_slugs;
