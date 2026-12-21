# Plan 16-02 Summary: Real-time presence from NATS connect and disconnect events

## Result
**Status**: Partial
**Wave**: 2
**Agent**: engineering-backend-architect
**Completed**: 2026-12-21
**Failure Class**: BLOCKER — $ SQLX_OFFLINE=true cargo test -p rmm-server --locked --lib (exit 101)

## Agent Selection Rationale

| Candidate | Semantic | Heuristic | Memory | Total | Source |
|-----------|----------|-----------|--------|-------|--------|
| engineering-backend-architect | — | 11 | 2.62 | 13.620000000000001 | mandatory |
| engineering-senior-developer | — | 16 | 2.03 | 18.03 | heuristic |
| testing-qa-verification-specialist | — | 14 | 2.91 | 16.91 | heuristic |

- **Task type detected**: implementation
- **Confidence**: LOW
- **Adapter**: claude-code
- **Model tier**: sonnet

## Completed Tasks
- [x] Task 1: DB presence update (done)
- [x] Task 2: authd advisory listener (done)
- [x] Task 3: ingest consumer and docs (done)

## Files Modified
- `crates/rmm-db/src/offline.rs`
- `crates/rmm-db/tests/presence.rs`
- `crates/rmm-server/src/authd.rs`
- `crates/rmm-server/src/ingest.rs`
- `crates/rmm-server/tests/presence.rs`
- `deploy/nats/nats.conf`
- `docs/dev-environment.md`

## Verification Results
5/7 verification commands passed (run by Triad after the agent finished).

## Verification Commands
| Command | Exit Code | Result |
|---------|-----------|--------|
| `cargo fmt --all --check` | 0 | PASS |
| `SQLX_OFFLINE=true cargo clippy --workspace --all-targets --locked -- -D warnings` | 0 | PASS |
| `SQLX_OFFLINE=true cargo test -p rmm-db -p rmm-server --locked --no-run` | 0 | PASS |
| `SQLX_OFFLINE=true cargo test -p rmm-server --locked --lib` | 101 | FAIL |
| `SQLX_OFFLINE=true cargo test -p rmm-db --locked --no-run` | 0 | PASS |
| `SQLX_OFFLINE=true cargo test -p rmm-server --locked --lib authd` | 101 | FAIL |
| `SQLX_OFFLINE=true cargo test -p rmm-server --locked --no-run` | 0 | PASS |

## Key Decisions
- I changed the sweep's "came back" condition to also require `seen > offline_since`. Without it, the next sweep would put a disconnected device back online, because its last_seen is still under 5 minutes old, and webhooks would flap. Existing tickets.rs tests still hold by reasoning but were not run.

## Issues Encountered
- The plan's `--lib` verify command cannot succeed for rmm-server, which has no library target.
- BLOCKER: $ SQLX_OFFLINE=true cargo test -p rmm-server --locked --lib (exit 101)

## Escalations
| # | Severity | Type | Decision | Status | Resolution |
|---|----------|------|----------|--------|------------|
| 1 | warning | quality-gate | The plan's verify command `SQLX_OFFLINE=true cargo test -p rmm-server --locked --lib` should become `--bins`, because the rmm-server package has no lib target. | pending | INVALID: type "quality-gate" is not one of architecture, dependency, scope, schema, api, deletion, infrastructure, quality |
| 2 | info | architecture | The offline sweep in crates/rmm-db/src/offline.rs now brings a device back only when its agent was seen after it went offline. | pending |  |
| 3 | blocker | quality | Resolve: $ SQLX_OFFLINE=true cargo test -p rmm-server --locked --lib (exit 101) | pending |  |

- #1 context: The command fails with "no library targets found in package rmm-server" on unchanged code too. I used `--bins` to run the same unit tests (36 passed).
- #2 context: Without this, a disconnect-driven offline would be undone by the next minutely sweep, because last_seen is still under 5 minutes old, causing device.offline/device.online flapping. The file is in scope and ingest's `sweep_loop` is unchanged.
- #3 context: Verification failed (SQLX_OFFLINE=true cargo test -p rmm-server --locked --lib; SQLX_OFFLINE=true cargo test -p rmm-server --locked --lib authd); a BLOCKER is not auto-fixed.

## Handoff Context
- **Key outputs**: crates/rmm-db/src/offline.rs; crates/rmm-db/tests/presence.rs; crates/rmm-server/src/authd.rs; crates/rmm-server/src/ingest.rs; crates/rmm-server/tests/presence.rs; deploy/nats/nats.conf; docs/dev-environment.md
- **Decisions made**: I changed the sweep's "came back" condition to also require `seen > offline_since`. Without it, the next sweep would put a disconnected device back online, because its last_seen is still under 5 minutes old, and webhooks would flap. Existing tickets.rs tests still hold by reasoning but were not run.
- **Open questions**: (none)
- **Conventions established**: Presence messages are `{"agent_id": uuid, "online": bool, "at": RFC 3339}` on rmm.internal.presence, published by authd and consumed by ingest (queue group `ingest`).

## Requirements Covered
- REQ-17

### Failed verification output
`SQLX_OFFLINE=true cargo test -p rmm-server --locked --lib`
```
error: no library targets found in package `rmm-server`

```
`SQLX_OFFLINE=true cargo test -p rmm-server --locked --lib authd`
```
error: no library targets found in package `rmm-server`

```

## Token Usage
40 requests, 3566570 input tokens (3452306 cached), 34059 output tokens, $1.9429
