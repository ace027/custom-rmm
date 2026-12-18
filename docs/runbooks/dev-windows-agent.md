# Test a Windows agent against the dev stack

Tested with the dev stack on an Ubuntu Server Hyper-V VM and the agent on the Windows host.

## The server has no web UI

The API is the product; the UI is a separate project. `/` returns an nginx 404; use `https://localhost/healthz` as the check. API calls need a bearer token; the commands below read it from `$TOKEN` (mint a new one when it expires):

```sh
TOKEN=$(docker compose -f deploy/compose.yaml exec -T api rmm-server dev-token --role RMM.Admin --sub me)
```

Import `docs/openapi.json` into Postman or Bruno to explore the API.

## VM disk

Ubuntu Server's LVM default gives `/` only half the disk. About 40 GB is recommended.

```sh
sudo vgs                                              # VFree > 0 means unused space
sudo lvextend -r -l +100%FREE /dev/ubuntu-vg/ubuntu-lv
docker builder prune -af                              # reclaim build cache
```

## Reach the VM from Windows

The dev stack advertises `wss://localhost:443/nats` and the dev cert covers `localhost` only, so the agent must reach the VM on local port 443:

```powershell
ssh -N -L 443:localhost:443 <user>@<vm-ip>
```

Optional, for browsers: `certutil -user -addstore Root ca.pem` with `deploy/dev/certs/ca.pem` copied over.

## Build the agent on the VM

Only debug builds honour `RMM_AGENT_EXTRA_CA`.

```sh
sudo apt install -y clang lld llvm
cargo install --locked cargo-xwin
RMM_ROOT_PUBKEYS=$(sed -n 's/^RMM_ROOT_PUBKEYS=//p' deploy/.env) \
  cargo xwin build --target x86_64-pc-windows-msvc -p rmm-agent --locked
```

Copy `target/x86_64-pc-windows-msvc/debug/rmm-agent.exe` and `deploy/dev/certs/ca.pem` to `C:\rmm-test` on Windows.

## Create a client, site and enrollment token

There is no API for clients and sites yet; insert them with psql (as `scripts/e2e-enroll.sh` does):

```sh
C="docker compose -f deploy/compose.yaml exec -T timescale psql -U rmm -d rmm -tAq -c"
CID=$($C "SET rmm.service = 'on'; insert into tenant.client (name) values ('Test client') returning id" | tail -1)
SID=$($C "SET rmm.service = 'on'; insert into tenant.site (client_id, name) values ('$CID', 'Test site') returning id" | tail -1)
curl --cacert deploy/dev/certs/ca.pem -X POST https://localhost/api/v1/enrollment-tokens \
  -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -d "{\"client_id\":\"$CID\",\"site_id\":\"$SID\",\"expires_in_hours\":1,\"max_uses\":1,\"allow_reattach\":false}"
```

`$TOKEN` is the dev token from above. The response `token` (`rmmenr_...`) is single use.

## Run on Windows

Admin PowerShell; state lives in `C:\ProgramData\RMM`.

```powershell
cd C:\rmm-test
$env:RMM_AGENT_EXTRA_CA = "C:\rmm-test\ca.pem"
.\rmm-agent.exe enroll --server https://localhost --token rmmenr_...   # enrolled: agent_id=... status=active
.\rmm-agent.exe run
```

Expected log lines: `no watchdog root: updates are disabled` (no MSI or watchdog installed) and a one-off `outbox drain incomplete` before the first connect. Verify with `GET /api/v1/admin/agents`.

## Send a signed action

`scripts/dev-up.sh` loads one signed catalog definition, `printing.spooler-restart`: it stops the Print Spooler, moves queued jobs to a quarantine folder, starts the service and checks it is running. The server only forwards the definition signed with the offline catalog key; the agent verifies it against its compiled root keys before running it. Keep `rmm-agent.exe run` going, then on the VM:

```sh
api() { curl -s --cacert deploy/dev/certs/ca.pem -H "Authorization: Bearer $TOKEN" "$@"; }
# Content ID of the signed definition (re-uploading the same file returns it).
DEF=$(api -X PUT https://localhost/api/v1/catalog -H 'Content-Type: application/octet-stream' \
  --data-binary @deploy/dev/trust/printing.spooler-restart.env | python3 -c 'import json,sys; print(json.load(sys.stdin)["content_id"])')
AGENT=<agent_id from enroll>
CMD=$(api -X POST https://localhost/api/v1/agents/$AGENT/actions -H 'Content-Type: application/json' \
  -d "{\"definition_content_id\":\"$DEF\",\"params\":{}}" | python3 -c 'import json,sys; print(json.load(sys.stdin)["cmd_id"])')
api https://localhost/api/v1/action-runs/$CMD | python3 -m json.tool   # repeat until status leaves "queued"
```

A finished run reports `"status": "succeeded"` with each stage in order.

## Trigger an inventory scan

With the agent running, ask it to collect its inventory now (limits and responses: `inventory-scan.md`). `DEVICE` is the device id shown by `GET /api/v1/devices`.

```sh
curl --cacert deploy/dev/certs/ca.pem -X POST -H "Authorization: Bearer $TOKEN" \
  https://localhost/api/v1/devices/$DEVICE/inventory-scan   # 202 {"cmd_id": ...}
```

Cleanup: delete `C:\ProgramData\RMM` and `C:\rmm-test`.

## Troubleshooting

A silent exit with `$LASTEXITCODE` of `-1073741515` (0xC0000135) means a missing DLL, typically the VC++ runtime. Binaries are now linked with a static CRT, so rebuild with the current tree.
