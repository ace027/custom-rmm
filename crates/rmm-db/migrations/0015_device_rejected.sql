-- Terminal device status for a rejected pending/flagged device.
ALTER TABLE tenant.device DROP CONSTRAINT device_status_check;
ALTER TABLE tenant.device
    ADD CONSTRAINT device_status_check
    CHECK (status IN ('active', 'pending_review', 'flagged', 'rejected'));
