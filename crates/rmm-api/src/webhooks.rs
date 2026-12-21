//! Admin webhook subscription routes. Signing secrets are 32 random bytes,
//! shown once as `whsec_<base64>` and stored sealed with XChaCha20-Poly1305
//! under the key in `RMM_WEBHOOK_KEY_FILE` (AAD = subscription id).

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use chacha20poly1305::aead::{Aead, Error as AeadError, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use rand::TryRng;
use rmm_db::scope::{Scope, begin_scoped};
use rmm_db::webhooks::{self as db, EVENT_TYPES, NewSubscription, SubscriptionRow};
use rmm_db::{delivery, repo};
use serde::{Deserialize, Serialize};
use sqlx::types::Uuid;
use utoipa::ToSchema;
use zeroize::Zeroizing;

use crate::auth::{Admin, RequireRole};
use crate::recording_crypto::Key;
use crate::state::AppState;
use crate::{ApiError, ErrorBody};

const NONCE_LEN: usize = 24;
/// How long the previous secret stays valid after a rotation.
const PREV_TTL_SECS: i64 = 24 * 60 * 60;
const SCOPE: Scope = Scope::Service("admin-webhooks");

/// Seal a secret for subscription `sub_id`; returns `(ciphertext, nonce)`.
pub fn seal_secret(
    key: &Key,
    sub_id: Uuid,
    secret: &[u8; 32],
) -> Result<(Vec<u8>, Vec<u8>), AeadError> {
    let mut nonce = [0u8; NONCE_LEN];
    rand::rngs::SysRng
        .try_fill_bytes(&mut nonce)
        .map_err(|_| AeadError)?;
    let cipher = XChaCha20Poly1305::new_from_slice(key.as_slice()).map_err(|_| AeadError)?;
    let ct = cipher.encrypt(
        &XNonce::from(nonce),
        Payload {
            msg: secret,
            aad: sub_id.as_bytes(),
        },
    )?;
    Ok((ct, nonce.to_vec()))
}

/// Open a secret sealed by [`seal_secret`]; fails for another id, key or changed bytes.
pub fn open_secret(
    key: &Key,
    sub_id: Uuid,
    ct: &[u8],
    nonce: &[u8],
) -> Result<Zeroizing<[u8; 32]>, AeadError> {
    let nonce = <[u8; NONCE_LEN]>::try_from(nonce).map_err(|_| AeadError)?;
    let cipher = XChaCha20Poly1305::new_from_slice(key.as_slice()).map_err(|_| AeadError)?;
    let plain = Zeroizing::new(cipher.decrypt(
        &XNonce::from(nonce),
        Payload {
            msg: ct,
            aad: sub_id.as_bytes(),
        },
    )?);
    <[u8; 32]>::try_from(plain.as_slice())
        .map(Zeroizing::new)
        .map_err(|_| AeadError)
}

/// `whsec_` plus the standard base64 of the secret.
pub fn format_secret(secret: &[u8; 32]) -> String {
    format!("whsec_{}", data_encoding::BASE64.encode(secret))
}

fn new_secret() -> Result<Zeroizing<[u8; 32]>, ApiError> {
    let mut s = Zeroizing::new([0u8; 32]);
    rand::rngs::SysRng
        .try_fill_bytes(&mut *s)
        .map_err(ApiError::internal)?;
    Ok(s)
}

fn webhook_key(state: &AppState) -> Result<&Key, ApiError> {
    state
        .webhook_key
        .as_deref()
        .map(|k| &k.0)
        .ok_or_else(|| ApiError::Unavailable("webhook subscriptions are not configured".into()))
}

fn check_url(url: &str) -> Result<(), ApiError> {
    let bad = |m: &str| Err(ApiError::BadRequest(m.into()));
    if url.len() > 2048 {
        return bad("url must be at most 2048 characters");
    }
    let Ok(u) = reqwest::Url::parse(url) else {
        return bad("url is not valid");
    };
    if u.scheme() != "https" || u.host_str().is_none() {
        return bad("url must be https with a host");
    }
    if !u.username().is_empty() || u.password().is_some() {
        return bad("url must not contain credentials");
    }
    Ok(())
}

fn check_event_type(t: &str) -> bool {
    match t.strip_suffix(".*") {
        Some(prefix) => EVENT_TYPES
            .iter()
            .any(|e| e.split_once('.').is_some_and(|(p, _)| p == prefix)),
        None => EVENT_TYPES.contains(&t),
    }
}

/// Body of a subscription create.
#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateWebhookRequest {
    /// Delivery URL (https, no credentials, at most 2048 characters).
    pub url: String,
    /// Event types, or `<prefix>.*` wildcards such as `device.*`.
    pub event_types: Vec<String>,
    /// Only deliver events of these clients (at most 1000); omitted means all.
    #[schema(value_type = Option<Vec<String>>)]
    pub client_ids: Option<Vec<Uuid>>,
}

