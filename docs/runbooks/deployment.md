# Runbook: production deployment

`deploy/compose.yaml` is for development only. It enables development tokens, ships a fake authenticator and uses throwaway passwords. Never run it in production. Production uses `deploy/compose.prod.yaml` with `deploy/.env.production`.

The server runs in the production profile unless `RMM_PROFILE=dev` is set. In that profile `api`, `ingest`, `authd` and `results` refuse to start while any development shortcut is present, and `dev-token` and `gen-nkey` refuse to run.

## Prerequisites

- The root key ceremony is done ([root-ceremony.md](root-ceremony.md)); you have the root public key(s) and the command key.
- An Entra app registration for technician sign-in ([entra-setup.md](entra-setup.md)): tenant ID and API audience.
- Technician security keys provisioned ([yubikey-setup.md](yubikey-setup.md)): the vendor attestation root PEM and the AAGUIDs of the keys you issue.
- A public DNS name for the server and a real TLS certificate for it (full chain).
- A host with Docker Compose, and an `rmm-server` image you built from a reviewed commit (`deploy/server.Dockerfile`) and pushed to a registry you control, referenced by a pinned tag or digest.

## 1. Fill in the environment file

```
cp deploy/.env.production.example deploy/.env.production
chmod 600 deploy/.env.production
```

Do not start from `deploy/.env.example`: it holds development credentials, and `check-config` rejects them. `deploy/.env.production` is gitignored; keep it in your secrets store.

Generate the secrets:

| Value | How |
| --- | --- |
| `RMM_PG_PASSWORD`, `RMM_NATS_*_PASSWORD` | `openssl rand -hex 24` each (hex only: the Postgres password is placed in a URL) |
| `RMM_AUTHD_ISSUER_SEED`, `RMM_AUTHD_ISSUER_PUBKEY` | on a trusted workstation, `RMM_PROFILE=dev rmm-server gen-nkey --type account`; the seed is secret, the public key goes to NATS |
| Command key (`RMM_COMMAND_KEY_HOST_FILE`) | the command key seed prepared for the root ceremony; file mode 0600 |
| Recording key (`RMM_RECORDING_KEY_HOST_FILE`) | `openssl rand -hex 32 > file; chmod 600 file` (64 hex chars); see [recordings.md](recordings.md) |

Key files must be readable by uid 10001, the container user (`chown 10001 file`). Put the TLS chain and key in a directory as `server.pem` and `server-key.pem` and set `RMM_TLS_DIR` to it. Set `RMM_NATS_CONF_FILE` to a NATS config (start from `deploy/nats/nats.conf`). `RMM_NATS_PUBLIC_URL` is `wss://<public host>/nats`.

## 2. Check the configuration

Before the first start, run the checks for every role against the same environment. `check-config` starts nothing and exits 0 or 1:

```
set -a; . deploy/.env.production; set +a
export RMM_DATABASE_URL="postgres://rmm:${RMM_PG_PASSWORD}@timescale:5432/rmm"
export RMM_RECORDING_KEY_FILE=/run/rmm-recording.key
for role in api ingest authd; do rmm-server check-config --role $role; done
```

Each violation prints `config: VARIABLE: message` on stderr. All violations are listed at once.

| Message | Meaning and fix |
| --- | --- |
| `RMM_AUTH_ALLOW_DEV: development tokens must not be enabled` | Remove `RMM_AUTH_ALLOW_DEV`. |
| `RMM_AUTH_DEV_PUBKEY_FILE: ... must not be set` | Remove the dev token key. |
| `RMM_WEBAUTHN_AAGUIDS: lists the development fake authenticator AAGUID` | List only the AAGUIDs of keys you issue. |
| `RMM_ROOT_PUBKEYS: must list at least one root public key` | Set the root public key(s) from the ceremony. |
| `RMM_ENTRA_TENANT_ID` / `RMM_ENTRA_AUDIENCE: must be set` | Fill in the Entra values (api). |
| `RMM_NATS_PUBLIC_URL: ...` | Must start with `wss://` and name the public host, not localhost (api). |
| `RMM_DATABASE_URL: uses the example password` / `has no password` / `has an empty password` | Use the generated database password. |
| `RMM_RECORDING_KEY_FILE: must be set` | Mount a recording key (api). |
| `RMM_PROFILE: ...` | Only `production` or `dev` are valid; production must not be `dev`. |

The same checks run inside each container at start; a refusing container exits and compose reports it. Read it with `docker compose -f deploy/compose.prod.yaml --env-file deploy/.env.production logs api`. Compose also stops before starting anything when a required variable is empty.

## 3. Start

The `artifacts` and `recordings` volumes must be writable by uid 10001. On first start:

```
cd deploy
C="docker compose -f compose.prod.yaml --env-file .env.production"
$C pull
$C up -d
$C ps
```

If the API logs permission errors on `/var/lib/rmm`, fix ownership once: `$C run --rm --user root --entrypoint chown api -R 10001 /var/lib/rmm`.

Only nginx publishes a port (443). Postgres and NATS are reachable inside the compose network only. Check `https://<host>/healthz`. Upload the first signed trust manifest as described in [root-ceremony.md](root-ceremony.md).

## Upgrades

1. Back up first (below).
2. Build and push the new image, set `RMM_SERVER_IMAGE` to its new tag or digest, and note the old value.
3. `$C pull && $C up -d`. The `migrate` service runs migrations before the servers start.
4. Check `$C ps` (all healthy) and `/healthz`.

Rollback: set `RMM_SERVER_IMAGE` back and `$C up -d`. Migrations are not reversed; restore the database backup if the new version changed the schema incompatibly.

## Backups

Back up all of the following, and test a restore on a scratch host before you rely on them.

- **Postgres**: `$C exec -T timescale pg_dump -U rmm -Fc rmm > rmm-$(date +%F).dump`; restore with `pg_restore` into an empty database. Alternatively snapshot the `rmm_pgdata` volume while the database is stopped.
- **Artifacts**: the `rmm_artifacts` volume (content addressed release files).
- **Recordings**: the `rmm_recordings` volume.
- **The recording key** (and any retired keys listed in `RMM_RECORDING_OLD_KEY_FILES`): store it separately from the recordings. Recordings are unreadable without it, and a backup of the recordings next to the key defeats the encryption at rest.
- `deploy/.env.production`, the command key, the NATS issuer seed and the TLS key, in your secrets store.

Volume copy example: `docker run --rm -v rmm_recordings:/d:ro -v "$PWD":/b alpine tar czf /b/recordings.tgz -C /d .`.
