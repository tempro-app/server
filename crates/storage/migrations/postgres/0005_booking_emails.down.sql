-- Reverts 0005_booking_emails.up.sql.
--
-- LOSES DATA: the hashes of the tokens sent by email, so the links of every
-- email stop working. The token shown when booking keeps working.
--
-- Policies, grants, indexes and constraints go with the table.

DROP TABLE booking_email_tokens;
