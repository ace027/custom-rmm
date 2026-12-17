# Phase 11: On-demand inventory scan — Review Fixes

Fixes applied by the review loop, one section per cycle. Re-review decides whether each one holds.

## Cycle 1

**Date**: 2026-12-17
**Checks**: 12/15 passed
**Files changed**: `crates/rmm-agent-core/src/telemetry.rs`

| Finding | Severity | File | Agent | Status | Notes |
|---------|----------|------|-------|--------|-------|
| F-001 | critical | `crates/rmm-agent-core/src/telemetry.rs` | engineering-backend-architect | fix applied | The 60 s guard now counts only forced scans. A scheduled or startup collect no longer sets the timestamp. A forced scan after a scheduled collect therefore runs at once. A forced scan inside 60 s of another forced scan is deferred, not dropped (see changes). |
| F-002 | major | `crates/rmm-agent-core/src/telemetry.rs (also crates/rmm-agent-core/src/commands.rs)` | engineering-senior-developer | fix applied | A forced scan that arrives within 60 s of the last collection is now deferred to the end of the window. Before, it was dropped. I added `InventoryTrigger::next_allowed` and a `sleep_until` select arm in `run_telemetry_with_health`. It re-checks the window when it fires and re-defers if another collection landed first. Someone else edited telemetry.rs while I worked: scheduled checks no longer call `mark_collected`, and `send_inventory` lost its trigger argument. I kept that edit. It also removes the scheduled-collect cause of the drop. |
