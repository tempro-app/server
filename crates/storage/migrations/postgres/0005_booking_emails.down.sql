-- Reverts 0005_booking_emails.up.sql.
--
-- LOSES DATA: the hashes of the tokens sent by email, so the links of every
-- email stop working (the token shown when booking keeps working), and which
-- emails each business chose.
--
-- Policies, grants, indexes and constraints go with the table.

DROP TABLE booking_email_tokens;

ALTER TABLE business_settings DROP COLUMN email_reminder_hours;
ALTER TABLE business_settings DROP COLUMN email_cancelled;
ALTER TABLE business_settings DROP COLUMN email_rescheduled;
ALTER TABLE business_settings DROP COLUMN email_confirmation;
