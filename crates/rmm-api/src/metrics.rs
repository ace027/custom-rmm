//! Per-device metric series. The device is resolved under the caller's scope
//! (404 outside it); the series is then read under that device's own client
//! through the scoped metrics view, so Admin reads work too.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use rmm_db::DbError;
use rmm_db::devices;
use rmm_db::metrics::{self as db_metrics, MetricPoint, pick_bucket};
use rmm_db::scope::{Scope, begin_scoped};
use serde::{Deserialize, Serialize};
use sqlx::types::Uuid;
use sqlx::types::chrono::{DateTime, Utc};
use utoipa::{IntoParams, ToSchema};

use crate::caller::Caller;
use crate::state::AppState;
use crate::{ApiError, ErrorBody};

const MAX_WINDOW_SECS: i64 = 30 * 86_400;
const RETENTION_SECS: i64 = 90 * 86_400;
const FUTURE_SLACK_SECS: i64 = 300;
const DEFAULT_WINDOW_SECS: i64 = 86_400;

const RATE_CAPACITY: f64 = 10.0;
const RATE_REFILL_SECS: f64 = 2.0;
const RATE_IDLE: Duration = Duration::from_secs(600);

/// Query of the metrics series.
#[derive(Debug, Deserialize, IntoParams)]
pub struct MetricsQuery {
    /// Metric name, `^[a-z0-9_.]{1,64}$`.
    pub metric: String,
    /// Start of the window, inclusive (RFC 3339); default `to` minus 24 hours.
    pub from: Option<String>,
    /// End of the window, exclusive (RFC 3339); default now.
    pub to: Option<String>,
}

/// One aggregated bucket.
#[derive(Debug, Serialize, ToSchema)]
pub struct PointBody {
    /// Bucket start (RFC 3339).
    pub t: String,
    /// Mean value.
    pub avg: f64,
    /// Smallest value.
    pub min: f64,
    /// Largest value.
    pub max: f64,
    /// Number of samples.
    pub count: i64,
}

/// A bucketed metric series.
#[derive(Debug, Serialize, ToSchema)]
pub struct MetricsBody {
    /// Device id.
    #[schema(value_type = String)]
    pub device_id: Uuid,
    /// Metric name.
    pub metric: String,
    /// Window start (RFC 3339).
    pub from: String,
    /// Window end (RFC 3339).
    pub to: String,
    /// Bucket width chosen by the server, in seconds.
    pub bucket_secs: i64,
    /// At most 2000 points, ascending by `t`.
    pub points: Vec<PointBody>,
}

fn point(p: MetricPoint) -> PointBody {
    PointBody {
        t: p.t.to_rfc3339(),
        avg: p.avg,
        min: p.min,
        max: p.max,
        count: p.count,
    }
}

/// Window rules: `from < to`, at most 30 days, `from` within retention and
/// `to` at most 5 minutes ahead of `now`.
fn check_window(from: DateTime<Utc>, to: DateTime<Utc>, now: DateTime<Utc>) -> Result<(), String> {
    let secs = |a: DateTime<Utc>, b: DateTime<Utc>| (a - b).num_seconds();
    if from >= to {
        return Err("from must be before to".into());
    }
    if secs(to, from) > MAX_WINDOW_SECS {
        return Err("window must be at most 30 days".into());
    }
    if secs(now, from) > RETENTION_SECS {
        return Err("from is older than the 90 day retention".into());
    }
    if secs(to, now) > FUTURE_SLACK_SECS {
        return Err("to must not be in the future".into());
    }
    Ok(())
}

/// Token bucket: capacity 10, one token back every 2 s.
struct TokenBucket {
    tokens: f64,
    last: Instant,
}

impl TokenBucket {
    /// Take a token, or return the seconds until one is available.
    fn take(&mut self, now: Instant) -> Result<(), u64> {
        let dt = now.saturating_duration_since(self.last).as_secs_f64();
        self.tokens = (self.tokens + dt / RATE_REFILL_SECS).min(RATE_CAPACITY);
        self.last = now;
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            Ok(())
        } else {
            Err(((1.0 - self.tokens) * RATE_REFILL_SECS).ceil() as u64)
        }
    }
}

// shortcut: per-process limiter, so N replicas allow N times the rate; move to
// a shared store if the API is ever scaled out behind a balancer.
static BUCKETS: OnceLock<Mutex<HashMap<String, TokenBucket>>> = OnceLock::new();

fn check_rate(key: &str, now: Instant) -> Result<(), u64> {
    let mut map = BUCKETS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    map.retain(|_, b| now.saturating_duration_since(b.last) <= RATE_IDLE);
    map.entry(key.to_owned())
        .or_insert(TokenBucket {
            tokens: RATE_CAPACITY,
            last: now,
        })
        .take(now)
}

fn valid_metric(m: &str) -> bool {
    (1..=64).contains(&m.len())
        && m.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' || c == b'.')
}

fn parse_time(name: &str, s: &str) -> Result<DateTime<Utc>, ApiError> {
    DateTime::parse_from_rfc3339(s)
        .map(|t| t.with_timezone(&Utc))
        .map_err(|_| ApiError::BadRequest(format!("{name} must be RFC 3339")))
}

