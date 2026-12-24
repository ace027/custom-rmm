-- Which account a shell runs as: the agent's own (system) or the console user.
ALTER TABLE tenant.shell_session
    ADD COLUMN run_as text NOT NULL DEFAULT 'system' CHECK (run_as IN ('system', 'user'));

-- The ShellOpen command that opened the session, so the agent's refusal
-- result (which names only the command) can be tied back to the session.
ALTER TABLE tenant.shell_session
    ADD COLUMN open_cmd_id bytea CHECK (open_cmd_id IS NULL OR octet_length(open_cmd_id) = 16);
CREATE INDEX shell_session_open_cmd_idx ON tenant.shell_session (open_cmd_id)
    WHERE open_cmd_id IS NOT NULL;
GRANT UPDATE (open_cmd_id) ON tenant.shell_session TO rmm_api;
-- Ingest records an agent's refusal on the session; it reads only the keys it matches on.
GRANT SELECT (grant_id, agent_id, status, open_cmd_id) ON tenant.shell_session TO rmm_ingest;
GRANT UPDATE (status, closed_at, close_reason) ON tenant.shell_session TO rmm_ingest;