/// A created subscription with its secret, shown once.
#[derive(Debug, Serialize, ToSchema)]
pub struct CreateWebhookResponse {
    /// Subscription id.
    #[schema(value_type = String)]
    pub id: Uuid,
    /// Delivery URL.
    pub url: String,
    /// Event types or wildcards.
    pub event_types: Vec<String>,
    /// Client filter; `null` means all clients.
    #[schema(value_type = Option<Vec<String>>)]
    pub client_ids: Option<Vec<Uuid>>,
    /// Signing secret (`whsec_...`); never shown again.
    pub secret: String,
}

/// A new signing secret, shown once.
#[derive(Debug, Serialize, ToSchema)]
pub struct RotateWebhookResponse {
    /// Signing secret (`whsec_...`); the previous one stays valid for 24 hours.
    pub secret: String,
}

/// A subscription as listed; carries no secret material.
#[derive(Debug, Serialize, ToSchema)]
pub struct WebhookItem {
    /// Subscription id.
    #[schema(value_type = String)]
    pub id: Uuid,
    /// Delivery URL.
    pub url: String,
    /// Event types or wildcards.
    pub event_types: Vec<String>,
    /// Client filter; `null` means all clients.
    #[schema(value_type = Option<Vec<String>>)]
    pub client_ids: Option<Vec<Uuid>>,
    /// Always `active` in the list.
    pub status: String,
    /// Creation time (RFC 3339).
    pub created_at: String,
    /// Creating actor.
    pub created_by: String,
    /// Last change (RFC 3339).
    pub updated_at: String,
    /// Whether a previous secret is still accepted.
    pub has_prev_secret: bool,
    /// When the previous secret stops being valid (RFC 3339).
    pub prev_expires_at: Option<String>,
}

impl From<SubscriptionRow> for WebhookItem {
    fn from(r: SubscriptionRow) -> Self {
        Self {
            id: r.id,
            url: r.url,
            event_types: r.event_types,
            client_ids: r.client_ids,
            status: r.status,
            created_at: r.created_at.to_rfc3339(),
            created_by: r.created_by,
            updated_at: r.updated_at.to_rfc3339(),
            has_prev_secret: r.has_prev_secret,
            prev_expires_at: r.prev_expires_at.map(|t| t.to_rfc3339()),
        }
    }
}

/// Create a webhook subscription. The secret is in this response only.
#[utoipa::path(
    post,
    path = "/api/v1/webhooks",
    request_body = CreateWebhookRequest,
    security(("bearer" = [])),
    responses(
        (status = 201, description = "Subscription created", body = CreateWebhookResponse),
        (status = 400, description = "Invalid request", body = ErrorBody),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Admin role required", body = ErrorBody),
        (status = 503, description = "No webhook key configured", body = ErrorBody)
    )
)]
pub async fn create_webhook(
    State(state): State<AppState>,
    RequireRole(claims, _): RequireRole<Admin>,
    Json(req): Json<CreateWebhookRequest>,
) -> Result<(StatusCode, Json<CreateWebhookResponse>), ApiError> {
    let key = webhook_key(&state)?;
    check_url(&req.url)?;
    if req.event_types.is_empty() || !req.event_types.iter().all(|t| check_event_type(t)) {
        return Err(ApiError::BadRequest(
            "event_types must be non-empty known event types or <prefix>.* wildcards".into(),
        ));
    }
    if req.client_ids.as_ref().is_some_and(|c| c.is_empty()) {
        return Err(ApiError::BadRequest(
            "client_ids must be omitted or non-empty".into(),
        ));
    }
    if req.client_ids.as_ref().is_some_and(|c| c.len() > 1000) {
        return Err(ApiError::BadRequest(
            "client_ids has at most 1000 entries".into(),
        ));
    }
    let id = Uuid::new_v4();
    let secret = new_secret()?;
    let (secret_ct, secret_nonce) = seal_secret(key, id, &secret).map_err(ApiError::internal)?;
    let secret_text = format_secret(&secret);
    let actor = claims.actor();

    let mut tx = begin_scoped(&state.pool, &SCOPE, &actor).await?;
    db::insert_subscription(
        &mut tx,
        NewSubscription {
            id,
            url: req.url.clone(),
            event_types: req.event_types.clone(),
            client_ids: req.client_ids.clone(),
            secret_ct,
            secret_nonce,
            created_by: actor.clone(),
        },
    )
    .await?;
    repo::insert_audit(
        &mut tx,
        &actor,
        "webhook.create",
        None,
        &format!("webhook:{id}"),
        &serde_json::json!({
            "url": req.url,
            "event_types": req.event_types,
            "client_ids": req.client_ids,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok((
        StatusCode::CREATED,
        Json(CreateWebhookResponse {
            id,
            url: req.url,
            event_types: req.event_types,
            client_ids: req.client_ids,
            secret: secret_text,
        }),
    ))
}

/// List active subscriptions, without any secret material.
#[utoipa::path(
    get,
    path = "/api/v1/webhooks",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Active subscriptions", body = Vec<WebhookItem>),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Admin role required", body = ErrorBody)
    )
)]
pub async fn list_webhooks(
    State(state): State<AppState>,
    RequireRole(claims, _): RequireRole<Admin>,
) -> Result<Json<Vec<WebhookItem>>, ApiError> {
    let mut tx = begin_scoped(&state.pool, &SCOPE, &claims.actor()).await?;
    let rows = db::list_subscriptions(&mut tx).await?;
    Ok(Json(rows.into_iter().map(WebhookItem::from).collect()))
}

