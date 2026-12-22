-- Tombstone statuses: a held duplicate merged into its original, and a stale
-- device archived. Rows are kept (history references them), never deleted.
ALTER TABLE tenant.device DROP CONSTRAINT device_status_check;
ALTER TABLE tenant.device
    ADD CONSTRAINT device_status_check
    CHECK (status IN ('active', 'pending_review', 'flagged', 'rejected', 'merged', 'archived'));
ALTER TABLE tenant.device ADD COLUMN merged_into uuid REFERENCES tenant.device (id);
ALTER TABLE tenant.device
    ADD CONSTRAINT device_merged_into_check
    CHECK ((status = 'merged') = (merged_into IS NOT NULL));
