# Phase 11: Security Review

**Verdict**: CAUTION
**Unresolved blockers for ship**: 0

## OWASP Top 10
Plan-stage: A1 PASS (no SQL built from input); A2 PASS; A3 PASS (no secrets involved); A5 PASS planned (role + scope); A6 PASS; A9 WARN (cargo-audit unavailable locally, CI cargo deny); A10 PASS (audited). Others N/A.

## STRIDE
| Boundary | Threat | Category | Attack Vector | Mitigation | Status |
|---|---|---|---|---|---|
| server -> agent | Forged or replayed Collect | Spoofing/Tampering | attacker injects commands on NATS | same check_command verification as Invoke before the Collect branch (11-01 tests wrong key/expired/replayed) | PARTIAL (planned) |
| server -> agent | Resource exhaustion via scan floods | DoS | repeated scans | server 1/device/60 s limit + agent coalescing 1/60 s | PARTIAL (planned) |
| API | Unauthorized scans | Elevation | Integration or out-of-scope technician | Caller role/kind checks and RLS scope; audited with via | PARTIAL (planned) |

## Attack Surface
Plan stage. New agent command path: Collect{inventory} after the existing envelope signature/expiry/target/replay verification; read-only collector, no execution. New API route POST /api/v1/devices/{id}/inventory-scan (Technician/Admin, scoped, rate-limited, audited).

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
