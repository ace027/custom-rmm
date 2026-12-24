# Phase 7: Catalog read and on-behalf-of actions -- Context

## Phase Goal
Technicians in the PSA run signed catalog actions with their own authority via OBO tokens, audited by name

## Requirements Covered
- REQ-07: Catalog read API and on-behalf-of action runs: the PSA forwards the technician's OBO token; RMM checks role, client scope and catalog entry; audit records technician oid/name and via=<psa appid>; the Integration identity cannot run actions

## What Already Exists (from prior phases)
- auth.rs: private TokenClaims (has azp), CallerKind, verify_with_kind -> (Claims, CallerKind), allowlist set via Authenticator::with_integration_app_ids, markers Admin/Technician/Integration, RequireRole<R>
- caller.rs: Caller { claims, kind, scope } (only constructed in caller.rs); Admin -> Scope::Service("admin"), Technician -> assigned clients, App -> linked active clients
- actions.rs: PUT /api/v1/catalog (Admin) stores catalog-signed definitions in msp.action_definition(content_id, id, version, capability, envelope, uploaded_at, uploaded_by); issue_command(state, scope, actor, agent_id, req) validates the definition, checks client disabled (409), signs, records tenant.action_run(requested_by = actor) and writes an audit row via repo::insert_audit; POST /api/v1/agents/{agent_id}/actions = issue_action, RequireRole<Admin>, Scope::Service
- rmm-recipe Definition { id, version, title, capability, reversible, max_autonomy, min_agent_version, ... params }

## Key Design Decisions
- An OBO token is an ordinary v2 user token (scp present) for the RMM audience whose azp is the PSA app; no new token type. `via` = the token's azp when the caller is a User and azp is in the integration allowlist, else None.
- auth.rs gains `pub struct Verified { pub claims: Claims, pub kind: CallerKind, pub azp: String }` and `pub async fn verify_full(&self, token) -> Result<Verified, ApiError>`; verify_with_kind and verify delegate to it (signatures unchanged). Authenticator gains `pub fn is_integration_app(&self, azp: &str) -> bool`.
- Caller gains `pub via: Option<String>` computed in the extractor as above.
- Catalog read: GET /api/v1/catalog?id=<action id> (Caller: Admin, Technician, Integration). Items: content_id (hex), id, version, title, capability, reversible, min_agent_version, params (the definition's parameter schema as JSON), uploaded_at. Never the envelope, signatures, payload bytes or uploaded_by. Ordered id asc, version desc; at most 500 rows; no pagination (catalog is small).
- POST /api/v1/agents/{agent_id}/actions now takes Caller: kind App -> 403 (Integration never runs actions); User without Admin or Technician role -> 403; issue_command runs under caller.scope, so an agent outside a technician's clients answers 404 (same as unknown). Existing Admin behaviour unchanged.
- Audit: action_run.requested_by = claims.actor() (oid). The audit row written by issue_command gets detail fields tech_oid (claims.identity()), tech_name (claims.name) and via (caller.via or null); issue_command takes a new `audit: &ActorInfo { oid, name, via }` (or equivalent) parameter; every existing caller of issue_command is updated.
- Lean: no migration, no new dependency.

## Plan Structure
- **Plan 07-01 (Wave 1)**: OBO identity (via) and catalog read -- Expose the token's azp as `via` on Caller for allowlisted PSA OBO tokens and add a read-only catalog listing that never returns signable material.
- **Plan 07-02 (Wave 2)**: On-behalf-of action runs with technician audit -- Let Technician and Admin user tokens (including PSA OBO tokens) run catalog actions within their client scope, refuse the Integration identity, and audit technician oid, name and via.
