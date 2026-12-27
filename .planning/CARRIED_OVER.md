# Carried over from the finished plans

The build plans for phases 1 to 18 were removed on 2026-12-27 because all of them have shipped. This page keeps what
they held that is not written down elsewhere: decisions, rules for working here, and items nobody has finished.

Everything removed is still in git. To list or read it:

```
git ls-tree -r --name-only 09c39fd .planning/
git show 09c39fd:.planning/STATE.md
```

Still here: [PROJECT.md](PROJECT.md) (scope and key decisions), [BACKLOG.md](BACKLOG.md), the milestone summaries, the
two design documents in `explorations/`, and the phase 17 review, whose open shell findings are being fixed.

## Decisions

- A technician's token is not checked against the list of allowed PSA apps, so other client apps keep working. App-only tokens are checked.
- Clearing a technician's client list from the PSA removes every PSA grant, including grants on offboarded clients.
- Any technician may open a SYSTEM shell; it is not limited to admins. (Assumed, may be tightened.)
- Shell recordings never include typed input. They are encrypted, and there is no plaintext fallback: with no key set, shells close.
- The watchdog refuses updates when its state file is unreadable, until someone repairs it. If the state file and its backup are both missing, it treats the machine as a fresh install and its version floors restart at 0.
- An agent and its watchdog ship together in the installer, so older agents that do not send a revocation list cannot be updated by a newer watchdog.
- A server that is taken over could type into a shell that is already open. This risk is accepted: sessions are short and the user sees an indicator.

## Working in this repo

- Agent crates must not enable the `sign` feature of `rmm-trust`. The watchdog must not depend on tokio, reqwest, async-nats or hyper. `scripts/check-layering.sh` and `scripts/check-agent-no-sign.sh` enforce this.
- After a route change run `cargo run -q -p xtask -- openapi`. After a query change run `cargo sqlx prepare --workspace` with the dev stack up, and commit `.sqlx/`.
- Regenerate signed test fixtures with `cargo run -p xtask -- action-fixtures`. Never edit them by hand.
- Dynamic SQL goes through `sqlx::AssertSqlSafe(...)` with a comment saying why it is safe. Bind values, never join them into the text.
- Request handlers read through `begin_scoped`, not the service bypass.
- Never edit a migration that has been applied. Add a new one.

## Not finished

Taken from the review notes. Items marked "checked" were confirmed in the repo on 2026-12-27; check the others before
starting on them.

Before production
- The database image is not pinned: `RMM_TIMESCALE_IMAGE` falls back to `latest-pg17` (checked).
- The installer test table for Windows 10, Windows 11, Server 2019 and Server 2022 is empty in `docs/runbooks/msi-validation.md` (checked).
- Nothing deletes old webhook deliveries or audit rows, so both tables grow forever (checked).
- Scan limits, metrics limits and list-page keys are held per API process, so running more than one API copy needs shared storage for them (checked, marked `shortcut:` in the code).
- Revoking an agent assumes a single NATS server.

Security, low risk
- The agent accepts a NATS address without TLS if the server sends one (checked).
- An enrollment that matches another client's hardware is answered `flagged`, which reveals that the device exists.
- `rmm.is_service()` is a session setting, so row-level security does not contain a compromised API process.

Smaller
- `xtask/src/fake_authn.rs` and `crates/rmm-watchdog/src/service_windows.rs` have no tests of their own.

About 200 more low-confidence review comments were not carried over. They are in the `*-REVIEW.md` files in git.