/// Replace the signing secret; the previous one stays valid for 24 hours.
#[utoipa::path(
    post,
    path = "/api/v1/webhooks/{id}/rotate",
    params(("id" = String, Path, description = "Subscription id")),
    security(("bearer" = [])),
    responses(
        (status = 200, description = "New secret", body = RotateWebhookResponse),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Admin role required", body = ErrorBody),
        (status = 404, description = "Unknown or deleted subscription", body = ErrorBody),
        (status = 503, description = "No webhook key configured", body = ErrorBody)
    )
)]
pub async fn rotate_webhook(
    State(state): State<AppState>,
    RequireRole(claims, _): RequireRole<Admin>,
    Path(id): Path<Uuid>,
) -> Result<Json<RotateWebhookResponse>, ApiError> {
    let key = webhook_key(&state)?;
    let secret = new_secret()?;
    let (ct, nonce) = seal_secret(key, id, &secret).map_err(ApiError::internal)?;
    let actor = claims.actor();

    let mut tx = begin_scoped(&state.pool, &SCOPE, &actor).await?;
    if !db::rotate_secret(&mut tx, id, ct, nonce, PREV_TTL_SECS).await? {
        return Err(ApiError::NotFound("unknown subscription".into()));
    }
    repo::insert_audit(
        &mut tx,
        &actor,
        "webhook.rotate",
        None,
        &format!("webhook:{id}"),
        &serde_json::json!({}),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(RotateWebhookResponse {
        secret: format_secret(&secret),
    }))
}

/// Delete a subscription (soft: deliveries stop, the row is kept).
#[utoipa::path(
    delete,
    path = "/api/v1/webhooks/{id}",
    params(("id" = String, Path, description = "Subscription id")),
    security(("bearer" = [])),
    responses(
        (status = 204, description = "Deleted"),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Admin role required", body = ErrorBody),
        (status = 404, description = "Unknown or already deleted subscription", body = ErrorBody)
    )
)]
pub async fn delete_webhook(
    State(state): State<AppState>,
    RequireRole(claims, _): RequireRole<Admin>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let actor = claims.actor();
    let mut tx = begin_scoped(&state.pool, &SCOPE, &actor).await?;
    if !db::delete_subscription(&mut tx, id).await? {
        return Err(ApiError::NotFound("unknown subscription".into()));
    }
    repo::insert_audit(
        &mut tx,
        &actor,
        "webhook.delete",
        None,
        &format!("webhook:{id}"),
        &serde_json::json!({}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Query of a dead-letter listing.
#[derive(Debug, Deserialize, utoipa::IntoParams)]
pub struct DeadLetterQuery {
    /// Return deliveries with an id below this one (the previous page's `next_before`).
    pub before: Option<i64>,
    /// Page size, 1 to 200 (default 50).
    pub limit: Option<i64>,
}

/// A delivery that exhausted its retries.
#[derive(Debug, Serialize, ToSchema)]
pub struct DeadLetterItem {
    /// Delivery id.
    pub delivery_id: i64,
    /// Webhook event id.
    #[schema(value_type = String)]
    pub event_id: Uuid,
    /// Event type.
    pub event_type: String,
    /// Resource type.
    pub resource_type: String,
    /// Resource id.
    pub resource_id: String,
    /// Attempts made.
    pub attempts: i32,
    /// Last HTTP status the receiver answered, if any.
    pub last_status: Option<i32>,
    /// Last failure message.
    pub last_error: Option<String>,
    /// When the delivery was created (RFC 3339).
    pub created_at: String,
}

/// One page of dead letters, newest first.
#[derive(Debug, Serialize, ToSchema)]
pub struct DeadLetterPage {
    /// Dead deliveries.
    pub items: Vec<DeadLetterItem>,
    /// Pass as `before` for the next page; `null` on the last page.
    pub next_before: Option<i64>,
}

/// List a subscription's dead deliveries, newest first.
#[utoipa::path(
    get,
    path = "/api/v1/webhooks/{id}/dead-letters",
    params(("id" = String, Path, description = "Subscription id"), DeadLetterQuery),
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Dead deliveries", body = DeadLetterPage),
        (status = 400, description = "Invalid limit", body = ErrorBody),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Admin role required", body = ErrorBody)
    )
)]
pub async fn list_dead_letters(
    State(state): State<AppState>,
    RequireRole(claims, _): RequireRole<Admin>,
    Path(id): Path<Uuid>,
    Query(q): Query<DeadLetterQuery>,
) -> Result<Json<DeadLetterPage>, ApiError> {
    let limit = q.limit.unwrap_or(50);
    if !(1..=200).contains(&limit) {
        return Err(ApiError::BadRequest(
            "limit must be between 1 and 200".into(),
        ));
    }
    let mut tx = begin_scoped(&state.pool, &SCOPE, &claims.actor()).await?;
    let rows = delivery::dead_letters(&mut tx, id, q.before, limit).await?;
    let next_before = (rows.len() as i64 == limit)
        .then(|| rows.last().map(|r| r.id))
        .flatten();
    let items = rows
        .into_iter()
        .map(|r| DeadLetterItem {
            delivery_id: r.id,
            event_id: r.event_id,
            event_type: r.event_type,
            resource_type: r.resource_type,
            resource_id: r.resource_id,
            attempts: r.attempts,
            last_status: r.last_status,
            last_error: r.last_error,
            created_at: r.created_at.to_rfc3339(),
        })
        .collect();
    Ok(Json(DeadLetterPage { items, next_before }))
}

