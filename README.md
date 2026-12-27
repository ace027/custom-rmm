# custom-rmm

A security-first remote monitoring and management backend written as a Rust Cargo workspace. It contains a Windows-first endpoint agent, a watchdog/updater, a session helper, the server processes (API, ingest, auth callout, migrations), shared protocol and trust crates, and an offline signing CLI. The trust chain is designed so that a compromised server cannot run arbitrary code on endpoints. The web UI lives elsewhere; this repository exports an OpenAPI document.

## Crates

| Crate | Kind | Responsibility | Windows |
| --- | --- | --- | --- |
| rmm-proto | lib | Wire types, IDs, NATS subject builders | yes |
| rmm-trust | lib | Trust-chain verification; `sign` feature gates signing code | yes |
| rmm-recipe | lib | Action-definition schema and static recipe validation | yes |
| rmm-platform | lib | Platform trait with per-OS implementations | yes |
| rmm-datadir | lib | Keeps the data folder on Windows to SYSTEM and Administrators (installer, watchdog, agent) | yes |
| rmm-agent-core | lib | Platform-agnostic agent logic | yes |
| rmm-agent | bin | Endpoint agent | yes |
| rmm-watchdog | bin | Watchdog and updater (std only, no tokio) | yes |
| rmm-session | bin | Session helper | yes |
| rmm-db | lib | Database pool, migrations, scoped transactions | no |
| rmm-api | lib | HTTP routes and OpenAPI document | no |
| rmm-server | bin | `api`, `ingest`, `authd`, `migrate`, `openapi`, `healthcheck` | no |
| rmm-sign | bin | Offline signing CLI | yes |

`xtask/` holds developer automation.

## Run a test server

Prerequisites: Docker with the Compose and Buildx plugins (daemon running), Rust (`cargo`), `openssl`, `curl`, `pkg-config` and `libpcsclite-dev`. `dev-up.sh` checks them first and lists what is missing. Install steps for Ubuntu 24.04 and Debian 12: [docs/dev-environment.md](docs/dev-environment.md#installing-them-on-ubuntu-2404).

```sh
scripts/dev-up.sh              # build, start and wait until healthy (first run takes minutes)
scripts/dev-down.sh [--wipe]   # stop; --wipe also deletes volumes, deploy/.env and deploy/dev
```

On success `dev-up.sh` prints the API base URL (`https://localhost`), the CA to trust (`deploy/dev/certs/ca.pem`), a command to mint an admin token and a sample `curl`. Use `RMM_HTTPS_PORT=8443 scripts/dev-up.sh` when port 443 needs privileges (rootless Docker). Details: [docs/dev-environment.md](docs/dev-environment.md).

Testing a Windows agent against it: [docs/runbooks/dev-windows-agent.md](docs/runbooks/dev-windows-agent.md).

## Quick commands

```sh
cargo build --workspace --locked
cargo test --workspace --locked
cargo xwin build --target x86_64-pc-windows-msvc -p rmm-agent --locked
scripts/check-layering.sh      # enforce crate layering; scripts/test-layering.sh self-tests it
cargo run -p xtask -- openapi  # regenerate docs/openapi.json (add --check to detect drift)
```

## CI

GitHub Actions runs lint, Windows cross-compilation, Linux tests and native Windows tests on every pull request. Reproduce the Linux jobs with `scripts/ci-local.sh`. See [docs/ci.md](docs/ci.md) and [docs/dev-environment.md](docs/dev-environment.md).

## Documents

- Production deployment: [docs/runbooks/deployment.md](docs/runbooks/deployment.md)
- Missing updates and patching: [docs/patching.md](docs/patching.md)
- What each one-click fix does: [docs/one-click-fixes.md](docs/one-click-fixes.md)
- Security settings per device: [docs/security-status.md](docs/security-status.md)
- Installed programs per device: [docs/installed-programs.md](docs/installed-programs.md)
- Product spec: [docs/spec.md](docs/spec.md)
- Phase 1 design: [.planning/explorations/2026-10-31-rmm-backend-phase1-design.md](.planning/explorations/2026-10-31-rmm-backend-phase1-design.md)
