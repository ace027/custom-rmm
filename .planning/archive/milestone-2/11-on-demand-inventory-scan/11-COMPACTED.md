---
phase: 11-on-demand-inventory-scan
compacted: 2026-12-17
original_summaries: [11-01-SUMMARY.md, 11-02-SUMMARY.md, 11-03-SUMMARY.md]
requirements_satisfied: [REQ-12]
---

# Phase 11: On-demand inventory scan — Compacted Summary

## Deliverables
- 11-01 Agent accepts Collect inventory with coalescing (Complete): crates/rmm-agent-core/src/commands.rs, crates/rmm-agent-core/src/telemetry.rs, crates/rmm-agent-core/tests/collect.rs, crates/rmm-agent/src/main.rs
- 11-02 inventory-scan endpoint (Complete)
- 11-03 End-to-end scan, release path and runbook (Complete)

## Decisions
- 11-01: The trigger is a public field on Agent, not a new parameter on handle_with. A new parameter would have broken the callers in tests/shell_verify.rs, which is out
- 11-01: mark_collected runs after every successful collect, scheduled or forced. A forced scan always enqueues a full inventory, regardless of the hash.
- 11-01: The scheduled check is not suppressed by the 60 s window. Only forced requests are.
- 11-02: The limiter slot is claimed only after the scope, agent and client checks pass, and it is released if publish or commit fails. A failed request therefore doesn'
- 11-02: The limiter is an in-process `HashMap` keyed by device id.
- 11-02: A superseded agent never consumes the command, so it expires harmlessly after 10 minutes. I did not add a 409 for that case.
- 11-03: I pruned Docker build cache and deleted `target/debug/incremental`. Both are safe to regenerate.

## Conventions and Open Questions
- 11-01 convention: Agent::new() creates a fresh trigger. Anything running telemetry beside the command handler must pass agent.inventory.clone() to run_telemetry_with_health, as m
- 11-02 convention: Response is 202 `{cmd_id}`. There is no `action_run` row, so the `cmd_id` appears only in the `inventory.scan` audit detail.
- 11-02 convention: The command's `policy_hash` is zeroed.
- 11-02 convention: Without NATS the command is signed but not published, the same as `issue_command`.
- 11-03 convention: e2e-scan.sh waits about 65 s after agent start before the scan POST, because the agent coalesces forced scans within 60 s of its startup collect.
- 11-03 convention: CI step "End-to-end inventory scan" sits between the actions and shell steps in `.github/workflows/ci.yml`.

## Files Modified
| File | Change |
|------|--------|
| `crates/rmm-agent-core/src/commands.rs` | 11-01: Agent accepts Collect inventory with coalescing |
| `crates/rmm-agent-core/src/telemetry.rs` | 11-01: Agent accepts Collect inventory with coalescing |
| `crates/rmm-agent-core/tests/collect.rs` | 11-01: Agent accepts Collect inventory with coalescing |
| `crates/rmm-agent/src/main.rs` | 11-01: Agent accepts Collect inventory with coalescing |

## Verification
- 11-01 (REQ-12): 6/6 verification commands passed
- 11-02 (REQ-12): 5/5 verification commands passed
- 11-03 (REQ-12): 4/4 verification commands passed

## Agents
- 11-01: engineering-senior-developer
- 11-02: engineering-backend-architect
- 11-03: testing-qa-verification-specialist

## Also Covered
- crates/rmm-agent-core/src/lib.rs
- crates/rmm-api/src/scan.rs
- crates/rmm-api/src/actions.rs
- crates/rmm-api/src/lib.rs
- crates/rmm-api/tests/scan.rs
- docs/openapi.json
- scripts/e2e-scan.sh
- docs/runbooks/dev-windows-agent.md
- docs/runbooks/inventory-scan.md
