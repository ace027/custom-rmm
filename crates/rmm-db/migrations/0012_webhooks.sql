-- Webhook subscriptions and the client-scoped outbox. Outbox rows are written
-- by AFTER triggers on the source tables, so they commit or roll back with the
-- source change regardless of which role or process wrote it.

CREATE TABLE msp.webhook_subscription (
    id              uuid PRIMARY KEY,
    url             text NOT NULL CHECK (char_length(url) <= 2048),
    event_types     text[] NOT NULL CHECK (cardinality(event_types) > 0),
    client_ids      uuid[],
    status          text NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'deleted')),
    secret_ct       bytea NOT NULL,
    secret_nonce    bytea NOT NULL,
    prev_secret_ct    bytea,
    prev_secret_nonce bytea,
    prev_expires_at timestamptz,
    created_at      timestamptz NOT NULL DEFAULT now(),
    created_by      text NOT NULL,
    updated_at      timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE tenant.webhook_outbox (
    id            bigserial PRIMARY KEY,
    event_id      uuid NOT NULL DEFAULT gen_random_uuid() UNIQUE,
    client_id     uuid NOT NULL,
    event_type    text NOT NULL,
    resource_type text NOT NULL CHECK (resource_type IN ('device', 'action_run', 'enrollment_token', 'client')),
    resource_id   text NOT NULL,
    created_at    timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX webhook_outbox_client_idx ON tenant.webhook_outbox (client_id, id);
CREATE INDEX webhook_outbox_resource_idx ON tenant.webhook_outbox (resource_type, resource_id, id);

ALTER TABLE tenant.webhook_outbox ENABLE ROW LEVEL SECURITY;
ALTER TABLE tenant.webhook_outbox FORCE ROW LEVEL SECURITY;
CREATE POLICY webhook_outbox_read ON tenant.webhook_outbox FOR SELECT
    USING (client_id = ANY (rmm.scope()) OR (rmm.is_service() AND pg_has_role(current_user, 'rmm_service', 'MEMBER')));
-- Writers are the SECURITY DEFINER triggers below; no API role holds INSERT.
CREATE POLICY webhook_outbox_write ON tenant.webhook_outbox FOR INSERT
    WITH CHECK (true);

GRANT SELECT ON tenant.webhook_outbox TO rmm_api;
GRANT SELECT, INSERT, UPDATE ON msp.webhook_subscription TO rmm_api;

CREATE FUNCTION tenant.outbox_device() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, tenant
    AS $$ BEGIN
        IF TG_OP = 'INSERT' THEN
            INSERT INTO tenant.webhook_outbox (client_id, event_type, resource_type, resource_id)
            VALUES (NEW.client_id, 'device.created', 'device', NEW.id::text);
        ELSIF NEW.status IS DISTINCT FROM OLD.status
           OR NEW.hostname IS DISTINCT FROM OLD.hostname
           OR NEW.site_id IS DISTINCT FROM OLD.site_id
           OR NEW.inventory_hash IS DISTINCT FROM OLD.inventory_hash THEN
            INSERT INTO tenant.webhook_outbox (client_id, event_type, resource_type, resource_id)
            VALUES (NEW.client_id, 'device.updated', 'device', NEW.id::text);
        END IF;
        RETURN NULL;
    END $$;

CREATE FUNCTION tenant.outbox_action_run() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, tenant
    AS $$ BEGIN
        IF TG_OP = 'INSERT' THEN
            INSERT INTO tenant.webhook_outbox (client_id, event_type, resource_type, resource_id)
            VALUES (NEW.client_id, 'action_run.queued', 'action_run', NEW.cmd_id::text);
        ELSIF NEW.status <> 'queued' AND NEW.status IS DISTINCT FROM OLD.status THEN
            INSERT INTO tenant.webhook_outbox (client_id, event_type, resource_type, resource_id)
            VALUES (NEW.client_id, 'action_run.finished', 'action_run', NEW.cmd_id::text);
        END IF;
        RETURN NULL;
    END $$;

CREATE FUNCTION tenant.outbox_enrollment_token() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, tenant
    AS $$ BEGIN
        IF NEW.uses > OLD.uses THEN
            INSERT INTO tenant.webhook_outbox (client_id, event_type, resource_type, resource_id)
            VALUES (NEW.client_id, 'enrollment_token.used', 'enrollment_token', NEW.id::text);
        END IF;
        RETURN NULL;
    END $$;

CREATE FUNCTION tenant.outbox_client() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, tenant
    AS $$ BEGIN
        IF OLD.status = 'active' AND NEW.status = 'disabled' THEN
            INSERT INTO tenant.webhook_outbox (client_id, event_type, resource_type, resource_id)
            VALUES (NEW.id, 'client.offboarded', 'client', coalesce(NEW.psa_company_id, NEW.id::text));
        END IF;
        RETURN NULL;
    END $$;

REVOKE ALL ON FUNCTION tenant.outbox_device(), tenant.outbox_action_run(),
    tenant.outbox_enrollment_token(), tenant.outbox_client() FROM PUBLIC;

CREATE TRIGGER outbox_device AFTER INSERT OR UPDATE ON tenant.device
    FOR EACH ROW EXECUTE FUNCTION tenant.outbox_device();
CREATE TRIGGER outbox_action_run AFTER INSERT OR UPDATE ON tenant.action_run
    FOR EACH ROW EXECUTE FUNCTION tenant.outbox_action_run();
CREATE TRIGGER outbox_enrollment_token AFTER UPDATE ON tenant.enrollment_token
    FOR EACH ROW EXECUTE FUNCTION tenant.outbox_enrollment_token();
CREATE TRIGGER outbox_client AFTER UPDATE ON tenant.client
    FOR EACH ROW EXECUTE FUNCTION tenant.outbox_client();
