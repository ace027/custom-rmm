-- Offline tracking, ticket.requested events and audit reads.

ALTER TABLE tenant.device ADD COLUMN offline_since timestamptz;
GRANT UPDATE (offline_since) ON tenant.device TO rmm_ingest;

GRANT SELECT ON msp.audit_event TO rmm_api;
CREATE INDEX audit_event_client_id_idx ON msp.audit_event (client_id, id DESC);

-- offline_since is deliberately absent from the device.updated condition.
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
                VALUES (NEW.client_id, 'device.offline', 'device', NEW.id::text),
                       (NEW.client_id, 'ticket.requested', 'device', NEW.id::text);
            END IF;
        END IF;
        RETURN NULL;
    END $$;

CREATE OR REPLACE FUNCTION tenant.outbox_action_run() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, tenant
    AS $$ BEGIN
        IF TG_OP = 'INSERT' THEN
            INSERT INTO tenant.webhook_outbox (client_id, event_type, resource_type, resource_id)
            VALUES (NEW.client_id, 'action_run.queued', 'action_run', NEW.cmd_id::text);
        ELSIF NEW.status <> 'queued' AND NEW.status IS DISTINCT FROM OLD.status THEN
            INSERT INTO tenant.webhook_outbox (client_id, event_type, resource_type, resource_id)
            VALUES (NEW.client_id, 'action_run.finished', 'action_run', NEW.cmd_id::text);
            IF NEW.status IN ('failed', 'rolled_back') THEN
                INSERT INTO tenant.webhook_outbox (client_id, event_type, resource_type, resource_id)
                VALUES (NEW.client_id, 'ticket.requested', 'action_run', NEW.cmd_id::text);
            END IF;
        END IF;
        RETURN NULL;
    END $$;
