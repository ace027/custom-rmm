---
phase: 08-webhook-subscriptions-and-outbox
compacted: 2026-12-17
original_summaries: [08-01-SUMMARY.md, 08-02-SUMMARY.md]
requirements_satisfied: [REQ-09]
---

# Phase 8: Webhook subscriptions and outbox — Compacted Summary

## Deliverables
- 08-01 Webhook schema, outbox triggers and repository (Complete): crates/rmm-db/migrations/0012_webhooks.sql, crates/rmm-db/src/lib.rs, crates/rmm-db/src/webhooks.rs, crates/rmm-db/tests/webhooks.rs
- 08-02 Admin subscription API with encrypted secrets (Complete): crates/rmm-api/src/lib.rs, crates/rmm-api/src/state.rs, crates/rmm-api/src/webhooks.rs, crates/rmm-api/tests/webhooks.rs, crates/rmm-server/src/api.rs, docs/openapi.json

## Decisions
- 08-01: The outbox has two policies. SELECT uses scope() or (is_service() and rmm_service membership), like the other tenant tables. INSERT uses WITH CHECK (true). A si
- 08-01: Device events fire only when status, hostname, site_id or inventory_hash changes (IS DISTINCT FROM).
- 08-01: action_run.finished fires on any change to a non-queued status.
- 08-02: `webhook_key` is `Option<Arc<WebhookKey>>` rather than `Option<Arc<Key>>`. `WebhookKey` is a newtype around `Key` with a redacted `Debug`, because `AppState` de
- 08-02: `seal_secret` returns `Result<(ct, nonce), aead::Error>` rather than a bare tuple, because unwrap is denied by the lints.
- 08-02: The 503 key check runs before body validation, so a missing key answers 503 even for a bad body.

## Conventions and Open Questions
- 08-01 convention: Phase 9 reads the outbox with webhooks::outbox_after(tx, after_id, limit). rmm_api has SELECT on tenant.webhook_outbox. Under a Service scope the reader must be
- 08-01 convention: Subscription rows keep secret_ct and secret_nonce in the table. SubscriptionRow never exposes them, so notify must read the secret columns itself.
- 08-01 convention: rotate_secret keeps the previous secret until now()+ttl. Phase 8-02 passes 86400.
- 08-02 convention: Phase 9 notify reads `state.webhook_key` as `Option<Arc<WebhookKey>>`. The inner `Key` is `.0` (`WebhookKey` has no `Deref`).
- 08-02 convention: Use `rmm_api::webhooks::open_secret(key, sub_id, ct, nonce)`. AAD is the subscription id bytes and the nonce is 24 bytes.
- 08-02 convention: Previous-secret columns (`prev_secret_ct`, `prev_secret_nonce`, `prev_expires_at`) are sealed the same way, with the same subscription id as AAD.

## Files Modified
| File | Change |
|------|--------|
| `crates/rmm-db/migrations/0012_webhooks.sql` | 08-01: Webhook schema, outbox triggers and repository |
| `crates/rmm-db/src/lib.rs` | 08-01: Webhook schema, outbox triggers and repository |
| `crates/rmm-db/src/webhooks.rs` | 08-01: Webhook schema, outbox triggers and repository |
| `crates/rmm-db/tests/webhooks.rs` | 08-01: Webhook schema, outbox triggers and repository |
| `crates/rmm-api/src/lib.rs` | 08-02: Admin subscription API with encrypted secrets |
| `crates/rmm-api/src/state.rs` | 08-02: Admin subscription API with encrypted secrets |
| `crates/rmm-api/src/webhooks.rs` | 08-02: Admin subscription API with encrypted secrets |
| `crates/rmm-api/tests/webhooks.rs` | 08-02: Admin subscription API with encrypted secrets |
| `crates/rmm-server/src/api.rs` | 08-02: Admin subscription API with encrypted secrets |
| `docs/openapi.json` | 08-02: Admin subscription API with encrypted secrets |

## Verification
- 08-01 (REQ-09): 4/4 verification commands passed
- 08-02 (REQ-09): 6/6 verification commands passed

## Agents
- 08-01: engineering-backend-architect
- 08-02: engineering-security-engineer
