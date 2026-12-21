# custom-rmm — Roadmap

## Phases

- [x] Phase 1: Token classification and PSA app allowlist (2 plans)
- [x] Phase 2: Role enforcement and technician client scoping (2 plans)
- [x] Phase 3: Client and site upsert with offboarding (2 plans)
- [x] Phase 4: Device and inventory API (2 plans)
- [x] Phase 5: Events, action-run and enrollment-token APIs (2 plans)
- [x] Phase 6: Metrics query API (2 plans)
- [x] Phase 7: Catalog read and on-behalf-of actions (2 plans)
- [x] Phase 8: Webhook subscriptions and outbox (2 plans)
- [x] Phase 9: notify delivery service with egress guards (3 plans)
- [x] Phase 10: Audit read API and ticket-request events (2 plans)
- [x] Phase 11: On-demand inventory scan (3 plans)
- [x] Phase 12: Bulk actions with dry run and confirmation (2 plans)
- [x] Phase 13: Agent resource-budget check in CI (2 plans)
- [x] Phase 14: API contract check and end-to-end PSA simulator (2 plans)
- [x] Phase 15: PSA integration prerequisites (2 plans)
- [ ] Phase 16: Real-time device presence and change events
- [ ] Phase 17: Shell rejection reason, SYSTEM or user shell, and key management
- [ ] Phase 18: Duplicate device handling

## Phase Details

### Phase 1: Token classification and PSA app allowlist
**Goal**: Every bearer token is classified as app-only or user, pinned to the tenant and v2, and the PSA app is admitted only by allowlisted app id with the RMM.Integration role
**Requirements**: REQ-01
**Recommended Agents**: engineering-security-engineer, engineering-backend-architect
**Success Criteria**:
- [ ] App tokens with RMM.Integration from an allowlisted app id are accepted; unlisted app ids are rejected
- [ ] App tokens are rejected on Admin/Technician routes and user tokens on Integration routes; ambiguous tokens are rejected
- [ ] Tests cover wrong tenant, v1 tokens and missing claims
**Plans**: 2

### Phase 2: Role enforcement and technician client scoping
**Goal**: RMM.Technician is enforced and technicians see only their assigned clients, using the same msp.technician_client table that feeds the signed technician list; shell is Technician/Admin only
**Requirements**: REQ-02
**Recommended Agents**: engineering-security-engineer, engineering-backend-architect
**Success Criteria**:
- [ ] A technician token cannot read or act on an unassigned client (RLS-backed tests)
- [ ] Shell grant/open reject Integration and role-less tokens
- [ ] Integration scope is an explicit client list, never the service bypass
**Plans**: 2

### Phase 3: Client and site upsert with offboarding
**Goal**: The PSA creates and updates clients and sites idempotently by its own ids, and offboards clients without deleting data
**Requirements**: REQ-03
**Recommended Agents**: engineering-backend-architect
**Success Criteria**:
- [ ] Repeated PUTs are idempotent; version conflicts return 409/412
- [ ] A disabled client blocks new enrollment tokens and actions
- [ ] Offboard revokes the client's agents and is audited
**Plans**: 2

### Phase 4: Device and inventory API
**Goal**: The PSA and technicians can list and read devices with full inventory through scoped, cursor-paginated endpoints
**Requirements**: REQ-04
**Recommended Agents**: engineering-backend-architect, testing-api-tester
**Success Criteria**:
- [ ] Device list filters by client, site, status and updated_since with signed cursors and limit <= 200
- [ ] Device detail returns typed inventory, volumes, inventory JSONB and agent version
- [ ] Cross-client reads are impossible under every role
**Plans**: 2

### Phase 5: Events, action-run and enrollment-token APIs
**Goal**: Device history, action-run history and enrollment tokens are readable (and tokens revocable) with the same conventions
**Requirements**: REQ-05
**Recommended Agents**: engineering-backend-architect, testing-api-tester
**Success Criteria**:
- [ ] Device event timeline and action-run list paginate and scope correctly
- [ ] Enrollment tokens can be listed and revoked; a revoked token cannot enroll
**Plans**: 2

### Phase 6: Metrics query API
**Goal**: Per-device metric series are queryable with hard limits that protect the database
**Requirements**: REQ-06
**Recommended Agents**: engineering-backend-architect, testing-performance-benchmarker
**Success Criteria**:
- [ ] Windows over 30 days or beyond retention are rejected; buckets come from a fixed set; responses never exceed 2000 points
- [ ] Queries run under a statement timeout and a per-caller rate limit
- [ ] Reads go through the client-scoped metrics view
**Plans**: 2

### Phase 7: Catalog read and on-behalf-of actions
**Goal**: Technicians in the PSA run signed catalog actions with their own authority via OBO tokens, audited by name
**Requirements**: REQ-07
**Recommended Agents**: engineering-security-engineer, engineering-backend-architect
**Success Criteria**:
- [ ] Catalog read lists signed definitions without exposing anything signable
- [ ] An OBO technician token runs an action only within the technician's client scope; the Integration identity cannot
- [ ] Audit records technician oid and name with via=<psa appid>
**Plans**: 2

