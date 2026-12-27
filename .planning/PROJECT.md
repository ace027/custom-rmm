# custom-rmm

## What This Is
Security-first RMM backend as a Rust Cargo workspace with a Windows agent, watchdog/updater, session helper, server (API, ingest, NATS auth callout, results, migrations) and a YubiKey signing CLI. Milestone 1 (v1 backend, 13 phases) is complete and archived (.planning/milestones/MILESTONE-1.md). Milestone 2 makes the backend PSA-ready: the user's own PSA becomes the technician interface through Entra-authenticated APIs, on-behalf-of actions and signed webhooks, plus the dev-test follow-ups (on-demand scan, bulk actions, agent resource budget). Design: .planning/explorations/2026-12-17-psa-ready-api-design.md.

## Core Value
One technician interface (the PSA) on a backend where everything that executes on an endpoint still traces to an offline root key and a YubiKey touch, or, for remote shells, to the technician's own hardware key.

## Who It's For
The user's own PSA (integration identity and technician-facing interface), technicians working inside the PSA, and the MSP admin as signing-key custodian.

## Requirements

### Validated
(None yet — ship to validate)

### Active
- REQ-01: Entra token classification: app-only vs user tokens (idtyp/scp), tenant (tid) and v2 pinning, a server-side allowlist of PSA app ids (azp/appid), and an RMM.Integration role accepted only on app tokens; Admin and Technician only on user tokens
- REQ-02: RMM.Technician enforced; technicians scoped server-side to clients in msp.technician_client (Admin sees all; Integration gets an explicit client list, never the service bypass); shell grant/open restricted to Technician/Admin
- REQ-03: PSA-owned client and site upsert (idempotent PUT keyed by psa_company_id / psa_site_id with version checks); offboarding is status=disabled (blocks tokens and actions) plus an explicit audited offboard that revokes agents; no hard delete
- REQ-04: Device list and detail API (typed inventory, volumes, inventory JSONB, agent version, status, last seen) with client/site/status/updated_since filters and HMAC-signed cursor pagination (limit <= 200)
- REQ-05: APIs for the device event timeline, action-run listing, and enrollment-token list and revoke, with the same pagination and scoping
- REQ-06: Per-device metrics query API: window <= 30 days within retention, server-chosen buckets, <= 2000 points, statement timeout, per-caller rate limit
- REQ-07: Catalog read API and on-behalf-of action runs: the PSA forwards the technician's OBO token; RMM checks role, client scope and catalog entry; audit records technician oid/name and via=<psa appid>; the Integration identity cannot run actions
- REQ-08: Audit log read API scoped by client; audit-log reads are themselves audited
- REQ-09: Webhook subscriptions (msp.webhook_subscription) and a client-scoped outbox (tenant.webhook_outbox) written in the same transaction as the source change; thin payloads (id, type, resource URL)
- REQ-10: A separate notify server role that alone has egress: HMAC-SHA256 Standard Webhooks signatures, per-subscription secrets encrypted with a key outside the DB and 24h dual-secret rotation, exponential backoff retries, dead letters with list/replay, HTTPS-only allowlisted hosts with resolve-once private-range checks, no redirects, 5 s timeout
- REQ-11: ticket.requested webhook events (e.g. action failed, device offline) that the PSA turns into tickets; the RMM stores no PSA credentials
- REQ-12: On-demand inventory scan: the agent accepts the signed Collect command for inventory (rate-limited, coalesced with the schedule), POST /devices/{id}/inventory-scan, delivered in a signed agent release
- REQ-13: Bulk actions on one client: dry-run preview, short-lived confirmation token, configurable device cap (default 50), staggered dispatch, one audited action run per device
- REQ-14: CI agent resource-budget check failing on idle memory or inventory-scan CPU regression beyond a set margin over the recorded baseline (~5.7 MB idle, <0.5% CPU during scan on Windows)
- REQ-15: OpenAPI contract check in CI (additive-only within v1) and an end-to-end PSA simulator script exercising sync, reads, OBO actions and webhook receipt
- REQ-16: PSA integration prerequisites: app read of single action runs on linked clients, an Integration-only technician-to-client scoping endpoint, and tests proving the PSA's app-only and on-behalf-of token shapes are accepted
- REQ-17: Real-time device presence (NATS connect/disconnect within seconds, sweep as fallback) and device/action-run change webhooks; dev NATS public URL configurable
- REQ-18: Shell and key management: the agent's shell rejection reason reaches the browser; Windows shells open as SYSTEM or the signed-in user; technicians list and remove their own hardware keys
- REQ-19: Duplicate device handling: merge a held duplicate into the original, remove stale devices, audited

