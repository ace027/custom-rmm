# Design Exploration — PSA-ready API and dev-test follow-ups (milestone 2)

## Initial Ask
"With the notes we have from the dev test, let's explore more features to add."

Dev-test notes (2026-12-17, Windows agent against the dev stack on a Hyper-V VM): no web UI, so verification needed curl; clients and sites had to be created with SQL; inventory and metrics are stored but not readable through the API; there is no on-demand inventory scan; the agent measured ~5.7 MB idle RAM and under 0.5% CPU during inventory, worth protecting with a resource-budget check. The user plans to bundle the RMM into their own PSA, which becomes the technician-facing interface.

## Research Summary

### Facts
- The API has 21 paths (`docs/openapi.json`): admin agent list, rollout, artifacts, techlist draft, issue action (`POST /api/v1/agents/{id}/actions`), get one action run, revoke agent, shell grant/open/ws/recording, catalog PUT, device approve/reject, enrollment tokens (create only), WebAuthn register, trust PUT, `/v1/enroll`, `/v1/artifacts`.
- Stored but not exposed: `tenant.client`, `tenant.site` (no API at all), typed inventory columns and inventory JSONB on `tenant.device` (only hostname is exposed, via `crates/rmm-db/src/fleet.rs`), `tenant.device_event` (reader at `crates/rmm-db/src/telemetry.rs:338` has no caller), `ts_private.metrics` / `tenant.metrics_v` (90-day retention), `msp.audit_event`, action-run listing, enrollment-token list and revoke, trust artifact reads.
- Auth (`crates/rmm-api/src/auth.rs`): Entra OIDC RS256 bearer tokens; claims are only sub, oid, name and roles; only `RMM.Admin` is enforced. `RMM.Technician` is never checked, and shell grant/open accept any valid token. The agent still requires the technician's WebAuthn hardware-key co-signature. There is no service-to-service auth, and the code cannot tell an app token from a user token.
- RLS scoping (`crates/rmm-db/src/scope.rs`) sets `rmm.client_ids` to an explicit client list, or `rmm.service=on` for full access.
- `msp.technician_client` exists, feeds `client_scope` in the signed technician list (`crates/rmm-trust/src/docs.rs:243`), and is read by shell (`crates/rmm-api/src/shell.rs:134`). It is not used to scope other API calls.
- `psa_company_id` appears only in `docs/spec.md`, not in the schema. `tenant.client` has id, name and status (active/disabled); `tenant.site` has client_id, name and timezone.
- The server binary runs as separate roles: api, ingest, authd, results, migrate (`crates/rmm-server/src/profile.rs`).
- Agent building blocks: only `service.query/stop/start/wait` and `files.quarantine/restore` (`crates/rmm-recipe/src/validate.rs:46-96`); no `script.run`. The `Collect` command body exists in `crates/rmm-trust/src/docs.rs`, but the agent rejects it (`crates/rmm-agent-core/src/commands.rs:502`).
- Inventory collects OS, hostname, CPU, RAM, volumes, last boot and SMBIOS serials; no software, patches, services or users (`crates/rmm-platform/src/collect.rs:18-31`).
- The spec's later product phases are P2 policy + alerts + AI shadow, P3 catalog + autonomy gate, P4 MCP + diagnosis, P5 file transfer/remote desktop/Linux, P6 patching/macOS/Authenticode. The spec lists an open question "custom PSA vs Autotask" (`docs/spec.md`).

### Inferences
- The API is admin-centric; a PSA needs new read endpoints and its own identity.
- Token classification and technician scoping must come before any new endpoint, because today a PSA app-only token holding any role could reach shell grant/open.
- The scoping table that already drives the signed technician list should also drive server-side scoping, so the two cannot drift.
- Entra v2 tokens can carry `idtyp=app`; app tokens have `roles` and no `scp`, user tokens carry `scp`. This is from Entra documentation, not yet verified against the user's tenant.

### Assumptions
- One PSA instance, one Entra tenant.
- The PSA is the user's own product and can implement OBO token exchange and a webhook receiver.
- The custom PSA replaces the Autotask option in the spec.

## Product Definition
- **Target users**
  - The user's own PSA, which acts as the integration identity and the technician-facing interface.
  - Technicians working inside the PSA.
  - The MSP admin.
