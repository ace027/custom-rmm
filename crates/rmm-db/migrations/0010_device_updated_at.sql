-- Device change tracking: updated_at moves on every UPDATE; the index serves
-- keyset paging over (updated_at, id).

ALTER TABLE tenant.device ADD COLUMN updated_at timestamptz;
UPDATE tenant.device SET updated_at = coalesce(inventory_at, created_at);
ALTER TABLE tenant.device
    ALTER COLUMN updated_at SET NOT NULL,
    ALTER COLUMN updated_at SET DEFAULT now();

CREATE FUNCTION tenant.device_touch() RETURNS trigger
    LANGUAGE plpgsql
    AS $$ BEGIN NEW.updated_at = now(); RETURN NEW; END $$;

CREATE TRIGGER device_touch
    BEFORE UPDATE ON tenant.device
    FOR EACH ROW EXECUTE FUNCTION tenant.device_touch();

CREATE INDEX device_updated_idx ON tenant.device (updated_at, id);