fn is_timeout(e: &DbError) -> bool {
    matches!(e, DbError::Sqlx(sqlx::Error::Database(d)) if d.code().as_deref() == Some("57014"))
}

/// Bucketed series of one metric of one device.
#[utoipa::path(
    get,
    path = "/api/v1/devices/{device_id}/metrics",
    params(("device_id" = String, Path, description = "Device id"), MetricsQuery),
    security(("bearer" = [])),
    responses(
        (status = 200, description = "The series", body = MetricsBody),
        (status = 400, description = "Invalid metric or window", body = ErrorBody),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Caller has no role granting device access", body = ErrorBody),
        (status = 404, description = "Unknown device or outside the caller's clients", body = ErrorBody),
        (status = 429, description = "Rate limit exceeded; see Retry-After", body = ErrorBody),
        (status = 503, description = "Query timed out", body = ErrorBody)
    )
)]
pub async fn get_metrics(
    State(state): State<AppState>,
    caller: Caller,
    Path(device_id): Path<Uuid>,
    Query(q): Query<MetricsQuery>,
) -> Result<Response, ApiError> {
    if let Err(retry) = check_rate(caller.claims.identity(), Instant::now()) {
        let mut res = ApiError::TooManyRequests.into_response();
        res.headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from(retry));
        return Ok(res);
    }
    if !valid_metric(&q.metric) {
        return Err(ApiError::BadRequest(
            "metric must match ^[a-z0-9_.]{1,64}$".into(),
        ));
    }
    let now = Utc::now();
    let to = q.to.as_deref().map(|s| parse_time("to", s)).transpose()?;
    let to = to.unwrap_or(now);
    let from = match q.from.as_deref() {
        Some(s) => parse_time("from", s)?,
        None => DateTime::from_timestamp(to.timestamp() - DEFAULT_WINDOW_SECS, 0)
            .ok_or_else(|| ApiError::BadRequest("to out of range".into()))?,
    };
    check_window(from, to, now).map_err(ApiError::BadRequest)?;
    let bucket = pick_bucket((to - from).num_seconds())
        .ok_or_else(|| ApiError::BadRequest("window too large".into()))?;

    let mut tx = begin_scoped(&state.pool, &caller.scope, &caller.claims.actor()).await?;
    let device = devices::device_detail(&mut tx, device_id)
        .await?
        .ok_or_else(|| ApiError::NotFound("unknown device".into()))?;
    drop(tx);

    let mut tx = begin_scoped(
        &state.pool,
        &Scope::Clients(vec![device.row.client_id]),
        &caller.claims.actor(),
    )
    .await?;
    let points = db_metrics::metric_series(&mut tx, device_id, &q.metric, from, to, bucket)
        .await
        .map_err(|e| {
            if is_timeout(&e) {
                ApiError::Unavailable("metrics query timed out".into())
            } else {
                e.into()
            }
        })?;
    drop(tx);

    Ok((
        StatusCode::OK,
        Json(MetricsBody {
            device_id,
            metric: q.metric,
            from: from.to_rfc3339(),
            to: to.to_rfc3339(),
            bucket_secs: bucket,
            points: points.into_iter().map(point).collect(),
        }),
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn t(secs: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(secs, 0).unwrap()
    }

    const NOW: i64 = 1_800_000_000;

    #[test]
    fn window_rules() {
        let now = t(NOW);
        assert!(check_window(t(NOW - 86_400), now, now).is_ok());
        assert!(check_window(t(NOW - 30 * 86_400), now, now).is_ok());
        assert!(check_window(t(NOW - 31 * 86_400), now, now).is_err());
        // within 30 days of width but older than retention
        assert!(check_window(t(NOW - 91 * 86_400), t(NOW - 85 * 86_400), now).is_err());
        assert!(check_window(now, now, now).is_err());
        assert!(check_window(t(NOW + 10), t(NOW), now).is_err());
        assert!(check_window(t(NOW + 3600), t(NOW + 7200), now).is_err());
        assert!(check_window(t(NOW - 60), t(NOW + 300), now).is_ok());
    }

    #[test]
    fn metric_names() {
        assert!(valid_metric("cpu.usage_1"));
        assert!(!valid_metric(""));
        assert!(!valid_metric("CPU"));
        assert!(!valid_metric("a b"));
        assert!(!valid_metric(&"a".repeat(65)));
    }

    #[test]
    fn token_bucket_refuses_the_eleventh_and_refills() {
        let t0 = Instant::now();
        let mut b = TokenBucket {
            tokens: RATE_CAPACITY,
            last: t0,
        };
        for _ in 0..10 {
            assert!(b.take(t0).is_ok());
        }
        assert_eq!(b.take(t0), Err(2));
        assert!(b.take(t0 + Duration::from_secs(1)).is_err());
        assert!(b.take(t0 + Duration::from_secs(2)).is_ok());
        assert!(b.take(t0 + Duration::from_secs(2)).is_err());
    }
}
