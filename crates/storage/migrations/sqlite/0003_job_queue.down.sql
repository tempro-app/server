-- Reverts 0003_job_queue.up.sql.
--
-- LOSES DATA: every job that did not run yet (it never will) and the record
-- of the failed ones.
--
-- The index goes with the table.

DROP TABLE jobs;
