//! Webhook delivery state: commit-safe fan-out from the outbox, leased claiming
//! in per-resource order, outcome recording with backoff, dead letters, replay.

use sqlx::types::Uuid;
use sqlx::types::chrono::{DateTime, Utc};
use sqlx::{Row, query};
use std::time::Duration;

use crate::repo::{Result, Tx};
use crate::webhooks::OutboxRow;

/// Longest retry delay before jitter.
const MAX_BACKOFF_SECS: i64 = 6 * 3600;
/// Stored `last_error` length limit.
const MAX_ERROR_CHARS: usize = 500;

/// A leased delivery with everything needed to sign and send it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claimed {
    /// Delivery id.
    pub delivery_id: i64,
    /// Target subscription.
    pub subscription_id: Uuid,
    /// Delivery URL.
    pub url: String,
    /// Encrypted current secret.
    pub secret_ct: Vec<u8>,
    /// Current secret nonce.
    pub secret_nonce: Vec<u8>,
    /// Encrypted previous secret (ciphertext, nonce) while still valid.
    pub prev_secret: Option<(Vec<u8>, Vec<u8>)>,
    /// The event.
    pub outbox: OutboxRow,
    /// Failed attempts so far.
    pub attempts: i32,
}

/// A dead delivery as listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeadLetterRow {
    /// Delivery id.
    pub id: i64,
    /// Subscription.
    pub subscription_id: Uuid,
    /// Webhook event id.
    pub event_id: Uuid,
    /// Event type.
    pub event_type: String,
    /// Resource type.
    pub resource_type: String,
    /// Resource id.
    pub resource_id: String,
    /// Attempts made.
    pub attempts: i32,
    /// Last HTTP status, if any.
    pub last_status: Option<i32>,
    /// Last error text.
    pub last_error: Option<String>,
    /// When the delivery was created.
    pub created_at: DateTime<Utc>,
}

/// Delay before the next attempt after `attempts` failures (1-based), with
/// `jitter` (clamped to -0.2..=0.2) applied: min(30 s * 2^(n-1), 6 h) * (1 + jitter).
pub fn backoff(attempts: i32, jitter: f64) -> Duration {
    let base = (30_i64 << (attempts.clamp(1, 20) - 1)).min(MAX_BACKOFF_SECS);
    let ms = base as f64 * 1000.0 * (1.0 + jitter.clamp(-0.2, 0.2));
    Duration::from_millis(ms as u64)
}

/// Consume up to `batch` outbox rows below the xmin horizon after the cursor,
/// insert one delivery per matching active subscription and advance the cursor.
/// Returns the number of outbox rows consumed. Run in one transaction.
pub async fn fan_out(tx: &mut Tx<'_>, batch: i64) -> Result<usize> {
    // Serialises concurrent fan-outs on the single cursor row.
    query("select 1 from msp.notify_cursor for update")
        .execute(&mut **tx)
        .await?;
    let n: i64 = query(
        "with batch as (
             select o.* from tenant.webhook_outbox o, msp.notify_cursor c
             where (o.xid, o.id) > (c.xid, c.outbox_id)
               and o.xid < pg_snapshot_xmin(pg_current_snapshot())
             order by o.xid, o.id limit $1
         ),
         ins as (
             insert into msp.webhook_delivery
                 (subscription_id, outbox_id, event_id, client_id, event_type, resource_type, resource_id)
             select s.id, b.id, b.event_id, b.client_id, b.event_type, b.resource_type, b.resource_id
             from batch b
             join msp.webhook_subscription s on s.status = 'active'
              and (s.client_ids is null or b.client_id = any (s.client_ids))
              and exists (select 1 from unnest(s.event_types) t
                          where t = b.event_type
                             or (t like '%.*' and starts_with(b.event_type, left(t, -1))))
             on conflict (subscription_id, outbox_id) do nothing
             returning 1
         ),
         adv as (
             update msp.notify_cursor n set xid = l.xid, outbox_id = l.id
             from (select xid, id from batch order by xid desc, id desc limit 1) l
             returning 1
         )
         select count(*) from batch",
    )
    .bind(batch)
    .fetch_one(&mut **tx)
    .await?
    .try_get(0)?;
    Ok(n as usize)
}

/// Lease up to `limit` due deliveries for `lease_secs`, one per resource at a
/// time and in outbox order. Deliveries of deleted subscriptions are skipped.
pub async fn claim(tx: &mut Tx<'_>, limit: i64, lease_secs: i64) -> Result<Vec<Claimed>> {
    let rows = query(
        "with picked as (
             select d.id from msp.webhook_delivery d
             join msp.webhook_subscription s on s.id = d.subscription_id and s.status = 'active'
             where d.status = 'pending' and d.next_attempt_at <= now()
               and (d.lease_until is null or d.lease_until < now())
               and not exists (
                   select 1 from msp.webhook_delivery e
                   where e.subscription_id = d.subscription_id
                     and e.resource_type = d.resource_type and e.resource_id = d.resource_id
                     and e.outbox_id < d.outbox_id and e.status = 'pending')
             order by d.outbox_id limit $1
             for update of d skip locked
         ),
         upd as (
             update msp.webhook_delivery d
             set lease_until = now() + make_interval(secs => $2::float8)
             where d.id in (select id from picked)
             returning d.id, d.subscription_id, d.outbox_id, d.attempts
         )
         select u.id as delivery_id, u.subscription_id, u.attempts, s.url, s.secret_ct, s.secret_nonce,
                case when s.prev_expires_at > now() then s.prev_secret_ct end as prev_ct,
                case when s.prev_expires_at > now() then s.prev_secret_nonce end as prev_nonce,
                o.id, o.event_id, o.client_id, o.event_type, o.resource_type, o.resource_id, o.created_at
         from upd u
         join msp.webhook_subscription s on s.id = u.subscription_id
         join tenant.webhook_outbox o on o.id = u.outbox_id
         order by o.id",
    )
    .bind(limit)
    .bind(lease_secs as f64)
    .fetch_all(&mut **tx)
    .await?;
    rows.iter()
        .map(|r| {
            let prev_ct: Option<Vec<u8>> = r.try_get("prev_ct")?;
            let prev_nonce: Option<Vec<u8>> = r.try_get("prev_nonce")?;
            Ok(Claimed {
                delivery_id: r.try_get("delivery_id")?,
                subscription_id: r.try_get("subscription_id")?,
                url: r.try_get("url")?,
                secret_ct: r.try_get("secret_ct")?,
                secret_nonce: r.try_get("secret_nonce")?,
                prev_secret: prev_ct.zip(prev_nonce),
                attempts: r.try_get("attempts")?,
                outbox: OutboxRow {
                    id: r.try_get("id")?,
                    event_id: r.try_get("event_id")?,
                    client_id: r.try_get("client_id")?,
                    event_type: r.try_get("event_type")?,
                    resource_type: r.try_get("resource_type")?,
                    resource_id: r.try_get("resource_id")?,
                    created_at: r.try_get("created_at")?,
                },
            })
        })
        .collect()
}

