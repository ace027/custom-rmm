# Runbook: bulk actions with dry run and confirmation

Run one uploaded action definition on many devices of one client in two steps: a dry run that lists the devices and returns a confirmation token, then an execute call that presents the token.

## What it does

`POST /api/v1/bulk-actions/preview` validates the request, resolves the target devices (active devices of the client, optionally limited to a site or to `device_ids`) and returns them with a confirmation token. Nothing is sent to any device.

`POST /api/v1/bulk-actions` verifies the token, writes one audit row and answers 202. The server then issues one signed, audited command per device in the background, 250 ms apart. A command that cannot be issued is logged by the server and does not stop the others.

## Who may call it

Admin and Technician users, within their client scope. Integration (PSA) identities get 403.

## Request fields

Both calls take the same body. Execute adds `confirmation_token`.

| Field | Required | Meaning |
| --- | --- | --- |
| `client_id` | yes | The one client the action runs on |
| `definition_content_id` | yes | Hex content id of an uploaded definition |
| `params` | no | Parameters, validated against the definition (default `{}`) |
| `site_id` | no | Restrict to one site of the client |
| `device_ids` | no | Restrict to these devices of the client, 1 to 200 entries |
| `confirmation_token` | execute only | Token from the preview |

Send `params` in exactly the same shape in both calls: the token binds a hash of the serialized value.

## Example

```sh
TOKEN=$(docker compose -f deploy/compose.yaml exec -T api rmm-server dev-token --role RMM.Admin --sub me)
BODY='{"client_id":"<client id>","definition_content_id":"<hex id>","params":{}}'
curl -sS --cacert deploy/dev/certs/ca.pem -X POST -H "Authorization: Bearer $TOKEN" \
  -H 'Content-Type: application/json' -d "$BODY" \
  https://localhost/api/v1/bulk-actions/preview
```

The 200 response holds `devices` (`device_id`, `agent_id`, `hostname`), `count`, `cap`, `confirmation_token` and `expires_at`. Review the list, then confirm with the same body plus the token:

```sh
CONFIRM='{"client_id":"<client id>","definition_content_id":"<hex id>","params":{},"confirmation_token":"<token>"}'
curl -sS --cacert deploy/dev/certs/ca.pem -X POST -H "Authorization: Bearer $TOKEN" \
  -H 'Content-Type: application/json' -d "$CONFIRM" \
  https://localhost/api/v1/bulk-actions
```

| Status | Meaning |
| --- | --- |
| 200 | Preview only: devices and token |
| 202 | Execute accepted: `{"bulk_id","count","agent_ids"}`; commands follow one device at a time |
| 401 | Not authenticated |
| 403 | Integration identity, or caller lacks RMM.Admin or RMM.Technician |
| 404 | Unknown client or outside the caller's client scope |
| 409 | Client is disabled; or (execute) the token does not match, because the request or the device set changed since the dry run |
| 422 | Invalid request, bad `device_ids`, definition or params rejected, no active devices match, more devices than the cap, or a malformed or expired token |
| 503 | Execute only: the server has no command signing key. Preview can also answer 503 when the service is unavailable |

## Confirmation token

- Lifetime is 300 s from the preview (`expires_at`). After that execute answers 422; run the dry run again.
- It is bound to the caller, client, definition, params and the exact set of devices. Any change to these (a device enrolled, disabled or moved) makes execute answer 409; run the dry run again.
- It is signed with a server-side key held in memory only. A server restart invalidates every outstanding token.

## Device cap

One bulk action may target at most `RMM_BULK_DEVICE_CAP` devices (default 50). Larger sets answer 422 on preview and execute: narrow the request with `site_id` or `device_ids`. The value must be a whole number of at least 1, otherwise the server refuses to start. Change it in `deploy/.env.production` and restart the api service.

## Following results

- `GET /api/v1/action-runs` lists the runs the commands produce, one per device.
- The audit API holds one `bulk_id` row at execute time and every per-device command row carries the same `bulk_id`. Filter the audit log on it to see the whole action; devices missing from it were not issued (check the server log for `bulk command not issued`).
