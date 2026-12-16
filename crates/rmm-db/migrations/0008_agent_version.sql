-- Agent version tracking: when the agent last reported its version. The
-- version itself is the existing tenant.agent.version, now kept current by ingest.

ALTER TABLE tenant.agent
    ADD COLUMN version_reported_at timestamptz;

GRANT UPDATE (version, version_reported_at) ON tenant.agent TO rmm_ingest;
