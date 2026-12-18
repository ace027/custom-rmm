-- Commit-safe change sequence for device sync. change_xid is the id of the
-- transaction that last wrote the row. A reader that only returns rows with
-- change_xid < pg_snapshot_xmin(pg_current_snapshot()) sees a stable prefix:
-- every transaction with a smaller id has finished, so no row can later
-- commit behind a poller's (change_xid, id) cursor. Existing rows are
-- backfilled with the migration's own transaction id.

ALTER TABLE tenant.device
    ADD COLUMN change_xid xid8 NOT NULL DEFAULT pg_current_xact_id();

CREATE OR REPLACE FUNCTION tenant.device_touch() RETURNS trigger
    LANGUAGE plpgsql
    AS $$ BEGIN
        NEW.updated_at = now();
        NEW.change_xid = pg_current_xact_id();
        RETURN NEW;
    END $$;

CREATE INDEX device_change_idx ON tenant.device (change_xid, id);
