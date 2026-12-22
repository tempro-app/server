-- Reverts 0004_job_queue.up.sql.
--
-- LOSES DATA: every job that did not run yet (it never will) and the record
-- of the failed ones.
--
-- Policies, grants, indexes and constraints go with the table.

DROP TABLE jobs;
