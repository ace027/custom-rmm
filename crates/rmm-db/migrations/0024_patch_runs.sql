-- Installing approved updates: one run per device and maintenance window.

-- App updates through winget are a separate choice, off until someone turns
-- it on for the client or site: Microsoft does not support winget under the
-- account the agent runs as.
ALTER TABLE tenant.patch_policy ADD COLUMN winget_enabled boolean NOT NULL DEFAULT false;

-- A schedule installs nothing until an admin confirms it on a server that can
-- install. Schedules saved before that was possible start unconfirmed.
ALTER TABLE tenant.patch_policy
    ADD COLUMN install_confirmed_at timestamptz,
    ADD COLUMN install_confirmed_by text,
    ADD CONSTRAINT patch_policy_confirmed_check CHECK (
        (install_confirmed_at IS NULL) = (install_confirmed_by IS NULL)
        AND (enabled OR install_confirmed_at IS NULL));

-- When a device was last asked for its app updates. Agents never look for
-- them unasked.
CREATE TABLE tenant.winget_scan_request (
    device_id    uuid PRIMARY KEY REFERENCES tenant.device (id),
    client_id    uuid NOT NULL REFERENCES tenant.client (id),
    requested_at timestamptz NOT NULL DEFAULT now()
);
ALTER TABLE tenant.winget_scan_request ENABLE ROW LEVEL SECURITY;
ALTER TABLE tenant.winget_scan_request FORCE ROW LEVEL SECURITY;
CREATE POLICY winget_scan_request_scope ON tenant.winget_scan_request
    USING (client_id = ANY (rmm.scope()) OR (rmm.is_service() AND pg_has_role(current_user, 'rmm_service', 'MEMBER')))
    WITH CHECK (client_id = ANY (rmm.scope()) OR (rmm.is_service() AND pg_has_role(current_user, 'rmm_service', 'MEMBER')));
GRANT SELECT, INSERT, UPDATE ON tenant.winget_scan_request TO rmm_api;

CREATE TABLE tenant.patch_run (
    id               uuid PRIMARY KEY,
    client_id        uuid NOT NULL REFERENCES tenant.client (id),
    device_id        uuid NOT NULL REFERENCES tenant.device (id),
    agent_id         uuid NOT NULL REFERENCES tenant.agent (id),
    -- The action run that starts the installation; it only says that it began.
    cmd_id           uuid REFERENCES tenant.action_run (cmd_id),
    -- expired: the agent never started it.
    status           text NOT NULL DEFAULT 'queued'
        CHECK (status IN ('queued', 'running', 'succeeded', 'partial', 'failed', 'expired')),
    window_starts_at timestamptz NOT NULL,
    window_ends_at   timestamptz NOT NULL,
    restart_allowed  boolean NOT NULL,
    -- What the agent said about restarting: none, pending or restarting.
    restart          text CHECK (restart IN ('none', 'pending', 'restarting')),
    error            text,
    created_at       timestamptz NOT NULL DEFAULT now(),
    finished_at      timestamptz,
    -- When the agent's report arrived. A late one still counts.
    reported_at      timestamptz
);
-- The database refuses a second run while one is under way.
CREATE UNIQUE INDEX patch_run_active_idx ON tenant.patch_run (device_id)
    WHERE status IN ('queued', 'running');
CREATE INDEX patch_run_device_idx ON tenant.patch_run (device_id, window_starts_at);
CREATE INDEX patch_run_client_idx ON tenant.patch_run (client_id, created_at DESC, id DESC);

CREATE TABLE tenant.patch_run_update (
    run_id     uuid NOT NULL REFERENCES tenant.patch_run (id),
    source     text NOT NULL CHECK (source IN ('windows', 'winget')),
    update_key text NOT NULL,
    client_id  uuid NOT NULL REFERENCES tenant.client (id),
    title      text NOT NULL,
    -- Null until reported.
    outcome    text CHECK (outcome IN ('installed', 'failed', 'skipped', 'not_needed')),
    error      text,
    PRIMARY KEY (run_id, source, update_key)
);

ALTER TABLE tenant.patch_run ENABLE ROW LEVEL SECURITY;
ALTER TABLE tenant.patch_run FORCE ROW LEVEL SECURITY;
CREATE POLICY patch_run_scope ON tenant.patch_run
    USING (client_id = ANY (rmm.scope()) OR (rmm.is_service() AND pg_has_role(current_user, 'rmm_service', 'MEMBER')))
    WITH CHECK (client_id = ANY (rmm.scope()) OR (rmm.is_service() AND pg_has_role(current_user, 'rmm_service', 'MEMBER')));

ALTER TABLE tenant.patch_run_update ENABLE ROW LEVEL SECURITY;
ALTER TABLE tenant.patch_run_update FORCE ROW LEVEL SECURITY;
CREATE POLICY patch_run_update_scope ON tenant.patch_run_update
    USING (client_id = ANY (rmm.scope()) OR (rmm.is_service() AND pg_has_role(current_user, 'rmm_service', 'MEMBER')))
    WITH CHECK (client_id = ANY (rmm.scope()) OR (rmm.is_service() AND pg_has_role(current_user, 'rmm_service', 'MEMBER')));

GRANT SELECT, INSERT ON tenant.patch_run, tenant.patch_run_update TO rmm_api;
GRANT UPDATE (cmd_id, status, error, finished_at) ON tenant.patch_run TO rmm_api;
GRANT SELECT ON tenant.patch_run, tenant.patch_run_update TO rmm_ingest;
GRANT UPDATE (status, restart, error, finished_at, reported_at) ON tenant.patch_run TO rmm_ingest;
GRANT UPDATE (outcome, error) ON tenant.patch_run_update TO rmm_ingest;

ALTER TABLE tenant.webhook_outbox DROP CONSTRAINT webhook_outbox_resource_type_check;
ALTER TABLE tenant.webhook_outbox ADD CONSTRAINT webhook_outbox_resource_type_check
    CHECK (resource_type IN ('device', 'action_run', 'enrollment_token', 'client', 'patch_run'));

-- patch_run.finished: an installation ended, well or not.
CREATE FUNCTION tenant.outbox_patch_run() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, tenant
    AS $$ BEGIN
        IF NEW.status IS DISTINCT FROM OLD.status
           AND NEW.status IN ('succeeded', 'partial', 'failed') THEN
            INSERT INTO tenant.webhook_outbox (client_id, event_type, resource_type, resource_id)
            VALUES (NEW.client_id, 'patch_run.finished', 'patch_run', NEW.id::text);
        END IF;
        RETURN NULL;
    END $$;
REVOKE ALL ON FUNCTION tenant.outbox_patch_run() FROM PUBLIC;
CREATE TRIGGER outbox_patch_run AFTER UPDATE ON tenant.patch_run
    FOR EACH ROW EXECUTE FUNCTION tenant.outbox_patch_run();
