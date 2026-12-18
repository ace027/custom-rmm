# Phase 13: Agent resource-budget check in CI -- Context

## Phase Goal
CI fails if the agent's idle memory or inventory-scan CPU regresses beyond the budget

## Requirements Covered
- REQ-14: CI agent resource-budget check failing on idle memory or inventory-scan CPU regression beyond a set margin over the recorded baseline (~5.7 MB idle, <0.5% CPU during scan on Windows)

## What Already Exists (from prior phases)
- scripts/e2e-scan.sh: full harness against the dev stack (dev-up, enroll a test-platform Linux agent with fake DMI under unshare, long telemetry intervals, wait for first inventory, wait 65 s for the coalescing window, POST /api/v1/devices/{id}/inventory-scan, poll inventory_at, read VmRSS from /proc)
- .github/workflows/ci.yml: the e2e job runs scripts/e2e-*.sh steps with RMM_HTTPS_PORT=8443 and uses actions/upload-artifact@v4 elsewhere
- Measured on a Windows VM: ~5.7 MB idle RAM, <0.5% CPU during inventory

## Key Design Decisions
- CI runs Linux, so the budget is enforced against a Linux baseline recorded in the repo (ci/agent-budget.json); the Windows numbers stay documented as the product target, not enforced in CI
- Measure the release build of rmm-agent (cargo build --release --locked -p rmm-agent), since debug memory is not representative
- Metrics: idle_rss_kb = VmRSS after the first inventory plus a 20 s settle; scan_cpu_ms = utime+stime delta (from /proc/<pid>/stat, converted with getconf CLK_TCK) from the scan POST until inventory_at moves plus 5 s; idle_cpu_ms = utime+stime delta over a 30 s idle window. CPU time is used instead of percent because it is stable on shared CI runners
- Baseline file ci/agent-budget.json: {"idle_rss_kb": N, "idle_cpu_ms": N, "scan_cpu_ms": N, "margin_pct": 25, "cpu_margin_pct": 100}. Fail when a value exceeds baseline * (1 + margin/100); for CPU, also allow an absolute floor of 200 ms so tiny baselines do not flap
- The script writes its measurements to $RMM_BUDGET_OUT (default target/agent-budget.json) as JSON with the measured values, the baseline, the limits and pass/fail per metric, and prints a one-line summary per metric
- RMM_BUDGET_FILE overrides the baseline path, so a deliberately tight baseline proves the failure path
- Lean: a new script scripts/agent-budget.sh reusing e2e-scan.sh's harness by copying the needed parts (no refactor of e2e-scan.sh), no new dependencies

## Plan Structure
- **Plan 13-01 (Wave 1)**: Agent budget measurement script and baseline -- Write scripts/agent-budget.sh that measures the release agent's idle memory, idle CPU and inventory-scan CPU against the dev stack, compares them with ci/agent-budget.json and fails beyond the margin.
- **Plan 13-02 (Wave 2)**: CI job and budget runbook -- Run the budget check in CI with the measurements uploaded as an artifact, and document how to read and update the baseline.
