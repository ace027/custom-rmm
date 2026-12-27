//! Webhook subscriptions and the read side of the transactional outbox.

use sqlx::postgres::PgRow;
use sqlx::types::chrono::{DateTime, Utc};
use sqlx::types::{JsonValue, Uuid};
use sqlx::{Row, query};

use crate::repo::{Result, Tx};

/// Event types a subscription may name (besides prefix wildcards like `device.*`).
pub const EVENT_TYPES: &[&str] = &[
    "device.created",
    "device.updated",
    "device.offline",
    "device.online",
    "device.updates_changed",
    "patch_run.finished",
    "action_run.queued",
    "action_run.updated",
    "action_run.finished",
    "enrollment_token.used",
    "client.offboarded",
    "ticket.requested",
];

/// A subscription to insert; the secret is already encrypted.
#[derive(Debug, Clone)]
pub struct NewSubscription {
    /// Subscription id (also the secret's AAD).
    pub id: Uuid,
    /// Delivery URL.
    pub url: String,
    /// Event types or prefix wildcards.
    pub event_types: Vec<String>,
    /// Client filter; `None` means all clients.
    pub client_ids: Option<Vec<Uuid>>,
    /// Encrypted secret.
    pub secret_ct: Vec<u8>,
    /// Secret nonce.
    pub secret_nonce: Vec<u8>,
    /// Creating actor.
    pub created_by: String,
}

/// A subscription as listed; carries no secret bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubscriptionRow {
    /// Subscription id.
    pub id: Uuid,
    /// Delivery URL.
    pub url: String,
    /// Event types or prefix wildcards.
    pub event_types: Vec<String>,
    /// Client filter; `None` means all clients.
    pub client_ids: Option<Vec<Uuid>>,
    /// `active` or `deleted`.
    pub status: String,
    /// Creation time.
    pub created_at: DateTime<Utc>,
    /// Creating actor.
    pub created_by: String,
    /// Last change.
    pub updated_at: DateTime<Utc>,
    /// Whether a previous secret is still stored.
    pub has_prev_secret: bool,
    /// When the previous secret stops being valid.
    pub prev_expires_at: Option<DateTime<Utc>>,
}

/// One outbox row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboxRow {
    /// Delivery order key.
    pub id: i64,
    /// Webhook id.
    pub event_id: Uuid,
    /// Owning client.
    pub client_id: Uuid,
    /// Event type.
    pub event_type: String,
    /// `device`, `action_run`, `enrollment_token` or `client`.
    pub resource_type: String,
    /// Resource identifier.
    pub resource_id: String,
    /// When the event was recorded.
    pub created_at: DateTime<Utc>,
}

