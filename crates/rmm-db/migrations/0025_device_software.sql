-- Installed programs per device, as last read by the agent: one row per
-- device, replaced by each newer report.

CREATE TABLE tenant.device_software (
    device_id  uuid PRIMARY KEY REFERENCES tenant.device (id),
    client_id  uuid NOT NULL REFERENCES tenant.client (id),
    checked_at timestamptz NOT NULL,
    -- Array of rmm_proto::software::Program; null when it could not be read.
    programs   jsonb,
    -- Why it could not be read.
    error      text,
    -- Some programs are missing from the list.
    incomplete boolean NOT NULL,
    CHECK ((programs IS NULL) <> (error IS NULL))
);
CREATE INDEX device_software_client_idx ON tenant.device_software (client_id);

ALTER TABLE tenant.device_software ENABLE ROW LEVEL SECURITY;
ALTER TABLE tenant.device_software FORCE ROW LEVEL SECURITY;
CREATE POLICY device_software_scope ON tenant.device_software
    USING (client_id = ANY (rmm.scope()) OR (rmm.is_service() AND pg_has_role(current_user, 'rmm_service', 'MEMBER')))
    WITH CHECK (client_id = ANY (rmm.scope()) OR (rmm.is_service() AND pg_has_role(current_user, 'rmm_service', 'MEMBER')));

GRANT SELECT ON tenant.device_software TO rmm_api;
GRANT SELECT, INSERT, UPDATE ON tenant.device_software TO rmm_ingest;
