# Phase 2: Role enforcement and technician client scoping -- Context

## Phase Goal
RMM.Technician is enforced and technicians see only their assigned clients, using the same msp.technician_client table that feeds the signed technician list; shell is Technician/Admin only

## Requirements Covered
- REQ-02: RMM.Technician enforced; technicians scoped server-side to clients in msp.technician_client (Admin sees all; Integration gets an explicit client list, never the service bypass); shell grant/open restricted to Technician/Admin

## What Already Exists (from prior phases)
- Phase 1: auth.rs has CallerKind {User, App}, Authenticator::verify_with_kind, with_integration_app_ids, ROLE_INTEGRATION, RoleName { ROLE, KIND }, markers Admin (User) and Integration (App), RequireRole<R>; plain Claims extractor rejects App callers with 403
- rmm-db scope.rs: Scope::Clients(Vec<Uuid>) (empty sees nothing) and Scope::Service(&'static str) bypass; begin_scoped(pool, &scope, actor)
- shell.rs: issue_grant/open_session take &Claims; a private technician_clients(tx, tech) reads msp.technician_client; handlers at shell.rs ~304 and ~537 take `claims: Claims`
- tests/shell.rs mints dev tokens with token(sub, roles); several calls pass no roles (token(TECH, &[]))
- Every existing data route is RequireRole<Admin> with a Service scope; tenant.client(id, status 'active'|'disabled')
- DB tests: #[sqlx::test(migrations = "../rmm-db/migrations")] against the dev stack Postgres; DATABASE_URL built from deploy/.env RMM_PG_PASSWORD

## Key Design Decisions
- RoleName changes from `const ROLE: &str` to `const ROLES: &'static [&'static str]` (caller must hold any one) plus KIND. Admin = [RMM.Admin]/User, Integration = [RMM.Integration]/App, new Technician marker = [RMM.Technician, RMM.Admin]/User (Admin implies technician rights). New pub const ROLE_TECHNICIAN = "RMM.Technician".
- New module crates/rmm-api/src/caller.rs with `pub struct Caller { pub claims: Claims, pub kind: CallerKind, pub scope: Scope }` and `impl FromRequestParts<AppState> for Caller`: User+RMM.Admin -> Scope::Service("admin"); User+RMM.Technician -> Scope::Clients(assigned clients from msp.technician_client); App (already allowlisted+RMM.Integration by verify) -> Scope::Clients(ids of all tenant.client rows with status 'active'), never Service; anything else -> 403. Lookups run in a short Service-scoped transaction like shell.rs does today. Future PSA endpoints (phase 4+) take Caller.
- `pub async fn technician_clients(tx, tech)` moves to caller.rs and shell.rs uses it (single source of truth, same table that feeds the signed techlist).
- Shell grant and open handlers take RequireRole<Technician> instead of Claims: role-less and Integration tokens get 403. WebAuthn registration and other routes unchanged.
- Lean: no migration, no new dependency; existing Admin routes keep their Service scope.

## Plan Structure
- **Plan 02-01 (Wave 1)**: Technician role and scoped Caller extractor -- Add the Technician role marker with any-of role matching and a Caller extractor that resolves each caller to an RLS scope: Admin all, Technician assigned clients, Integration an explicit client list.
- **Plan 02-02 (Wave 2)**: Shell role gate and RLS-backed scoping tests -- Restrict shell grant/open to Technician/Admin, reuse caller::technician_clients in shell.rs, and prove technician scoping with database-backed tests.