- **Primary outcome:** the PSA can manage the customer list, see every device with its inventory, metrics and history, run signed actions on a technician's authority, and receive change events, all without direct database access.
- **Value proposition:** one technician interface (the PSA) on top of a backend where everything that runs on an endpoint still traces to an offline key or a technician's hardware key.
- **Non-goals**
  - Creating or signing catalog definitions or scripts on the server; no `script.run`.
  - Shell without the technician's hardware key.
  - Policies, alerts and thresholds (roadmap P2).
  - MCP and AI features.
  - A web UI in this repo.
  - Inventory full-text search and cross-device metrics queries.
  - Multiple PSA tenants.
  - A second API version or GraphQL.

## Recommended Approach
**Approach C (ambitious), chosen by the user:** the full PSA-ready API from the balanced approach, plus the dev-test follow-ups (on-demand inventory scan, bulk actions with limits, ticket requests to the PSA, and an agent resource-budget check in CI).

**Shared foundations, in build order**
1. **Token classification.**
   - Every token is classified as app-only or user. An app token is accepted only for `RMM.Integration`; `RMM.Admin` and `RMM.Technician` require a user token. A token that looks like both is rejected.
   - Pin the tenant (`tid`) and token version v2.
   - Keep a server-side allowlist of PSA app IDs (`azp`/`appid`); the app role alone is not enough.
2. **Roles and scoping.**
   - `RMM.Admin` sees all clients.
   - `RMM.Technician` sees only the clients assigned in `msp.technician_client`.
   - `RMM.Integration` gets an explicit list of clients, never the service bypass. It cannot issue actions, open a shell or change trust.
   - Shell grant/open require the Technician or Admin role.
3. **On-behalf-of actions.**
   - The PSA exchanges the technician's token for one whose audience is the RMM.
   - RMM checks the technician's role, client scope and the catalog entry.
   - Audit records the technician's oid and name with `via=<psa appid>`.

## Alternatives Considered

| Approach | Strengths | Tradeoffs | Decision |
|---|---|---|---|
| A: Conservative read-only bridge (~5 phases) | Smallest attack surface; no outbound traffic; no stored secrets | Polling only; no PSA-run actions or metrics; meets 3 of the 6 decisions | Rejected |
| B: Balanced (~9 phases) | Meets all six decisions; reuses RLS, role and process patterns; no agent changes | First outbound traffic and stored secrets; leaves the dev-test follow-ups for later | Recommended by the Polymath; superseded |
| C: Ambitious (~13-14 phases) | B plus the dev-test follow-ups: on-demand scan, bulk actions, ticket requests, agent budget check | Agent change needs a signed rollout; bulk actions widen the blast radius; ticket requests reverse the data direction unless sent as events | **Chosen by the user** |

## Feature Scope

### MVP (this milestone)
- [ ] Token classification (app vs user), tenant pinning, PSA app allowlist, `RMM.Integration` role
- [ ] `RMM.Technician` enforced; per-technician client scoping from `msp.technician_client`; shell grant/open restricted to Technician/Admin
- [ ] Client and site upsert keyed by `psa_company_id` / `psa_site_id`
  - [ ] Idempotent PUT with version checks
  - [ ] Offboarding is `status=disabled`, never a hard delete
  - [ ] An explicit audited `offboard` call revokes the agents
- [ ] Device list and detail: typed inventory, volumes, inventory JSONB, agent version, status, last seen; filters by client/site/status/`updated_since`
- [ ] Device event timeline, action-run list, enrollment-token list and revoke
- [ ] Metrics query per device: window up to 30 days within retention, server-chosen buckets, at most 2,000 points, statement timeout, per-caller rate limit
- [ ] Catalog read (`GET /catalog`) and on-behalf-of action runs with technician audit
- [ ] Audit log read, scoped by client; reads of the audit log are themselves audited
- [ ] Webhooks
  - [ ] Subscription API; outbox rows written in the same transaction as the change
  - [ ] Separate `notify` server role delivers them
  - [ ] HMAC-SHA256 signing in the Standard Webhooks style
  - [ ] Retries with backoff, dead letters and replay
  - [ ] Encrypted per-subscription secrets with rotation
  - [ ] Egress guards
