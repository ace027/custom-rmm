# Phase 9: Security Review

**Verdict**: CAUTION
**Unresolved blockers for ship**: 0

## OWASP Top 10
Plan-stage checklist: A1 Injection PASS (runtime sqlx binds only); A2 Broken Auth PASS (Admin-only routes); A3 Sensitive Data WARN until built (secret sealing planned, no logging of secrets); A5 Access Control PASS (Admin + RLS/service scopes, new least-privilege DB role); A6 Misconfiguration WARN (network isolation planned; api retains egress for Entra, documented exception); A9 Known Vulns WARN (cargo-audit unavailable locally; CI cargo deny runs); A10 Logging PASS (audited replay). A4/A7/A8 not applicable.

## STRIDE
| Boundary | Threat | Category | Attack Vector | Mitigation | Status |
|---|---|---|---|---|---|
| notify -> receiver | SSRF to internal services/metadata | Elevation | subscription URL or DNS pointing at private/metadata IPs, DNS rebinding | https only, host allowlist, resolve-once all-address checks, pinned connection, no redirects, network isolation (plan 09-02, 09-04) | PARTIAL (planned) |
| notify -> receiver | Forged webhooks | Spoofing | attacker posts fake events to PSA | Standard Webhooks HMAC with per-subscription secret, timestamp; dual secrets on rotation (09-02) | PARTIAL (planned) |
| DB | Secret disclosure | Information disclosure | DB dump | secrets encrypted with key outside DB; never logged or returned after creation | PARTIAL (planned) |
| receiver -> notify | Response-based attacks / slowloris | DoS | huge or slow responses | body never read, 5 s timeout, concurrency cap 8 | PARTIAL (planned) |
| api routes | Unauthorized replay | Tampering | non-admin replays dead letters | RequireRole<Admin>, audited | PARTIAL (planned) |

## Attack Surface
Plan stage. Outbound: notify -> PSA webhook receivers (only process with general egress besides api->Entra). Inbound: Admin-only dead-letter list/replay routes. Secrets: subscription secrets sealed with XChaCha20-Poly1305 under RMM_WEBHOOK_KEY_FILE (mounted only into api and notify). DB: new rmm_notify role limited to subscriptions/outbox read and delivery/cursor writes.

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
| SEC-001 | A6:Misconfiguration | MEDIUM | The api container keeps general egress because it fetches Entra OIDC discovery/JWKS; egress is not limited to Entra hosts at the network level. | deploy/compose.yaml (planned 09-04) | In production, restrict api egress to login.microsoftonline.com via a firewall rule or forward proxy; documented as an assumed exception for now. | OPEN |
| SEC-002 | A9:Known Vulnerabilities | MEDIUM | cargo-audit not installed; Cargo.lock dependencies not audited | Cargo.lock | Install cargo-audit and re-run the security review. | OPEN |
