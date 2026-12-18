# Phase 1: Token classification and PSA app allowlist -- Context

## Phase Goal
Every bearer token is classified as app-only or user, pinned to the tenant and v2, and the PSA app is admitted only by allowlisted app id with the RMM.Integration role

## Requirements Covered
- REQ-01: Entra token classification: app-only vs user tokens (idtyp/scp), tenant (tid) and v2 pinning, a server-side allowlist of PSA app ids (azp/appid), and an RMM.Integration role accepted only on app tokens; Admin and Technician only on user tokens

## What Already Exists (from prior phases)
- crates/rmm-api/src/auth.rs: Authenticator (Entra OIDC discovery + JWKS, RS256, aud/iss/exp/nbf validation, dev issuer `rmm-dev` behind RMM_AUTH_ALLOW_DEV), Claims {sub,oid,name,roles}, `impl FromRequestParts<AppState> for Claims`, RoleName/Admin/RequireRole<R> extractor
- crates/rmm-api/tests/auth.rs: mock discovery/JWKS server, sign_rs256 helper, claims() helper, extractor 401/403 test via lazy_state
- Other rmm-api tests (technicians, shell, enroll, artifacts, ...) mint dev-issuer tokens with only iss/aud/exp/sub/oid/name/roles and must keep passing unchanged

## Key Design Decisions
- Claims gains serde-default fields: tid, ver, scp (String), idtyp (Option<String>), azp, appid; plus a non-serialized classification `kind: CallerKind` (enum User | App) set by verify.
- Entra classification (fail closed): ver must equal "2.0" (v1 tokens rejected 401); tid must equal the configured tenant id, and an Authenticator with no tenant id rejects every Entra token; App = scp empty AND idtyp is absent or "app" AND oid == sub; User = scp non-empty AND idtyp is absent or "user"; anything else (e.g. scp present with idtyp=app, or no scp and oid != sub) is ambiguous and rejected 401. Missing sub/tid/ver/azp-for-app -> 401.
- App tokens are admitted only when azp is in the server-side allowlist AND roles contains RMM.Integration; otherwise 401 at verify. appid is ignored because v1 tokens are rejected.
- Allowlist config: AuthConfig.integration_app_ids: Vec<String>; from_env reads RMM_INTEGRATION_APP_IDS (comma-separated, trimmed, empties dropped); empty list = no app tokens admitted. Documented in deploy/.env.production.example.
- Dev-issuer tokens (dev only) skip tid/ver checks; kind = App when idtyp == "app" (then same allowlist + RMM.Integration rule), else User. Keeps every existing test helper valid.
- Routes: the plain `Claims` extractor and RequireRole<R> for user roles (Admin, and Technician in phase 2) reject App callers with 403; a new marker `Integration` (ROLE_INTEGRATION = "RMM.Integration") with extractor `RequireRole<Integration>` accepts only App callers (User -> 403). RoleName gets an associated const for the required CallerKind.
- No new Integration HTTP routes in this phase; route-level behaviour is proven with a test router.
- Lean: no new dependencies; no changes outside auth.rs, its tests and the env example.

## Plan Structure
- **Plan 01-01 (Wave 1)**: Token classification, tenant/v2 pinning and PSA app allowlist -- Classify every verified token as User or App in Authenticator::verify, pin tenant and v2, admit app tokens only from allowlisted app ids with RMM.Integration, and make the extractors enforce the caller kind.
- **Plan 01-02 (Wave 2)**: Classification integration tests through routes -- Prove the success criteria end to end with Entra-signed tokens from the mock JWKS server against a test router that mounts an Admin route, a plain-Claims route and an Integration route.
