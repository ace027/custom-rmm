-- offline_since now follows the NATS connection within seconds, so it no longer
-- means five minutes of silence. The sweep sets offline_ticketed_at after that
-- time, and that column (not offline_since) requests the ticket: a reboot or a
-- short network drop opens none. Devices already offline have had theirs.
ALTER TABLE tenant.device ADD COLUMN offline_ticketed_at timestamptz;
UPDATE tenant.device SET offline_ticketed_at = offline_since WHERE offline_since IS NOT NULL;
GRANT UPDATE (offline_ticketed_at) ON tenant.device TO rmm_ingest;

-- device.online: emitted when offline_since is cleared. Body otherwise as in 0014.
CREATE OR REPLACE FUNCTION tenant.outbox_device() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, tenant
    AS $$ BEGIN
        IF TG_OP = 'INSERT' THEN
            INSERT INTO tenant.webhook_outbox (client_id, event_type, resource_type, resource_id)
            VALUES (NEW.client_id, 'device.created', 'device', NEW.id::text);
        ELSE
            IF NEW.status IS DISTINCT FROM OLD.status
               OR NEW.hostname IS DISTINCT FROM OLD.hostname
               OR NEW.site_id IS DISTINCT FROM OLD.site_id
               OR NEW.inventory_hash IS DISTINCT FROM OLD.inventory_hash THEN
                INSERT INTO tenant.webhook_outbox (client_id, event_type, resource_type, resource_id)
                VALUES (NEW.client_id, 'device.updated', 'device', NEW.id::text);
            END IF;
            IF OLD.offline_since IS NULL AND NEW.offline_since IS NOT NULL THEN
                INSERT INTO tenant.webhook_outbox (client_id, event_type, resource_type, resource_id)
                VALUES (NEW.client_id, 'device.offline', 'device', NEW.id::text);
            ELSIF OLD.offline_since IS NOT NULL AND NEW.offline_since IS NULL THEN
                INSERT INTO tenant.webhook_outbox (client_id, event_type, resource_type, resource_id)
                VALUES (NEW.client_id, 'device.online', 'device', NEW.id::text);
            END IF;
            IF OLD.offline_ticketed_at IS NULL AND NEW.offline_ticketed_at IS NOT NULL THEN
                INSERT INTO tenant.webhook_outbox (client_id, event_type, resource_type, resource_id)
                VALUES (NEW.client_id, 'ticket.requested', 'device', NEW.id::text);
            END IF;
        END IF;
        RETURN NULL;
    END $$;

-- action_run.updated: emitted on any change to status, stages, result_envelope or
-- finished_at. Body otherwise as in 0014.
CREATE OR REPLACE FUNCTION tenant.outbox_action_run() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, tenant
    AS $$ BEGIN
        IF TG_OP = 'INSERT' THEN
            INSERT INTO tenant.webhook_outbox (client_id, event_type, resource_type, resource_id)
            VALUES (NEW.client_id, 'action_run.queued', 'action_run', NEW.cmd_id::text);
        ELSE
            IF NEW.status IS DISTINCT FROM OLD.status
               OR NEW.stages IS DISTINCT FROM OLD.stages
               OR NEW.result_envelope IS DISTINCT FROM OLD.result_envelope
               OR NEW.finished_at IS DISTINCT FROM OLD.finished_at THEN
                INSERT INTO tenant.webhook_outbox (client_id, event_type, resource_type, resource_id)
                VALUES (NEW.client_id, 'action_run.updated', 'action_run', NEW.cmd_id::text);
            END IF;
            IF NEW.status <> 'queued' AND NEW.status IS DISTINCT FROM OLD.status THEN
                INSERT INTO tenant.webhook_outbox (client_id, event_type, resource_type, resource_id)
                VALUES (NEW.client_id, 'action_run.finished', 'action_run', NEW.cmd_id::text);
                IF NEW.status IN ('failed', 'rolled_back') THEN
                    INSERT INTO tenant.webhook_outbox (client_id, event_type, resource_type, resource_id)
                    VALUES (NEW.client_id, 'ticket.requested', 'action_run', NEW.cmd_id::text);
                END IF;
            END IF;
        END IF;
        RETURN NULL;
    END $$;
