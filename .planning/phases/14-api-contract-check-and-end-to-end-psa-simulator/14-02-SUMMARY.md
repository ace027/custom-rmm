# Plan 14-02 Summary: Dev tokens for PSA callers and a dev-only webhook receiver path

## Result
**Status**: Complete
**Wave**: 1
**Agent**: engineering-security-engineer
**Completed**: 2026-12-18

## Agent Selection Rationale

| Candidate | Semantic | Heuristic | Memory | Total | Source |
|-----------|----------|-----------|--------|-------|--------|
| engineering-security-engineer | — | 9 | 2.32 | 11.32 | mandatory |
| engineering-infrastructure-devops | — | 19 | 3.13 | 22.13 | heuristic |
| testing-qa-verification-specialist | — | 16 | 2.81 | 18.81 | heuristic |

- **Task type detected**: implementation
- **Confidence**: LOW
- **Adapter**: claude-code
- **Model tier**: sonnet

## Completed Tasks
- [x] Task 1: dev-token caller kinds (done)
- [x] Task 2: Dev-only receiver hosts (done)
- [x] Task 3: Dev compose and docs (done)

## Files Modified
- `crates/rmm-server/src/dev_token.rs`
- `crates/rmm-server/src/main.rs`
- `crates/rmm-server/src/notify/guard.rs`
- `crates/rmm-server/src/notify/worker.rs`
- `crates/rmm-server/src/profile.rs`
- `deploy/compose.yaml`
- `docs/dev-environment.md`

## Verification Results
9/9 verification commands passed (run by Triad after the agent finished).

## Verification Commands
| Command | Exit Code | Result |
|---------|-----------|--------|
| `cargo test -p rmm-server` | 0 | PASS |
| `cargo clippy -p rmm-server --all-targets -- -D warnings` | 0 | PASS |
| `bash scripts/check-prod-profile.sh` | 0 | PASS |
| `bash scripts/check-egress.sh` | 0 | PASS |
| `cargo test -p rmm-server dev_token` | 0 | PASS |
| `cargo test -p rmm-server notify` | 0 | PASS |
| `cargo test -p rmm-server profile` | 0 | PASS |
| `docker compose -f deploy/compose.yaml config -q` | 0 | PASS |
| `grep -q RMM_NOTIFY_DEV_RECEIVER_HOSTS docs/dev-environment.md` | 0 | PASS |

## Key Decisions
- The `RMM_PROFILE=dev` check in worker.rs reads the var directly, not through `crate::profile`, because tests/notify.rs includes the notify module without the profile module.
- The profile test lives inline in profile.rs because tests/profile.rs is outside the file list.
- A dev receiver host bypasses the whole forbidden-address check, link-local included, per the plan. It must still be on `RMM_WEBHOOK_HOST_ALLOWLIST`.

## Issues Encountered
- I ran `cargo fmt -p rmm-server` and it rewrapped long lines in guard.rs, so that diff is larger than the logic change. It also touched sign.rs and tests/notify.rs, which are outside my file list, so I reverted both with `git checkout`.

## Escalations
(none)

## Handoff Context
- **Key outputs**: crates/rmm-server/src/dev_token.rs; crates/rmm-server/src/main.rs; crates/rmm-server/src/notify/guard.rs; crates/rmm-server/src/notify/worker.rs; crates/rmm-server/src/profile.rs; deploy/compose.yaml; docs/dev-environment.md
- **Decisions made**: The `RMM_PROFILE=dev` check in worker.rs reads the var directly, not through `crate::profile`, because tests/notify.rs includes the notify module without the profile module.; The profile test lives inline in profile.rs because tests/profile.rs is outside the file list.; A dev receiver host bypasses the whole forbidden-address check, link-local included, per the plan. It must still be on `RMM_WEBHOOK_HOST_ALLOWLIST`.
- **Open questions**: (none)
- **Conventions established**: Mint an app token with `rmm-server dev-token --app <ID> --role RMM.Integration`. Mint an on-behalf-of user token with `--azp <ID> --scp access_as_user`.; The api only accepts app tokens for ids listed in `RMM_INTEGRATION_APP_IDS`, set in `deploy/.env`.; Receiver setup is `RMM_NOTIFY_DEV_RECEIVER_HOSTS=host.docker.internal`, with the same name also in `RMM_WEBHOOK_HOST_ALLOWLIST`.

## Requirements Covered
- REQ-15

## Token Usage
16 requests, 950378 input tokens (877793 cached), 14558 output tokens, $0.5026
