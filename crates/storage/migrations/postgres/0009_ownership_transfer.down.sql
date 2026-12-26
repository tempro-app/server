-- Reverts 0009_ownership_transfer.up.sql. Every business keeps the owner it has
-- now.
--
-- LOSES DATA: the open offers, which can no longer be accepted, and the
-- addresses for the notices of a transfer that were not sent yet. Their jobs
-- stay in the queue, and the previous binary does not take them.
--
-- The policy, the grants, the index and the constraints go with the table.

DROP TABLE ownership_transfers;
