-- A new agent release goes to a few PCs first, then to more, then to all.
-- Releases stored before this have no row here and stay offered to every agent.
CREATE TABLE msp.agent_rollout (
    release_seq      bigint PRIMARY KEY,
    -- Index into rmm_db::rollout::STAGES.
    stage            smallint NOT NULL DEFAULT 0 CHECK (stage BETWEEN 0 AND 2),
    stage_started_at timestamptz NOT NULL DEFAULT now(),
    -- Set while paused. A pause only stops new installs.
    paused_reason    text
);
GRANT SELECT, INSERT, UPDATE ON msp.agent_rollout TO rmm_api;

-- Which agents were offered a release, and what they ran then.
CREATE TABLE tenant.agent_offer (
    release_seq  bigint NOT NULL REFERENCES msp.agent_rollout (release_seq),
    agent_id     uuid NOT NULL REFERENCES tenant.agent (id) ON DELETE CASCADE,
    client_id    uuid NOT NULL REFERENCES tenant.client (id),
    from_version text NOT NULL,
    offered_at   timestamptz NOT NULL DEFAULT now(),
    -- An admin continued the rollout although this agent did not update.
    dismissed    boolean NOT NULL DEFAULT false,
    PRIMARY KEY (release_seq, agent_id)
);
ALTER TABLE tenant.agent_offer ENABLE ROW LEVEL SECURITY;
ALTER TABLE tenant.agent_offer FORCE ROW LEVEL SECURITY;
CREATE POLICY agent_offer_scope ON tenant.agent_offer
    USING (client_id = ANY (rmm.scope()) OR (rmm.is_service() AND pg_has_role(current_user, 'rmm_service', 'MEMBER')))
    WITH CHECK (client_id = ANY (rmm.scope()) OR (rmm.is_service() AND pg_has_role(current_user, 'rmm_service', 'MEMBER')));
GRANT SELECT, INSERT, UPDATE ON tenant.agent_offer TO rmm_api;