- [ ] Ticket requests to the PSA, as a `ticket.requested` webhook event (for example after an action fails or a device goes offline); the PSA creates the ticket
- [ ] On-demand inventory scan
  - [ ] The agent accepts the signed `Collect` command for inventory
  - [ ] API `POST /devices/{id}/inventory-scan`
  - [ ] Ships through a signed agent release
- [ ] Bulk actions: one signed definition on a filtered set of devices in one client
  - [ ] Hard cap per request
  - [ ] Dry-run preview
  - [ ] Explicit confirmation token
  - [ ] Staggered dispatch
  - [ ] One audit entry per device
- [ ] CI agent resource-budget check: fail if idle memory or inventory-scan CPU exceeds a set limit (baseline ~5.7 MB idle, under 0.5% CPU during a scan)
- [ ] OpenAPI contract check in CI (additive changes only within v1) and an end-to-end PSA simulator script

### Later
- [ ] Richer inventory: installed software, Windows update status, services, users
- [ ] `script.run` signed scripts and more building blocks (processes, registry)
- [ ] Policies, monitors, thresholds and alerts (roadmap P2)
- [ ] Per-technician webhook filtering
- [ ] Extra hostnames for the dev certificate (agents reaching a VM without a tunnel)
- [ ] Pin the TimescaleDB image version in the production env template (phase 12 review leftover)
- [ ] Size limit on downloading legacy unencrypted recordings (phase 11 review leftover)

## Experience / Workflow
1. An admin registers the PSA app in Entra, grants it `RMM.Integration`, and adds its app ID to the RMM allowlist.
2. The PSA syncs its companies and locations into the RMM with `PUT /api/v1/integration/clients/{psa_company_id}` and `.../sites/{psa_site_id}`, then creates enrollment tokens for new devices.
3. The PSA subscribes to webhooks: `device.*`, `action_run.*`, `enrollment_token.used`, `client.offboarded`, `ticket.requested`. Payloads are thin (id, type, resource URL); the PSA fetches details through the API.
4. A technician working a ticket in the PSA opens the device view. The PSA reads the device, inventory, metrics and timeline using its integration identity.
5. The technician runs a signed action, or triggers an on-demand scan. The PSA calls the API with the technician's on-behalf-of token; RMM checks their role and client scope and audits them by name.
6. For a fleet fix within one client, the technician previews a bulk action (dry run), confirms it with the returned confirmation token, and watches the per-device results arrive as webhooks.
7. Remote shell still happens through the technician's hardware key. The PSA can start the flow but cannot replace the co-signature.

## Technical Direction
- **API conventions**
  - All new paths are under `/api/v1/`.
  - Cursor paging with an opaque, HMAC-signed `(sort_key, id)`, `limit` capped at 200, and `next_cursor` in the response.
  - Filters use exact or prefix match only (`client_id`, `site_id`, `status`, `updated_since`).
  - The OpenAPI file in the repo is the contract; CI fails on removals or renames within v1.
- **Schema**
  - `psa_company_id` (unique) on `tenant.client` and `psa_site_id` on `tenant.site`.
  - New tables: `msp.webhook_subscription` (url, event types, encrypted secret reference, status, optional client_ids) and `tenant.webhook_outbox` (RLS by client_id). Each outbox row is written in the same transaction as its source change.
  - A bulk-action table with a dry-run snapshot and the confirmation token hash.
- **Webhook delivery**
  - A new `notify` server role, the only process allowed outbound network access.
  - HTTPS only; a hostname allowlist from configuration; the address is resolved once, checked against private, loopback, link-local and metadata ranges, and the connection is pinned to it.
  - No redirects, a 5-second timeout, and the response body is ignored.
  - Headers `webhook-id`, `webhook-timestamp` and `webhook-signature` (HMAC-SHA256 over `id.timestamp.body`). The PSA rejects timestamps more than 5 minutes off and remembers ids it has seen.
  - Secrets are 32 random bytes per subscription, shown once, and stored encrypted with a key that is not in the database. Rotation allows two valid secrets for 24 hours.
  - Retries use exponential backoff with jitter for about 24 hours, then dead-letter; dead letters can be listed and replayed. Delivery is at least once, ordered per resource by sequence number.
