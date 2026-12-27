-- Security settings per device, as last read by the agent: one row per device,
-- replaced by each newer report.

CREATE TABLE tenant.device_security (
    device_id  uuid PRIMARY KEY REFERENCES tenant.device (id),
    client_id  uuid NOT NULL REFERENCES tenant.client (id),
    checked_at timestamptz NOT NULL,
    -- rmm_proto::security::SecurityChecks: per setting a value or an error.
    checks     jsonb NOT NULL
);
CREATE INDEX device_security_client_idx ON tenant.device_security (client_id);

ALTER TABLE tenant.device_security ENABLE ROW LEVEL SECURITY;
ALTER TABLE tenant.device_security FORCE ROW LEVEL SECURITY;
CREATE POLICY device_security_scope ON tenant.device_security
    USING (client_id = ANY (rmm.scope()) OR (rmm.is_service() AND pg_has_role(current_user, 'rmm_service', 'MEMBER')))
    WITH CHECK (client_id = ANY (rmm.scope()) OR (rmm.is_service() AND pg_has_role(current_user, 'rmm_service', 'MEMBER')));

GRANT SELECT ON tenant.device_security TO rmm_api;
GRANT SELECT, INSERT, UPDATE ON tenant.device_security TO rmm_ingest;