### Phase 8: Webhook subscriptions and outbox
**Goal**: Subscriptions are managed through the API and every relevant change writes a client-scoped outbox row in the same transaction
**Requirements**: REQ-09
**Recommended Agents**: engineering-backend-architect, engineering-security-engineer
**Success Criteria**:
- [ ] Subscription create/rotate/delete is admin-only and audited; the secret is shown once and stored encrypted
- [ ] device.*, action_run.*, enrollment_token.used and client.offboarded changes produce outbox rows atomically
- [ ] Payloads carry only id, type and resource URL
**Plans**: 2

### Phase 9: notify delivery service with egress guards
**Goal**: A separate notify process signs and delivers webhooks reliably, and is the only server process allowed outbound connections
**Requirements**: REQ-10
**Recommended Agents**: engineering-security-engineer, engineering-infrastructure-devops
**Success Criteria**:
- [ ] Deliveries carry valid Standard Webhooks signatures; dual secrets work during rotation
- [ ] Retries back off to dead-letter after ~24h; dead letters can be listed and replayed
- [ ] Non-HTTPS, non-allowlisted, private, loopback, link-local and metadata targets and redirects are refused (tests)
- [ ] Compose and production profiles give egress only to notify
**Plans**: 3

### Phase 10: Audit read API and ticket-request events
**Goal**: Audit events are queryable per client, and failures that need a human become ticket.requested webhooks for the PSA
**Requirements**: REQ-08, REQ-11
**Recommended Agents**: engineering-backend-architect, engineering-security-engineer
**Success Criteria**:
- [ ] Audit read is scoped and paginated; each audit read is itself audited
- [ ] A failed action run and a device going offline emit ticket.requested with a resource URL
- [ ] No PSA credentials are stored anywhere in RMM
**Plans**: 2

### Phase 11: On-demand inventory scan
**Goal**: Technicians can trigger a fresh inventory from the PSA through a signed Collect command, delivered in a signed agent release
**Requirements**: REQ-12
**Recommended Agents**: engineering-senior-developer, testing-qa-verification-specialist
**Success Criteria**:
- [ ] The agent accepts Collect for inventory only, verified like any server-signed command, rate-limited per device
- [ ] POST /devices/{id}/inventory-scan updates inventory_at within seconds end to end
- [ ] Release build and update path verified; resource use stays within budget
**Plans**: 3

### Phase 12: Bulk actions with dry run and confirmation
**Goal**: One signed action can run across a filtered set of a client's devices safely
**Requirements**: REQ-13
**Recommended Agents**: engineering-backend-architect, engineering-security-engineer
**Success Criteria**:
- [ ] Dry run returns the matching devices and a short-lived confirmation token; execution without it fails
- [ ] Requests over the device cap or spanning clients are rejected
- [ ] Dispatch is staggered and each device gets its own audited action run
**Plans**: 2

### Phase 13: Agent resource-budget check in CI
**Goal**: CI fails if the agent's idle memory or inventory-scan CPU regresses beyond the budget
**Requirements**: REQ-14
**Recommended Agents**: testing-performance-benchmarker, engineering-infrastructure-devops
**Success Criteria**:
- [ ] A CI job samples agent memory and CPU idle and during a scan and records the numbers as an artifact
- [ ] The job fails above the configured margin over baseline and passes on current code
**Plans**: 2

### Phase 14: API contract check and end-to-end PSA simulator
**Goal**: The OpenAPI contract is protected against breaking changes and a simulator proves the whole PSA flow
**Requirements**: REQ-15
**Recommended Agents**: testing-api-tester, testing-qa-verification-specialist
**Success Criteria**:
- [ ] CI fails on removed or renamed paths, fields or enum values within v1
- [ ] The simulator syncs a client and site, enrolls an agent, reads device data, runs an OBO action and verifies a signed webhook end to end
**Plans**: 2

### Phase 15: PSA integration prerequisites
**Goal**: The RMM-side changes the PSA's RMM tab integration needs before it starts (PSA milestone 6): the PSA app can read action runs for its linked clients, the PSA can write technician-to-client scoping, and the Entra token shapes the PSA will send are proven accepted
**Requirements**: REQ-16
**Design**: custom-psa-nolegion .planning/explorations/2026-12-18-rmm-tab-integration-design.md (approach B, phase 0)
**Recommended Agents**: engineering-security-engineer, engineering-backend-architect, testing-api-tester
**Success Criteria**:
- [ ] `GET /api/v1/action-runs/{id}` accepts an app token with RMM.Integration for runs on linked, active clients (matching `list_action_runs`), and still refuses runs on other clients
- [ ] A new Integration-only endpoint sets a technician's client list (replace semantics, add and remove) using `msp.technician_client`; it is audited, scoped to linked clients, and rejects unknown clients
- [ ] Tests prove the token shapes the PSA will send are accepted: app-only (RMM.Integration, allowlisted azp) and on-behalf-of user tokens (Technician/Admin, `scp`, `idtyp`, v2) issued to the PSA app; app tokens with a wrong azp, tenant or version are refused (user tokens are not azp-allowlisted: owner decision)
- [ ] `docs/openapi.json` regenerated (additive only) and the PSA simulator covers the new endpoint
**Plans**: 2