/// Record a successful delivery.
pub async fn mark_delivered(tx: &mut Tx<'_>, id: i64, status: i32) -> Result<()> {
    query(
        "update msp.webhook_delivery
         set status = 'delivered', attempts = attempts + 1, last_status = $2, last_error = null,
             lease_until = null, delivered_at = now()
         where id = $1",
    )
    .bind(id)
    .bind(status)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Record a failed attempt: reschedule with backoff, or mark dead once the
/// delivery is older than 24 h at `now`. Returns true when it went dead.
pub async fn mark_failed(
    tx: &mut Tx<'_>,
    id: i64,
    status: Option<i32>,
    error: &str,
    now: DateTime<Utc>,
    jitter: f64,
) -> Result<bool> {
    let Some(row) = query(
        "select attempts, $2::timestamptz - created_at > interval '24 hours' as dead
         from msp.webhook_delivery where id = $1 for update",
    )
    .bind(id)
    .bind(now)
    .fetch_optional(&mut **tx)
    .await?
    else {
        return Ok(false);
    };
    let attempts = row.try_get::<i32, _>("attempts")? + 1;
    let dead: bool = row.try_get("dead")?;
    query(
        "update msp.webhook_delivery
         set attempts = $2, last_status = $3, last_error = $4, lease_until = null,
             status = $5, next_attempt_at = $6::timestamptz + make_interval(secs => $7::float8)
         where id = $1",
    )
    .bind(id)
    .bind(attempts)
    .bind(status)
    .bind(error.chars().take(MAX_ERROR_CHARS).collect::<String>())
    .bind(if dead { "dead" } else { "pending" })
    .bind(now)
    .bind(backoff(attempts, jitter).as_secs_f64())
    .execute(&mut **tx)
    .await?;
    Ok(dead)
}

/// Dead deliveries of a subscription, newest first, paged by `before` (delivery id).
pub async fn dead_letters(
    tx: &mut Tx<'_>,
    subscription_id: Uuid,
    before: Option<i64>,
    limit: i64,
) -> Result<Vec<DeadLetterRow>> {
    let rows = query(
        "select id, subscription_id, event_id, event_type, resource_type, resource_id,
                attempts, last_status, last_error, created_at
         from msp.webhook_delivery
         where subscription_id = $1 and status = 'dead' and ($2::bigint is null or id < $2)
         order by id desc limit $3",
    )
    .bind(subscription_id)
    .bind(before)
    .bind(limit)
    .fetch_all(&mut **tx)
    .await?;
    rows.iter()
        .map(|r| {
            Ok(DeadLetterRow {
                id: r.try_get("id")?,
                subscription_id: r.try_get("subscription_id")?,
                event_id: r.try_get("event_id")?,
                event_type: r.try_get("event_type")?,
                resource_type: r.try_get("resource_type")?,
                resource_id: r.try_get("resource_id")?,
                attempts: r.try_get("attempts")?,
                last_status: r.try_get("last_status")?,
                last_error: r.try_get("last_error")?,
                created_at: r.try_get("created_at")?,
            })
        })
        .collect()
}

/// Reset a dead delivery to pending with a fresh 24 h window. Returns its
/// subscription, or `None` if it does not exist or is not dead.
pub async fn replay(tx: &mut Tx<'_>, delivery_id: i64) -> Result<Option<Uuid>> {
    let row = query(
        "update msp.webhook_delivery
         set status = 'pending', attempts = 0, next_attempt_at = now(), created_at = now(),
             lease_until = null
         where id = $1 and status = 'dead'
         returning subscription_id",
    )
    .bind(delivery_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|r| r.try_get("subscription_id"))
        .transpose()
        .map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn backoff_schedule_and_bounds() {
        assert_eq!(backoff(1, 0.0), secs(30));
        assert_eq!(backoff(2, 0.0), secs(60));
        assert_eq!(backoff(9, 0.0), secs(7680));
        assert_eq!(backoff(10, 0.0), secs(15360));
        assert_eq!(backoff(11, 0.0), secs(6 * 3600));
        assert_eq!(backoff(1000, 0.0), secs(6 * 3600));
        assert_eq!(backoff(0, 0.0), secs(30));
        assert_eq!(backoff(1, 0.2), secs(36));
        assert_eq!(backoff(1, -0.2), secs(24));
        // Out-of-range jitter is clamped.
        assert_eq!(backoff(1, 5.0), secs(36));
    }
}
