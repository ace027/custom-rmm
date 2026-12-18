# Phase 15: Security Review

**Verdict**: CAUTION
**Unresolved blockers for ship**: 0

## OWASP Top 10
- A01 Broken Access Control: PASS — get_action_run uses caller.scope (RLS; app scope = active PSA-linked clients, caller.rs:63-72); unknown and out-of-scope runs both 404 (actions.rs:632); PUT route RequireRole<Integration>; grants only to ids from active_clients_by_psa, 422 on any miss
- A02 Cryptographic Failures: N/A — no crypto change
- A03 Injection: PASS — all new queries parameterized (shell.rs:77-100, integration.rs)
- A04 Insecure Design: WARN — F1, F2, F3
- A05 Security Misconfiguration: PASS — e2e uses --noproxy, CA file, in-container dev tokens
- A06 Vulnerable Components: WARN — cargo-audit unavailable (tooling gap)
- A07 Auth Failures: PASS — app classification requires RMM.Integration; PSA app-only and OBO shapes pinned by tests
- A08 Integrity Failures: PASS
- A09 Logging & Monitoring: WARN — F1
- A10 SSRF: N/A

## STRIDE
| Boundary | Threat | Category | Attack Vector | Mitigation | Status |
|---|---|---|---|---|---|
| GET action-runs | Cross-client read | Information disclosure | Guess another client's cmd_id | RLS under caller.scope, 404 | MITIGATED |
| GET action-runs | Existence oracle | Information disclosure | 403 vs 404 | Same 404 for unknown and out-of-scope | MITIGATED |
| GET action-runs | Role-less app token | Elevation of privilege | Plain app token | Not classified App (401) | MITIGATED |
| PUT technician clients | User or OBO caller | Elevation of privilege | Admin OBO token | RequireRole<Integration> is app-only | MITIGATED |
| PUT technician clients | Grant to unlinked client | Elevation of privilege | Manual or unlinked company id | Lookup filtered to active linked clients, 422 on miss | MITIGATED |
| PUT technician clients | Technician row tampering | Tampering | Arbitrary tech_id rows or display_name overwrite | Length checks only | PARTIAL (F2) |
| PUT technician clients | Dispute of grants | Repudiation | Which clients were granted | Audit row in same transaction, counts only | PARTIAL (F1) |
| PUT technician clients | Concurrent PUTs | Tampering | Interleaved replace | Last writer wins, no lock | PARTIAL (F3) |
| Scope::Service | RLS bypass reuse | Elevation of privilege | Reusing service scope | Single reason, parameterized SQL | MITIGATED |
| 422 path | Partial write | Tampering | Bad id after lookup | Validation before writes; transaction dropped | MITIGATED |

## Attack Surface
- GET /api/v1/action-runs/{cmd_id}: now open to App callers (RMM.Integration), RLS-scoped to linked active clients
- PUT /api/v1/integration/technicians/{tech_id}/clients: app-only write; inputs tech_id (path), display_name, psa_company_ids; Scope::Service; writes msp.technician, msp.technician_client, audit
- Trust anchor: RMM.Integration role claim + allowlisted azp (OBO user tokens not azp-allowlisted: owner decision)

### Dependency Vulnerability Findings
_none_
- cargo-audit unavailable (verdict at most CAUTION)

### Secret Detection Findings
_none_

### Supply Chain Findings
_none_

## Findings
| ID | OWASP Cat | Severity | Finding | File(s) | Remediation | Status |
|----|-----------|----------|---------|---------|-------------|--------|
| SEC-001 | A9:Known Vulnerabilities | MEDIUM | cargo-audit not installed; Cargo.lock dependencies not audited | Cargo.lock | Install cargo-audit and re-run the security review. | OPEN |
| SEC-002 | A09:Logging | LOW | Scoping audit row records counts only: no company/client ids added or removed, client_id None, nothing logged for rejected 422 attempts | crates/rmm-api/src/integration.rs:476-483 | Add psa_company_ids and added/removed client ids to the audit detail JSON | OPEN |
| SEC-003 | A04:Insecure Design | LOW | tech_id only checked for length and whitespace; a compromised PSA app token can create phantom technician rows or rename real ones via display_name | crates/rmm-api/src/integration.rs:437-455 | Require the Entra oid (UUID) shape plus the dev-token form; audit display_name changes | OPEN |
| SEC-004 | A04:Insecure Design | LOW | Replace (delete+insert) takes no lock: concurrent PUTs for one technician interleave, and a client offboarded between lookup and insert could keep a stale grant | crates/rmm-db/src/shell.rs:82-100 | select ... for update on the msp.technician row and for share on the client rows | OPEN |
| SEC-005 | A01:Access Control | INFO | An empty psa_company_ids clears all PSA grants by design (owner decision includes offboarded clients) | crates/rmm-api/src/integration.rs | Optionally log the clear-all case distinctly | OPEN |
| SEC-006 | A02:Crypto | INFO | Shared test-issuer RSA key duplicated across test files; not confirmed absent from any production JWKS | crates/rmm-api/tests/obo_actions.rs:435 | Move to one test-support module; confirm production issuer never trusts it | ACCEPTED: owner confirmed 2026-12-18 that production never trusts the test key (dev only); de-duplication not done |
