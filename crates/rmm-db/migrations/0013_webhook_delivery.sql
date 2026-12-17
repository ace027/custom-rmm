-- Webhook delivery: commit-safe fan-out cursor, per-subscription deliveries
-- and the notify role. tenant.webhook_outbox.xid is the id of the writing
-- transaction; the notifier only reads rows below the oldest open transaction,
-- so a late commit can never land behind its cursor. Existing rows are
-- backfilled with the migration's own xid, and the cursor starts at 0 so they
-- are delivered once.

ALTER TABLE tenant.webhook_outbox
    ADD COLUMN xid xid8 NOT NULL DEFAULT pg_current_xact_id();
CREATE INDEX webhook_outbox_xid_idx ON tenant.webhook_outbox (xid, id);

CREATE TABLE msp.notify_cursor (
    id        boolean PRIMARY KEY DEFAULT true CHECK (id),
    xid       xid8   NOT NULL,
    outbox_id bigint NOT NULL
);
INSERT INTO msp.notify_cursor (xid, outbox_id) VALUES ('0'::xid8, 0);

CREATE TABLE msp.webhook_delivery (
    id              bigserial PRIMARY KEY,
    subscription_id uuid NOT NULL REFERENCES msp.webhook_subscription (id),
    outbox_id       bigint NOT NULL,
    event_id        uuid NOT NULL,
    client_id       uuid NOT NULL,
    event_type      text NOT NULL,
    resource_type   text NOT NULL,
    resource_id     text NOT NULL,
    status          text NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'delivered', 'dead')),
    attempts        int NOT NULL DEFAULT 0,
    next_attempt_at timestamptz NOT NULL DEFAULT now(),
    lease_until     timestamptz,
    last_status     int,
    last_error      text,
    created_at      timestamptz NOT NULL DEFAULT now(),
    delivered_at    timestamptz,
    UNIQUE (subscription_id, outbox_id)
);
CREATE INDEX webhook_delivery_due_idx ON msp.webhook_delivery (status, next_attempt_at);
CREATE INDEX webhook_delivery_resource_idx
    ON msp.webhook_delivery (subscription_id, resource_type, resource_id, outbox_id);

DO $$
BEGIN
    BEGIN
        CREATE ROLE rmm_notify NOLOGIN NOSUPERUSER NOBYPASSRLS;
    EXCEPTION WHEN duplicate_object OR unique_violation THEN NULL;
    END;
END
$$;

-- Service-scope bypass on the outbox needs membership in rmm_service.
GRANT rmm_service TO rmm_notify;

GRANT USAGE ON SCHEMA rmm, tenant, msp TO rmm_notify;
GRANT SELECT ON msp.webhook_subscription, tenant.webhook_outbox TO rmm_notify;
GRANT SELECT, INSERT, UPDATE ON msp.webhook_delivery, msp.notify_cursor TO rmm_notify;
GRANT USAGE ON SEQUENCE msp.webhook_delivery_id_seq TO rmm_notify;

-- Dead-letter listing and replay through the API.
GRANT SELECT, UPDATE ON msp.webhook_delivery TO rmm_api;