/// Put a dead delivery back in the queue with a fresh 24 hour window.
#[utoipa::path(
    post,
    path = "/api/v1/webhooks/deliveries/{delivery_id}/replay",
    params(("delivery_id" = i64, Path, description = "Delivery id")),
    security(("bearer" = [])),
    responses(
        (status = 204, description = "Queued for delivery"),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Admin role required", body = ErrorBody),
        (status = 404, description = "Unknown delivery or not dead", body = ErrorBody)
    )
)]
pub async fn replay_delivery(
    State(state): State<AppState>,
    RequireRole(claims, _): RequireRole<Admin>,
    Path(delivery_id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    let actor = claims.actor();
    let mut tx = begin_scoped(&state.pool, &SCOPE, &actor).await?;
    let Some(sub_id) = delivery::replay(&mut tx, delivery_id).await? else {
        return Err(ApiError::NotFound("unknown or not dead delivery".into()));
    };
    repo::insert_audit(
        &mut tx,
        &actor,
        "webhook.replay",
        None,
        &format!("webhook:{sub_id}"),
        &serde_json::json!({ "delivery_id": delivery_id }),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn key(b: u8) -> Key {
        Zeroizing::new([b; 32])
    }

    #[test]
    fn seal_round_trip() {
        let id = Uuid::from_u128(1);
        let (ct, nonce) = seal_secret(&key(1), id, &[7; 32]).unwrap();
        assert_ne!(ct.as_slice(), [7u8; 32]);
        let back = open_secret(&key(1), id, &ct, &nonce).unwrap();
        assert_eq!(*back, [7; 32]);
    }

    #[test]
    fn wrong_id_key_or_tamper_fails() {
        let id = Uuid::from_u128(1);
        let (ct, nonce) = seal_secret(&key(1), id, &[7; 32]).unwrap();
        assert!(open_secret(&key(1), Uuid::from_u128(2), &ct, &nonce).is_err());
        assert!(open_secret(&key(2), id, &ct, &nonce).is_err());
        let mut bad = ct.clone();
        bad[0] ^= 1;
        assert!(open_secret(&key(1), id, &bad, &nonce).is_err());
    }

    #[test]
    fn secret_format() {
        let s = format_secret(&[0; 32]);
        assert!(s.starts_with("whsec_"));
        assert_eq!(s.len(), 6 + 44);
    }

    #[test]
    fn validation() {
        assert!(check_url("https://example.com/hook").is_ok());
        assert!(check_url("http://example.com").is_err());
        assert!(check_url("https://u:p@example.com").is_err());
        assert!(check_event_type("device.*"));
        assert!(check_event_type("client.offboarded"));
        assert!(check_event_type("device.online"));
        assert!(!check_event_type("nope.*"));
        assert!(!check_event_type("device.deleted"));
    }
}
