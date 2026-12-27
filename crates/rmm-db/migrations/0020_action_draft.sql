-- Unsigned catalog action drafts written by admins. Like msp.action_definition
-- they belong to no client and carry no row level security; only rmm_api is
-- granted access. Nothing here can run: agents accept only definitions signed
-- offline, which are stored in msp.action_definition.
CREATE TABLE msp.action_draft (
    id            uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    -- The draft's action id; empty until the author has typed one.
    action_id     text NOT NULL,
    state         text NOT NULL DEFAULT 'draft'
        CHECK (state IN ('draft', 'submitted', 'published')),
    revision      int NOT NULL DEFAULT 1,
    definition    jsonb NOT NULL,
    -- Frozen on submit: the version, the exact bytes to sign and their hash.
    version       int CHECK (version > 0),
    payload       bytea,
    content_id    bytea CHECK (octet_length(content_id) = 32),
    author        text NOT NULL,
    updated_by    text NOT NULL,
    reject_reason text,
    created_at    timestamptz NOT NULL DEFAULT now(),
    updated_at    timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT action_draft_frozen_check CHECK (
        (state = 'draft' AND num_nonnulls(version, payload, content_id) = 0)
        OR (state <> 'draft' AND num_nonnulls(version, payload, content_id) = 3)
    )
);
-- One submitted draft per action, so two drafts never get the same version.
CREATE UNIQUE INDEX action_draft_submitted_idx ON msp.action_draft (action_id)
    WHERE state = 'submitted';
GRANT SELECT, INSERT, UPDATE, DELETE ON msp.action_draft TO rmm_api;
