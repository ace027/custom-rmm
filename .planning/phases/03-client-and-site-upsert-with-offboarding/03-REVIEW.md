# Phase 3: Client and site upsert with offboarding — Review Summary

## Result: PASSED

**Cycles Used**: 2
**Reviewers**: testing-qa-verification-specialist, design-ui-designer
**Completed**: 2026-12-17

## Findings Summary
- Must-fix (blocker, critical, major) found: 2; fixed: 2; unresolved: 0
- Suggestions (minor, advisory): 1
- Deferred (confidence 50-79%): 4
- Hot spots (flagged by 2+ reviewers): none

## Findings Detail
| ID | Severity | Location | Issue | Reviewers | Confidence | Status |
|----|----------|----------|-------|-----------|------------|--------|
| F-001 | major | `crates/rmm-api/src/integration.rs (with crates/rmm-db/src/psa.rs):365-377` | `offboard_client` revokes only agents whose status is `active` or `suspect_clone`, and `publish_kicks` is called only for those rows. Take an offboard where NATS is down. The DB commit succeeds and the API returns 503 "retry". The retry finds no `active` or `suspect_clone` agents, so `revoked` is empty. `publish_kicks` with an empty list returns true, and the API answers 200 with `revoked_agents: []`. No kick is ever published, so the revoked agents keep their live connections. The code in `admin.rs` `revoke_agent` handles this case by accepting `revoked` as a source status so a repeat republishes the kick. Offboard does not. | testing-qa-verification-specialist | 85% | fixed |
| F-002 | major | `crates/rmm-db/src/psa.rs (used at crates/rmm-api/src/integration.rs):241-248` | `offboard_client` only returns agents it flips from `active` or `suspect_clone` to `revoked`. Suppose NATS fails after the commit. The call returns 503 "retry", and the OpenAPI text says "Offboarded but the kick was not published; retry". On the retry, the agents are already `revoked`, so `revoked` is empty. `publish_kicks` of an empty list returns true, so the retry returns 200 with `revoked_agents: []`. The revocation notice is never republished. | design-ui-designer | 85% | fixed |
| F-003 | advisory | `none` | No defect found. F-001 and F-002 are both fixed. | design-ui-designer | 85% | deferred |

## Reviewer Verdicts
- Cycle 1, testing-qa-verification-specialist: **NEEDS WORK**
- Cycle 1, design-ui-designer: **NEEDS WORK**
- Cycle 2, testing-qa-verification-specialist: **PASS**
- Cycle 2, design-ui-designer: **PASS**

## Suggestions (Not Required)
- F-003 `none`: No defect found. F-001 and F-002 are both fixed. (fix: none needed.)

## Deferred (Medium Confidence)
- `crates/rmm-api/src/enroll.rs (unchanged; depends on crates/rmm-db/src/repo.rs consume_enrollment_token and crates/rmm-db/src/psa.rs offboard_client)` [major, 75%]: Only enrollment-token creation checks for a disabled client. Enrollment itself and `offboard_client` do not. `consume_enrollment_token` checks only `uses < max_uses`, `not revoked` and `expires_at > now()`. Take a client with an unexpired, unused token, then offboard it. A new agent can still enroll with that token. `insert_device` and the agent insert then create an `active` agent in the disabled client, after its agents were revoked. Shell grants for such an agent are also not gated on client status. `issue_grant` checks only `agent.status`.
- `crates/rmm-db/src/psa.rs` [minor, 60%]: `If-Match` is checked only when the row already exists. `PUT /clients/NEW` with `If-Match: "3"` on an unknown id takes the insert path and returns 201. The same applies to sites in `upsert_site`.
- `crates/rmm-db/src/psa.rs` [minor, 55%]: Offboarding disables the client and revokes agents, but enrollment tokens issued before the offboard stay valid. `enroll.rs` does not check the client status, and this diff leaves it unchanged. A leftover token can still enroll a new `active` agent under the disabled client.
- `crates/rmm-db/src/psa.rs` [advisory, 50%]: The retry path of F-001/F-002 is fixed. The SQL now selects `revoked` agents too, and `publish_kicks` gets them on a retry. The db test at tests/psa.rs:195 covers the retry. The only gap is that no API test sends an offboard with NATS failing and then retries it. I did not run the test suites, so I did not confirm this.

## Fixes Applied
- cycle 1: engineering-senior-developer on F-001, F-002 (done); checks 10/10 passed
- minor findings: engineering-backend-architect on F-004, F-005, F-003 (done); left as is: F-003: not done. It was marked optional, and an offboard test with NATS down plus a retry needs a NATS-failure harness in integration_clients.rs that I didn't build. The db-level retry test at tests/psa.rs:195 still covers the query. / F-005: the fix is in `offboard_client` (token revocation) rather than in the enroll redemption path, because `consume_enrollment_token` in repo.rs uses a `sqlx::query_as!` macro and repo.rs is outside the files I may write. This revokes tokens that exist at offboard time. The API already returns 409 for new token creation on a disabled client (`admin.rs:116`). I didn't add a `disabled` check on the enroll path itself, so a token created for an already-disabled client by some other route would still redeem.; checks 10/10 passed, 2 file(s) changed

## Cycle Delta
- cycle 1: 2 must-fix, 0 suggestions, 3 deferred, 0 dropped (low confidence)
- cycle 2: 0 must-fix (resolved 2, new 0, unchanged 0), 1 suggestions, 1 deferred, 0 dropped (low confidence)

## Coverage
No coverage data found (looked for coverage/coverage-summary.json, coverage-summary.json, coverage/lcov.info, lcov.info, coverage.xml, coverage/cobertura-coverage.xml, coverage/coverage.xml, coverage.txt, coverage/coverage.txt). Advisory only: run the test suite with coverage to check review.coverage_thresholds.
