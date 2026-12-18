# Runbook: on-demand inventory scan

`POST /api/v1/devices/{device_id}/inventory-scan` asks the device's active agent to collect its inventory now instead of waiting for the scheduled run (default every 6 hours).

## What it does

The server signs a `Collect{inventory}` command and publishes it to the active agent of the device. The agent verifies it and collects hardware and OS inventory with its built-in collector. No script or definition is involved and no code from the request is executed. No `action_run` row exists; the `cmd_id` in the 202 response appears only in the `inventory.scan` audit row (`target = device:<id>`).

## Who may call it

Admin and Technician roles, within their client scope. A device outside the caller's scope answers 404.

## Limits

- Server: one scan per device per 60 s (in-process limiter; a failed request does not consume the slot).
- Agent: scans requested while another is pending coalesce into one, and a forced scan within 60 s of the previous collect (scheduled or forced) is skipped.

## Example

```sh
TOKEN=$(docker compose -f deploy/compose.yaml exec -T api rmm-server dev-token --role RMM.Admin --sub me)
DEVICE=<device id>
curl -sS --cacert deploy/dev/certs/ca.pem -X POST -H "Authorization: Bearer $TOKEN" \
  https://localhost/api/v1/devices/$DEVICE/inventory-scan
```

| Status | Meaning | Body |
| --- | --- | --- |
| 202 | Command signed and published | `{"cmd_id":"..."}` |
| 404 | Unknown device or outside the caller's scope | error body |
| 409 | Device has no active agent, or its client is disabled | error body |
| 429 | Scanned less than 60 s ago | error body, with a `Retry-After` header in seconds |

## Observing completion

Poll `GET /api/v1/devices/$DEVICE` and compare `inventory_at`, or subscribe to the `device.updated` webhook. `inventory_at` is the time the inventory was last confirmed, so it moves on every scan; the stored inventory, the `inventory.changed` event and the `device.updated` webhook change only when the inventory's hash differs.

Proof: `scripts/e2e-scan.sh` (202, `inventory_at` newer within 30 s, 429 on the second call, agent memory within 2x).

## Rollout to endpoints

Endpoints receive this capability only through a signed agent release: build the agent, sign the release in the offline signing ceremony and publish it as described in `release.md`. Agents on older versions reject the command as unknown and need the update first.