### Phase 16: Real-time device presence and change events
**Goal**: Device online/offline status changes within seconds, and the PSA is told about device and action-run changes as they happen.
**Requirements**: REQ-17
**Design**: .planning/BACKLOG.md FR-1 (with the PSA's FR-1)
**Recommended Agents**: engineering-backend-architect, engineering-infrastructure-devops, testing-api-tester
**Success Criteria**:
- [ ] Stopping an agent marks its device offline within about 10 s from NATS disconnect events; restarting marks it online within about 10 s; a half-open connection still goes offline through the existing 5-minute sweep
- [ ] Signed webhooks are emitted for `device.online`, `device.offline`, `device.updated` and `action_run.updated`, each carrying device id, client id, a monotonic change sequence and a timestamp, so duplicates and reordering are safe for the receiver
- [ ] Events are scoped per client like the existing webhooks, audited, and covered by tests; `docs/openapi.json` stays additive
- [ ] The dev NATS public URL is configurable from `deploy/.env` (no longer hard-coded to localhost)
**Plans**: TBD

### Phase 17: Shell rejection reason, SYSTEM or user shell, and key management
**Goal**: A rejected shell tells the technician why; Windows shells can run as SYSTEM or the signed-in user; technicians can see and remove their own hardware keys.
**Requirements**: REQ-18
**Design**: issues #16 and #18; .planning/BACKLOG.md FR-5
**Recommended Agents**: engineering-security-engineer, engineering-backend-architect
**Success Criteria**:
- [ ] A shell the agent rejects during grant verification (e.g. `unknown_tech`) ends the relay with `{"type":"closed","reason":...}` carrying the reason, with no race against the browser connecting (issue #16)
- [ ] The shell grant carries a `run_as` choice (`system` or `user`); the Windows agent opens the user shell in the active console session via the user's token, refuses `user` when no one is signed in, and the choice is in the grant, the audit and the recording; a SYSTEM shell may require a stricter role
- [ ] `GET /api/v1/technicians/me/credentials` lists the caller's keys (no key material) and `DELETE /api/v1/technicians/me/credentials/{id}` removes one, audited (issue #18)
- [ ] Tests cover each; `docs/openapi.json` regenerated (additive)
**Plans**: TBD

### Phase 18: Duplicate device handling
**Goal**: A re-enrolled machine does not leave duplicate device rows.
**Requirements**: REQ-19
**Design**: .planning/BACKLOG.md FR-2
**Recommended Agents**: engineering-backend-architect, testing-api-tester
**Success Criteria**:
- [ ] A held device that matches an existing one (`possible_clone_of`) can be merged into the original: history, inventory and the new agent move to the original and the duplicate row goes away; audited
- [ ] A stale device with no live agent can be removed (or archived) and drops out of the default device list
- [ ] Device change events let the PSA keep one asset per physical device after a merge; tests cover merge and removal
**Plans**: TBD

## Milestones

### Milestone 1: v1 backend
- **Phases**: 0-0
- **Goal**: A security-first RMM backend and Windows agent: signed catalog actions and scripts only, outbound-only agent, tenant-isolated Postgres, installer and production deployment profile.
- **Status**: Archived
- **Completed**: 2026-12-17

### Milestone 2: PSA integration API
- **Phases**: 1-15
- **Goal**: The API surface the PSA needs: token classification and role scoping, client/site upsert and offboarding, device, event, action-run, metrics, catalog and on-behalf-of action APIs, signed webhooks with the notify service, audit, scans, bulk actions and the PSA prerequisites.
- **Status**: Archived
- **Completed**: 2026-12-21

### Milestone 3: Real-time, shell and device hygiene
- **Phases**: 16-18
- **Goal**: Real-time device presence and change events, shell rejection reasons, SYSTEM-or-user shells, hardware-key listing and removal, and duplicate device handling. Serves PSA milestone 8.
- **Status**: Planned

## Progress

| Phase | Plans | Completed | Status |
|-------|-------|-----------|--------|
| 1 | 2 | 2 | Complete (Archived) |
| 2 | 2 | 2 | Complete (Archived) |
| 3 | 2 | 2 | Complete (Archived) |
| 4 | 2 | 2 | Complete (Archived) |
| 5 | 2 | 2 | Complete (Archived) |
| 6 | 2 | 2 | Complete (Archived) |
| 7 | 2 | 2 | Complete (Archived) |
| 8 | 2 | 2 | Complete (Archived) |
| 9 | 4 | 4 | Complete (Archived) |
| 10 | 2 | 2 | Complete (Archived) |
| 11 | 3 | 3 | Complete (Archived) |
| 12 | 2 | 2 | Complete (Archived) |
| 13 | 2 | 2 | Complete (Archived) |
| 14 | 3 | 3 | Complete (Archived) |
| 15 | 2 | 2 | Complete (Archived) |
| 16 | TBD | 0 | Not started |
| 17 | TBD | 0 | Not started |
| 18 | TBD | 0 | Not started |
