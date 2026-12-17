-- PSA-owned identifiers and optimistic versions for clients and sites.
-- Legacy rows keep NULL psa ids. Existing RLS policies (USING + WITH CHECK)
-- and the rmm_api SELECT/INSERT/UPDATE grants from 0002 already cover these
-- columns; there is deliberately no DELETE grant.

ALTER TABLE tenant.client
    ADD COLUMN psa_company_id text UNIQUE,
    ADD COLUMN version bigint NOT NULL DEFAULT 1,
    ADD COLUMN updated_at timestamptz NOT NULL DEFAULT now();

ALTER TABLE tenant.site
    ADD COLUMN psa_site_id text UNIQUE,
    ADD COLUMN version bigint NOT NULL DEFAULT 1,
    ADD COLUMN updated_at timestamptz NOT NULL DEFAULT now();