/// Insert a subscription.
pub async fn insert_subscription(tx: &mut Tx<'_>, s: NewSubscription) -> Result<()> {
    query(
        "insert into msp.webhook_subscription
           (id, url, event_types, client_ids, secret_ct, secret_nonce, created_by)
         values ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(s.id)
    .bind(s.url)
    .bind(s.event_types)
    .bind(s.client_ids)
    .bind(s.secret_ct)
    .bind(s.secret_nonce)
    .bind(s.created_by)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

fn subscription_row(r: &PgRow) -> Result<SubscriptionRow> {
    Ok(SubscriptionRow {
        id: r.try_get("id")?,
        url: r.try_get("url")?,
        event_types: r.try_get("event_types")?,
        client_ids: r.try_get("client_ids")?,
        status: r.try_get("status")?,
        created_at: r.try_get("created_at")?,
        created_by: r.try_get("created_by")?,
        updated_at: r.try_get("updated_at")?,
        has_prev_secret: r.try_get("has_prev_secret")?,
        prev_expires_at: r.try_get("prev_expires_at")?,
    })
}

/// Active subscriptions, oldest first.
pub async fn list_subscriptions(tx: &mut Tx<'_>) -> Result<Vec<SubscriptionRow>> {
    let rows = query(
        "select id, url, event_types, client_ids, status, created_at, created_by, updated_at,
                prev_secret_ct is not null as has_prev_secret, prev_expires_at
         from msp.webhook_subscription where status = 'active'
         order by created_at, id",
    )
    .fetch_all(&mut **tx)
    .await?;
    rows.iter().map(subscription_row).collect()
}

/// Replace the secret; the current one is kept as previous for `prev_ttl_secs`.
/// False if the subscription is unknown or deleted.
pub async fn rotate_secret(
    tx: &mut Tx<'_>,
    id: Uuid,
    ct: Vec<u8>,
    nonce: Vec<u8>,
    prev_ttl_secs: i64,
) -> Result<bool> {
    let res = query(
        "update msp.webhook_subscription
         set prev_secret_ct = secret_ct, prev_secret_nonce = secret_nonce,
             prev_expires_at = now() + make_interval(secs => $4::float8),
             secret_ct = $2, secret_nonce = $3, updated_at = now()
         where id = $1 and status = 'active'",
    )
    .bind(id)
    .bind(ct)
    .bind(nonce)
    .bind(prev_ttl_secs as f64)
    .execute(&mut **tx)
    .await?;
    Ok(res.rows_affected() == 1)
}

/// Soft delete; false if unknown or already deleted.
pub async fn delete_subscription(tx: &mut Tx<'_>, id: Uuid) -> Result<bool> {
    let res = query(
        "update msp.webhook_subscription set status = 'deleted', updated_at = now()
         where id = $1 and status = 'active'",
    )
    .bind(id)
    .execute(&mut **tx)
    .await?;
    Ok(res.rows_affected() == 1)
}

/// Outbox rows with `id > after_id`, in id order.
pub async fn outbox_after(tx: &mut Tx<'_>, after_id: i64, limit: i64) -> Result<Vec<OutboxRow>> {
    let rows = query(
        "select id, event_id, client_id, event_type, resource_type, resource_id, created_at
         from tenant.webhook_outbox where id > $1 order by id limit $2",
    )
    .bind(after_id)
    .bind(limit)
    .fetch_all(&mut **tx)
    .await?;
    rows.iter()
        .map(|r| {
            Ok(OutboxRow {
                id: r.try_get("id")?,
                event_id: r.try_get("event_id")?,
                client_id: r.try_get("client_id")?,
                event_type: r.try_get("event_type")?,
                resource_type: r.try_get("resource_type")?,
                resource_id: r.try_get("resource_id")?,
                created_at: r.try_get("created_at")?,
            })
        })
        .collect()
}

/// API path of the resource an event refers to.
pub fn resource_url(resource_type: &str, resource_id: &str) -> String {
    let base = match resource_type {
        "device" => "/api/v1/devices",
        "action_run" => "/api/v1/action-runs",
        "patch_run" => "/api/v1/patch-runs",
        "enrollment_token" => "/api/v1/enrollment-tokens",
        _ => "/api/v1/integration/clients",
    };
    format!("{base}/{resource_id}")
}

/// Thin webhook payload: id, type, ordering key, time and the resource reference.
pub fn event_payload(row: &OutboxRow) -> JsonValue {
    let text = |s: String| JsonValue::String(s);
    let mut data = Default::default();
    let mut top = Default::default();
    insert(&mut data, "id", text(row.resource_id.clone()));
    insert(&mut data, "client_id", text(row.client_id.to_string()));
    insert(
        &mut data,
        "url",
        text(resource_url(&row.resource_type, &row.resource_id)),
    );
    insert(&mut top, "id", text(row.event_id.to_string()));
    insert(&mut top, "type", text(row.event_type.clone()));
    insert(&mut top, "seq", JsonValue::from(row.id));
    insert(
        &mut top,
        "occurred_at",
        text(row.created_at.format("%Y-%m-%dT%H:%M:%S%.6fZ").to_string()),
    );
    insert(&mut top, "data", JsonValue::Object(data));
    JsonValue::Object(top)
}

fn insert(m: &mut impl Extend<(String, JsonValue)>, k: &str, v: JsonValue) {
    m.extend([(k.to_owned(), v)]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row() -> OutboxRow {
        OutboxRow {
            id: 1,
            event_id: Uuid::from_u128(7),
            client_id: Uuid::from_u128(8),
            event_type: "client.offboarded".into(),
            resource_type: "client".into(),
            resource_id: "C1".into(),
            created_at: DateTime::from_timestamp(0, 0).unwrap_or_default(),
        }
    }

    #[test]
    fn urls() {
        assert_eq!(resource_url("device", "d"), "/api/v1/devices/d");
        assert_eq!(resource_url("action_run", "a"), "/api/v1/action-runs/a");
        assert_eq!(resource_url("patch_run", "p"), "/api/v1/patch-runs/p");
        assert_eq!(
            resource_url("enrollment_token", "t"),
            "/api/v1/enrollment-tokens/t"
        );
        assert_eq!(
            resource_url("client", "C1"),
            "/api/v1/integration/clients/C1"
        );
    }

    #[test]
    fn payload_has_only_thin_keys() {
        let p = event_payload(&row());
        let mut keys: Vec<_> = p
            .as_object()
            .map(|o| o.keys().cloned().collect())
            .unwrap_or_default();
        keys.sort();
        assert_eq!(keys, ["data", "id", "occurred_at", "seq", "type"]);
        assert_eq!(p["seq"], 1);
        assert_eq!(p["occurred_at"], "1970-01-01T00:00:00.000000Z");
        assert_eq!(p["data"]["url"], "/api/v1/integration/clients/C1");
        assert_eq!(p["data"]["client_id"], Uuid::from_u128(8).to_string());
        assert_eq!(p["data"].as_object().map(|o| o.len()), Some(3));
    }
}
