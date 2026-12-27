-- Which missing updates may be installed at a client, and when. A client
-- starts with no schedule and no decisions, and nothing installs then.

-- The maintenance schedule of a client (site_id null), or of one site, which
-- then replaces the client's schedule for its devices.
CREATE TABLE tenant.patch_policy (
    id                   uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    client_id            uuid NOT NULL REFERENCES tenant.client (id),
    site_id              uuid REFERENCES tenant.site (id),
    enabled              boolean NOT NULL DEFAULT false,
    -- ISO weekdays, 1 is Monday. The day is the one the window starts on.
    days                 smallint[] NOT NULL
        CHECK (cardinality(days) BETWEEN 1 AND 7 AND days <@ '{1,2,3,4,5,6,7}'::smallint[]),
    start_time           time NOT NULL,
    duration_minutes     integer NOT NULL CHECK (duration_minutes BETWEEN 30 AND 720),
    timezone             text NOT NULL,
    restart              text NOT NULL DEFAULT 'never' CHECK (restart IN ('never', 'if_needed')),
    -- Approval by rule; empty lists approve nothing.
    auto_classifications text[] NOT NULL DEFAULT '{}',
    auto_after_days      integer NOT NULL DEFAULT 7 CHECK (auto_after_days BETWEEN 0 AND 90),
    auto_apps            text[] NOT NULL DEFAULT '{}',
    updated_by           text NOT NULL,
    updated_at           timestamptz NOT NULL DEFAULT now(),
    UNIQUE NULLS NOT DISTINCT (client_id, site_id)
);

-- What a person decided about one update at one client.
CREATE TABLE tenant.patch_decision (
    client_id   uuid NOT NULL REFERENCES tenant.client (id),
    source      text NOT NULL CHECK (source IN ('windows', 'winget')),
    update_key  text NOT NULL,
    decision    text NOT NULL CHECK (decision IN ('approved', 'declined', 'deferred')),
    -- A deferred update counts as undecided again after this time.
    defer_until timestamptz,
    title       text NOT NULL,
    note        text,
    decided_by  text NOT NULL,
    decided_at  timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (client_id, source, update_key),
    CHECK ((decision = 'deferred') = (defer_until IS NOT NULL))
);

ALTER TABLE tenant.patch_policy ENABLE ROW LEVEL SECURITY;
ALTER TABLE tenant.patch_policy FORCE ROW LEVEL SECURITY;
CREATE POLICY patch_policy_scope ON tenant.patch_policy
    USING (client_id = ANY (rmm.scope()) OR (rmm.is_service() AND pg_has_role(current_user, 'rmm_service', 'MEMBER')))
    WITH CHECK (client_id = ANY (rmm.scope()) OR (rmm.is_service() AND pg_has_role(current_user, 'rmm_service', 'MEMBER')));

ALTER TABLE tenant.patch_decision ENABLE ROW LEVEL SECURITY;
ALTER TABLE tenant.patch_decision FORCE ROW LEVEL SECURITY;
CREATE POLICY patch_decision_scope ON tenant.patch_decision
    USING (client_id = ANY (rmm.scope()) OR (rmm.is_service() AND pg_has_role(current_user, 'rmm_service', 'MEMBER')))
    WITH CHECK (client_id = ANY (rmm.scope()) OR (rmm.is_service() AND pg_has_role(current_user, 'rmm_service', 'MEMBER')));

GRANT SELECT, INSERT, UPDATE, DELETE ON tenant.patch_policy, tenant.patch_decision TO rmm_api;

-- The maintenance window that is open at p_at, or else the next one. When the
-- clocks change during a window, it ends at whichever comes first: its full
-- length, or the usual end on the local clock. A window that would start in
-- the skipped hour can have no length left and does not happen, which is why
-- two weeks are searched.
CREATE FUNCTION tenant.patch_window(
    p_days smallint[], p_start time, p_minutes integer, p_timezone text, p_at timestamptz
) RETURNS TABLE (starts_at timestamptz, ends_at timestamptz)
    LANGUAGE sql STABLE SET search_path = pg_catalog
    AS $$
        SELECT w.s, e.e
        FROM generate_series(-1, 15) AS n
        CROSS JOIN LATERAL (SELECT (p_at AT TIME ZONE p_timezone)::date + n AS day) d
        CROSS JOIN LATERAL (SELECT (d.day + p_start) AT TIME ZONE p_timezone AS s) w
        CROSS JOIN LATERAL (SELECT least(
            w.s + make_interval(mins => p_minutes),
            (d.day + p_start + make_interval(mins => p_minutes)) AT TIME ZONE p_timezone
        ) AS e) e
        WHERE extract(isodow FROM d.day)::smallint = ANY (p_days)
          AND e.e > w.s AND e.e > p_at
        ORDER BY w.s LIMIT 1
    $$;

-- Every missing update with whether it may be installed. This is the only
-- place that decides it. A person's decision wins over the rules, and the
-- rules of a schedule that is off approve nothing. A rule never approves an app
-- version by age, because a new version is a new key.
CREATE VIEW tenant.device_update_state WITH (security_invoker = true) AS
SELECT u.device_id, u.client_id, d.site_id, u.source, u.update_key,
       c.decision, c.defer_until, c.note, c.decided_by, c.decided_at,
       CASE
           WHEN c.decision IN ('approved', 'declined') THEN c.decision
           WHEN c.defer_until > now() THEN 'deferred'
           WHEN p.enabled AND u.source = 'windows'
                AND u.classification = ANY (p.auto_classifications)
                AND coalesce(u.released_at, u.first_seen_at)
                    <= now() - make_interval(days => p.auto_after_days)
               THEN 'approved_by_rule'
           WHEN p.enabled AND u.source = 'winget'
                AND lower(split_part(u.update_key, '@', 1)) = ANY (p.auto_apps)
               THEN 'approved_by_rule'
           ELSE 'pending'
       END AS state
FROM tenant.device_update u
JOIN tenant.device d ON d.id = u.device_id
LEFT JOIN tenant.patch_decision c
    ON c.client_id = u.client_id AND c.source = u.source AND c.update_key = u.update_key
LEFT JOIN LATERAL (
    SELECT * FROM tenant.patch_policy p
    WHERE p.client_id = u.client_id AND (p.site_id = d.site_id OR p.site_id IS NULL)
    ORDER BY p.site_id NULLS LAST LIMIT 1
) p ON true;
GRANT SELECT ON tenant.device_update_state TO rmm_api;
