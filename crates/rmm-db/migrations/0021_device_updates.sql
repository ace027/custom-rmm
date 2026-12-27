-- Missing updates per device, as last scanned by the agent. Each source
-- (Windows Update, winget) is scanned on its own and replaces its own rows.

CREATE TABLE tenant.device_update_scan (
    device_id        uuid NOT NULL REFERENCES tenant.device (id),
    source           text NOT NULL CHECK (source IN ('windows', 'winget')),
    client_id        uuid NOT NULL REFERENCES tenant.client (id),
    -- The last scan of any outcome, and the last one that worked. The rows in
    -- device_update are those of the last one that worked.
    attempted_at     timestamptz NOT NULL,
    scanned_at       timestamptz,
    error            text,
    restart_required boolean NOT NULL DEFAULT false,
    truncated        boolean NOT NULL DEFAULT false,
    -- Changes only when the set of missing updates or restart_required does.
    content_hash     bytea,
    PRIMARY KEY (device_id, source)
);
CREATE INDEX device_update_scan_client_idx ON tenant.device_update_scan (client_id);

CREATE TABLE tenant.device_update (
    device_id         uuid NOT NULL REFERENCES tenant.device (id),
    source            text NOT NULL CHECK (source IN ('windows', 'winget')),
    update_key        text NOT NULL,
    client_id         uuid NOT NULL REFERENCES tenant.client (id),
    title             text NOT NULL,
    kb                text[] NOT NULL DEFAULT '{}',
    classification    text NOT NULL,
    severity          text,
    installed_version text,
    available_version text,
    size_bytes        bigint,
    released_at       timestamptz,
    first_seen_at     timestamptz NOT NULL,
    PRIMARY KEY (device_id, source, update_key)
);
CREATE INDEX device_update_client_idx ON tenant.device_update (client_id, source, update_key);

ALTER TABLE tenant.device_update_scan ENABLE ROW LEVEL SECURITY;
ALTER TABLE tenant.device_update_scan FORCE ROW LEVEL SECURITY;
CREATE POLICY device_update_scan_scope ON tenant.device_update_scan
    USING (client_id = ANY (rmm.scope()) OR (rmm.is_service() AND pg_has_role(current_user, 'rmm_service', 'MEMBER')))
    WITH CHECK (client_id = ANY (rmm.scope()) OR (rmm.is_service() AND pg_has_role(current_user, 'rmm_service', 'MEMBER')));

ALTER TABLE tenant.device_update ENABLE ROW LEVEL SECURITY;
ALTER TABLE tenant.device_update FORCE ROW LEVEL SECURITY;
CREATE POLICY device_update_scope ON tenant.device_update
    USING (client_id = ANY (rmm.scope()) OR (rmm.is_service() AND pg_has_role(current_user, 'rmm_service', 'MEMBER')))
    WITH CHECK (client_id = ANY (rmm.scope()) OR (rmm.is_service() AND pg_has_role(current_user, 'rmm_service', 'MEMBER')));

GRANT SELECT ON tenant.device_update_scan, tenant.device_update TO rmm_api;
GRANT SELECT, INSERT, UPDATE ON tenant.device_update_scan TO rmm_ingest;
GRANT SELECT, INSERT, UPDATE, DELETE ON tenant.device_update TO rmm_ingest;

-- device.updates_changed: the missing updates or the pending restart changed.
CREATE FUNCTION tenant.outbox_device_update_scan() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, tenant
    AS $$ BEGIN
        IF TG_OP = 'INSERT' THEN
            IF NEW.content_hash IS NULL THEN
                RETURN NULL;
            END IF;
        ELSIF NEW.content_hash IS NOT DISTINCT FROM OLD.content_hash THEN
            RETURN NULL;
        END IF;
        INSERT INTO tenant.webhook_outbox (client_id, event_type, resource_type, resource_id)
        VALUES (NEW.client_id, 'device.updates_changed', 'device', NEW.device_id::text);
        RETURN NULL;
    END $$;
REVOKE ALL ON FUNCTION tenant.outbox_device_update_scan() FROM PUBLIC;
CREATE TRIGGER outbox_device_update_scan AFTER INSERT OR UPDATE ON tenant.device_update_scan
    FOR EACH ROW EXECUTE FUNCTION tenant.outbox_device_update_scan();