- **On-demand scan**
  - Enable the agent's existing `Collect` command body for inventory only, verified like any server-signed command.
  - Rate-limit per device, and coalesce with the regular inventory schedule.
  - Needs a signed agent release; the watchdog and updater path from milestone 1 delivers it.
- **Bulk actions**
  - Limited to one client per request, with a hard device cap (configurable, default 50).
  - A dry run returns the matching devices and a short-lived confirmation token; execution requires that token.
  - Dispatch is staggered; each device gets its own audited action run and result.
- **Resource budget**
  - A CI job runs the agent against the dev stack and samples its memory and CPU while idle and during an inventory scan.
  - It fails on regression beyond a set limit above the recorded baseline. A Linux agent can stand in for the trend; the Windows numbers come from a native runner if available.
- **Suggested phase outline** (14 phases; `/triad:plan` refines each):
  1. Token classification and PSA app allowlist
  2. Role enforcement and technician client scoping
  3. Client and site upsert and offboarding
  4. Device and inventory API
  5. Events, action runs and enrollment-token reads
  6. Metrics query API
  7. Catalog read and on-behalf-of actions
  8. Webhook schema, outbox and subscription API
  9. `notify` delivery service with egress guards
  10. Audit read API and ticket-request events
  11. On-demand inventory scan (agent and API)
  12. Bulk actions with dry run and confirmation
  13. Agent resource-budget CI check
  14. OpenAPI contract check and end-to-end PSA simulator

## Open Questions
1. **Which claims do the user's Entra tokens carry?** Is `idtyp` issued, and are tokens v1 or v2? Resolution: decode a real client-credentials token and a real OBO token during phase 1 research.
2. **Does the Integration identity see every client, or only clients with a `psa_company_id`?** Recommended: linked clients only. Resolution: a user decision at phase 2 planning.
3. **Who manages `msp.technician_client`: PSA sync or Admin?** If the PSA writes it, the signed technician list (shell scope) goes stale until an operator re-signs it offline. Resolution: a user decision; document the re-signing lag either way.
4. **What happens to data on offboarding?** Keep it until retention expires, or purge on request. Resolution: a user compliance decision at phase 3 planning.
5. **Where does the webhook secret encryption key live?** An environment file or a KMS. Resolution: follows the production deployment target, decided at phase 8 planning.
6. **When is a device considered offline (`device.offline`)?** Heartbeat timeout and hysteresis. Resolution: phase 8 research.
7. **Is a ticket request a webhook event or a direct PSA API call?** Recommended: a webhook event, so the RMM stores no PSA credentials and the PSA stays the source of truth. Resolution: the user confirms at phase 10 planning.
8. **What are the bulk-action limits?** The default cap of 50 devices and the stagger rate. Resolution: a user decision at phase 12 planning.
9. **Is the Autotask question in `docs/spec.md` settled in favour of the custom PSA?** Resolution: the user confirms, then close the question in the spec.

## Start Input
Milestone 2 for custom-rmm (an existing Legion project; milestone 1 "v1 backend", phases 1-13, is complete and archived): make the backend PSA-ready and close the dev-test follow-ups. Approach C, about 14 phases:
- Entra token classification (app vs user, pinned tenant, PSA app allowlist) with Admin, Technician and Integration roles, and technician client scoping from `msp.technician_client` (shell restricted to Technician/Admin)
- PSA-owned client and site upsert keyed by `psa_company_id`, with soft offboarding
- Read APIs for devices and inventory, device events, action runs, enrollment tokens, metrics (capped queries) and the audit log, with cursor pagination
- Catalog read and on-behalf-of action runs audited by technician
- HMAC-signed webhooks from an isolated, egress-guarded `notify` process with an outbox, retries and dead letters, including `ticket.requested` events
- An on-demand inventory scan through the signed `Collect` command, delivered in a signed agent release
- Bulk actions with dry run, confirmation token, device cap and staggered dispatch
- A CI agent resource-budget check
- An OpenAPI contract check and an end-to-end PSA simulator

All milestone 1 non-negotiables stand: no AI on endpoints; signed definitions only; the server never creates or signs; the agent connects outbound only; RLS with client_id; no n8n; no web UI here. Design: `.planning/explorations/2026-12-17-psa-ready-api-design.md`.
