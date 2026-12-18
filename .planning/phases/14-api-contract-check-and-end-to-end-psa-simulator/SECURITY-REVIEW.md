# Phase 14: Security Review

**Verdict**: CAUTION
**Unresolved blockers for ship**: 0

## OWASP Top 10
Planning-stage review (light phase, orchestrator). A2 Broken Auth: WARN — dev-token gains app and on-behalf-of shapes; mitigated by profile::require_dev (refused in production). A5 Access Control: WARN — notify guard gains a dev-only receiver-host bypass; plan restricts it to named hosts that must also be allowlisted, dev profile only, flagged by check-config in production, unit-tested. A6 Misconfiguration: WARN — new env RMM_NOTIFY_DEV_RECEIVER_HOSTS must never reach production; prod compose untouched and check-prod-profile.sh runs in verification. Others: PASS / not applicable (no new input parsing in the server; the compat checker is a CI tool).

## STRIDE
| Boundary | Threat | Category | Attack Vector | Mitigation | Status |
|---|---|---|---|---|---|
| notify -> internet | SSRF to internal hosts | Elevation | Setting RMM_NOTIFY_DEV_RECEIVER_HOSTS in production | Ignored outside dev profile; profile check fails; named hosts only; allowlist still required | MITIGATED (planned) |
| PSA -> api | Forged app/OBO tokens | Spoofing | dev-token used against production | dev-token refuses outside dev profile; dev token key forbidden in production | MITIGATED |

## Attack Surface
New: dev-token CLI flags (dev only); notify guard dev bypass (dev only); CI scripts (check-openapi-compat.py, e2e-psa.sh) with no production surface.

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
| SEC-001 | A6:Security Misconfiguration | MEDIUM | Dev-only egress bypass for named receiver hosts weakens the SSRF guard if the dev profile is ever used in production | crates/rmm-server/src/notify/guard.rs | Honour only in dev profile, report as unsafe in profile::enforce for Notify, keep the host allowlist requirement, unit-test production ignores it (all in plan 14-02) | OPEN |
| SEC-002 | A9:Known Vulnerabilities | MEDIUM | cargo-audit not installed; Cargo.lock dependencies not audited | Cargo.lock | Install cargo-audit and re-run the security review. | OPEN |
