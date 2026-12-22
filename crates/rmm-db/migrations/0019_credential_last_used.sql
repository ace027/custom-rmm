-- When a hardware key last opened a shell (a verified assertion).
ALTER TABLE msp.webauthn_credential ADD COLUMN last_used_at timestamptz;
GRANT UPDATE (last_used_at) ON msp.webauthn_credential TO rmm_api;
