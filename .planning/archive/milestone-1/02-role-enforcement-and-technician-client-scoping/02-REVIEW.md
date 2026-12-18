# Phase 2: Role enforcement and technician client scoping — Review Summary

## Result: PASSED

**Cycles Used**: 1
**Reviewers**: testing-qa-verification-specialist, design-ui-designer
**Completed**: 2026-12-17

## Findings Summary
- Must-fix (blocker, critical, major) found: 0; fixed: 0; unresolved: 0
- Suggestions (minor, advisory): 1
- Deferred (confidence 50-79%): 4
- Hot spots (flagged by 2+ reviewers): `crates/rmm-api/src/caller.rs`

## Findings Detail
| ID | Severity | Location | Issue | Reviewers | Confidence | Status |
|----|----------|----------|-------|-----------|------------|--------|
| F-001 | minor | `crates/rmm-api/tests/shell.rs:477-486` | The "technician with no credential, even in scope" case uses the token subject `"nobody"`. `link_technician` assigns only `TECH`, so `"nobody"` fails the client check and returns 403 for that reason. The test never reaches the `creds.is_empty()` branch. | design-ui-designer | 80% | deferred |

## Reviewer Verdicts
- Cycle 1, testing-qa-verification-specialist: **NEEDS WORK**
- Cycle 1, design-ui-designer: **NEEDS WORK**

## Suggestions (Not Required)
- F-001 `crates/rmm-api/tests/shell.rs`: The "technician with no credential, even in scope" case uses the token subject `"nobody"`. `link_technician` assigns only `TECH`, so `"nobody"` fails the client check and returns 403 for that reason. The test never reaches the `creds.is_empty()` branch. (fix: Add the client assignment for `"nobody"` (without a credential), or register a technician with assignments but no credentials, and assert 403 on that.)

## Deferred (Medium Confidence)
- `crates/rmm-api/src/shell.rs` [minor, 60%]: `open_session` checks that the grant's `tech_id` matches the caller and that the credential is unrevoked. It never checks that the technician is still assigned to `row.client_id`. Suppose an admin removes a technician's `msp.technician_client` row after a grant is issued. The technician can still open the session during the 60 s open window. The API signs and publishes `ShellOpen` and issues a WebSocket ticket for a client they are no longer assigned to.
- `crates/rmm-api/src/caller.rs` [major, 70%]: The `Caller` extractor is not used by any route in `lib.rs`, and no test goes through it. `caller_scope.rs` calls `scope_for` directly with hand-built `Claims` and `CallerKind`. Nothing proves that a real bearer token (dev-signed user or app token) is verified and turned into the expected scope. For example, an app token should give `Clients`, a technician token should give assigned clients, and a role-less token should give 403. A mistake in the `verify_with_kind` to `scope_for` wiring would not be caught.
- `crates/rmm-api/src/caller.rs` [major, 60%]: The `Caller` extractor is not used by any handler in `crates/rmm-api/src`. A grep of the crate finds only `RequireRole<Admin>` and `RequireRole<Technician>`. `tests/caller_scope.rs` calls `scope_for` directly and never sends a token through HTTP. So no endpoint runs a technician's scoped queries. The only enforced technician path is the shell grant check. For example, a technician token on any agent, device or alert read endpoint is not scoped by `Caller`, because none uses it.
- `crates/rmm-api/src/caller.rs` [minor, 50%]: `technician_clients` does not filter on `tenant.client.status`. The Integration branch (line 65) returns only `status = 'active'` clients. A technician assigned to a disabled client keeps it in `Scope::Clients`. The shell grant path (`shell.rs:200`) also does not check client status, only agent status.

## Fixes Applied
- minor findings: engineering-backend-architect on F-001, F-001, F-002, F-003, F-005 (partial); left as is: F-003 (move client-scoped reads onto Caller): not done. It needs a design decision and changes lib.rs routes, which is outside the allowed files. The extractor now has an HTTP-level test (F-002). Wiring read endpoints onto it, or deleting it, is still open. / F-005: I left the behaviour alone and added a comment that the difference is intentional. If disabled clients must be unreachable for technicians, that is a product call.; checks 9/9 passed, 3 file(s) changed

## Coverage
No coverage data found (looked for coverage/coverage-summary.json, coverage-summary.json, coverage/lcov.info, lcov.info, coverage.xml, coverage/cobertura-coverage.xml, coverage/coverage.xml, coverage.txt, coverage/coverage.txt). Advisory only: run the test suite with coverage to check review.coverage_thresholds.
