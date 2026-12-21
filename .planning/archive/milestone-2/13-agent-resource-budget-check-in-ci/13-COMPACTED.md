---
phase: 13-agent-resource-budget-check-in-ci
compacted: 2026-12-18
original_summaries: [13-01-SUMMARY.md, 13-02-SUMMARY.md]
requirements_satisfied: [REQ-14]
---

# Phase 13: Agent resource-budget check in CI — Compacted Summary

## Deliverables
- 13-01 Agent budget measurement script and baseline (Complete): ci/agent-budget.json, scripts/agent-budget.sh
- 13-02 CI job and budget runbook (Complete): .github/workflows/ci.yml, docs/runbooks/agent-budget.md

## Decisions
- 13-01: Release builds ignore RMM_AGENT_EXTRA_CA, which is debug-only, and I could not touch crates/. The script sets SSL_CERT_FILE to the dev CA instead, and the relea
- 13-01: Idle and scan CPU deltas measured 0 to 10 ms. The 200 ms floor in the limit calculation covers that. The baseline uses 10 ms for both CPU metrics because the ve

## Conventions and Open Questions
- 13-01 convention: The script takes about 3.5 minutes per run. It needs docker, sudo or root, and the dev stack.
- 13-01 convention: CI should upload target/agent-budget.json as an artifact. The RMM_BUDGET_FILE and RMM_BUDGET_OUT overrides work.
- 13-02 convention: The budget step runs inside `test-linux` on the same dev stack that e2e-scan uses, and the stack is torn down at the end of the job.

## Files Modified
| File | Change |
|------|--------|
| `ci/agent-budget.json` | 13-01: Agent budget measurement script and baseline |
| `scripts/agent-budget.sh` | 13-01: Agent budget measurement script and baseline |
| `.github/workflows/ci.yml` | 13-02: CI job and budget runbook |
| `docs/runbooks/agent-budget.md` | 13-02: CI job and budget runbook |

## Verification
- 13-01 (REQ-14): 6/6 verification commands passed
- 13-02 (REQ-14): 5/5 verification commands passed

## Agents
- 13-01: testing-performance-benchmarker
- 13-02: engineering-infrastructure-devops
