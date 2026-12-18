# PSA simulator

`scripts/e2e-psa.sh` plays a PSA against the dev stack, end to end. CI runs it
after the other e2e scripts. A PSA developer can read it as a worked example of
each call.

## What it simulates

| Step | Caller | Call |
|------|--------|------|
| 1 sync | app token (`RMM.Integration`) | `PUT /api/v1/integration/clients/{psa_company_id}`, then `PUT .../sites/{psa_site_id}`; a second identical PUT returns 200 with the same ids |
| 2 subscribe | admin | `POST /api/v1/webhooks` with `event_types` `device.updated`, `ticket.requested` and `client_ids`; the `whsec_` secret is shown once |
| 3 enroll | admin | `POST /api/v1/enrollment-tokens` for the synced client and site; a test-platform agent enrolls and runs |
| 4 read | app token | `GET /api/v1/devices?client_id=...`, `GET /api/v1/devices/{id}` (with `inventory`) |
| 5 act | on-behalf-of user token (`azp` = the app id, `scp` `access_as_user`) | `POST /api/v1/agents/{agent_id}/actions`, poll `GET /api/v1/action-runs/{cmd_id}`; `GET /api/v1/audit?action=action.issue` shows `detail.via` = the app id |
| 6 webhook | receiver | a `device.updated` POST whose `webhook-signature` verifies and whose `data.id` is the device |

Signature check (Standard Webhooks): the secret is the base64 decoding of the
part after `whsec_`; the expected value is base64 of HMAC-SHA256 over
`<webhook-id>.<webhook-timestamp>.<raw body>`; the header holds one or more
space-separated `v1,<base64>` entries and any one may match (a rotated secret
adds the previous one for 24 hours). Payloads are thin: `id`, `type` and
`data.id` plus `data.url`; fetch the resource with the app token.

## Running it

```sh
RMM_HTTPS_PORT=8443 scripts/e2e-psa.sh
```

It runs `scripts/dev-up.sh`, builds the debug agent, and needs root or
passwordless sudo, docker, cargo, curl and python3 (same as
`scripts/e2e-scan.sh`). It prints `PASS (n)` per step and exits 1 at the first
failure, with the relevant log tail. Every wait has a timeout.

The script picks a random app id, starts a receiver on a free port, restarts
`api` and `notify` with the settings below, and on exit restarts them with the
settings from `deploy/.env`.

## Dev-only settings it uses

- `RMM_INTEGRATION_APP_IDS=<app id>` on `api`: the ids whose app tokens are
  accepted and whose on-behalf-of calls record `via`.
- `RMM_WEBHOOK_HOST_ALLOWLIST=host.docker.internal` on `notify`: delivery only
  goes to listed hosts.
- `RMM_NOTIFY_DEV_RECEIVER_HOSTS=host.docker.internal` on `notify`: named hosts
  may use plain `http://` and may resolve to private, loopback or link-local
  addresses. The setting is honoured only when `RMM_PROFILE=dev`; elsewhere the
  worker ignores it and `rmm-server check-config --role notify` fails if it is
  set, so a production deployment cannot weaken the delivery guard.
- `dev-token` (`RMM_AUTH_ALLOW_DEV=1`) mints the app, on-behalf-of and admin
  tokens. It refuses to run outside the dev profile, and production never
  enables the dev issuer.
- The API accepts only `https` subscription URLs, so step 2 creates the
  subscription with an `https` URL and then rewrites the stored URL to `http`
  in the database (`msp.webhook_subscription`) for the plain-http receiver.
  A real PSA registers its own `https` endpoint.

See [dev-environment.md](../dev-environment.md) for the stack and
[entra-setup.md](entra-setup.md) for real app registrations.