### Out of Scope
- Signing catalog definitions or scripts on the server (unsigned drafts are kept there; `script.run` was out of scope here and came with FR-4, see BACKLOG.md)
- Shell without the technician's hardware-key co-signature, or via the PSA app identity
- Any RMM write into the PSA with stored PSA credentials (ticket requests are webhook events)
- Policies, monitors, thresholds and alerts (product roadmap P2)
- AI gateway, MCP, diagnosis features
- Web UI (separate project; this repo exposes OpenAPI)
- Inventory full-text search and cross-device metrics queries
- Richer inventory (installed software, patches, services, users): next milestone
- Multiple PSA tenants; a second API version or GraphQL
- n8n anywhere

## Constraints
- Rust stable (toolchain pinned 1.97.0); tokio, axum, sqlx 0.9 offline mode, utoipa, async-nats websockets, windows-rs
- No AI on endpoints; agent executes only signed catalog actions, signed scripts and co-signed shells
- The server can invoke signed definitions but never create them; it holds no signing key
- Agent connects outbound only: NATS over WebSocket, TLS 443
- No obfuscation, packers or -EncodedCommand; prefer OS APIs over shelling out
- Postgres + TimescaleDB with RLS; client_id on every tenant table (msp.* tables are the documented exception)
- Technician and PSA auth via Entra ID; no RMM-issued API keys
- Only the notify role may make outbound network connections from the server
- Windows binaries link the C runtime statically (CI-enforced)
- Windows 10 1809+ / Server 2019+ for the agent
- Quality and security gates over speed; no fixed deadline

## Key Decisions

| Decision | Rationale | Outcome |
|----------|-----------|---------|
| Milestone 2 follows Approach C from the 2026-12-17 design exploration | User choice: full PSA-ready API plus dev-test follow-ups (on-demand scan, bulk actions, ticket events, resource budget) | Pending |
| PSA authenticates as an Entra app-only identity with an RMM.Integration app role | Reuses the existing Entra validator; no secrets stored in RMM; revocable in Entra | Pending |
| The PSA is the source of truth for clients and sites, keyed by psa_company_id / psa_site_id | One owner avoids two-way sync conflicts; spec already anticipates client.psa_company_id | Pending |
| Actions from the PSA run on the technician's authority via on-behalf-of tokens | RMM verifies the technician's role and client scope and audits them by name; the PSA app identity can read and sync but not act | Pending |
| Change notification by HMAC-signed webhooks from an isolated notify process | Near real-time for the PSA; egress confined to one role with SSRF guards; thin payloads keep authorization on the API | Pending |
| Ticket requests are webhook events, not RMM calls into the PSA | RMM stores no PSA credentials and the PSA stays the source of truth | Pending |
| Token classification and technician scoping come before any new endpoint | Today RMM.Technician is unchecked and shell grant/open accept any valid token | Pending |
| Carried from milestone 1: offline root key, YubiKey signing, deterministic CBOR envelopes, NATS auth callout, RLS via client_id, metrics behind scoped views, WebAuthn hardware-only shell co-sign | Milestone 1 architecture and non-negotiables; see .planning/milestones/MILESTONE-1.md | Pending |

## Architecture Influences
Shared crates (proto <- trust <- recipe) used by agent and server; agent core behind a Platform trait; server binary with api/ingest/authd/results/migrate roles as separate processes and DB roles, plus a new notify role for webhook egress. RLS scoping through begin_scoped (rmm.client_ids or service bypass). New: token classification in rmm-api auth, Integration/Technician/Admin scopes mapped to client lists, an outbox written in source transactions, cursor-paginated read APIs, and the agent's Collect command for on-demand inventory. OpenAPI (utoipa) is the PSA's contract.

---
*Last updated: 2026-12-17 after initialization*
