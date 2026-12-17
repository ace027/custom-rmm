//! Bucketed per-device metric series, read through the scoped `tenant.metrics_v`.

use sqlx::Row;
use sqlx::types::Uuid;
use sqlx::types::chrono::{DateTime, Utc};

use crate::repo::{Result, Tx};

/// Bucket widths in seconds, ascending.
pub const BUCKETS_SECS: [i64; 6] = [60, 300, 900, 3600, 21600, 86400];

/// Hard cap on points returned by one query.
pub const MAX_POINTS: i64 = 2000;

/// The smallest bucket where `ceil(window / bucket) + 1 <= MAX_POINTS`, or `None`
/// if even the largest bucket is too small. The `+ 1` covers a window that does
/// not start on a bucket boundary and so touches one extra aligned bucket.
pub fn pick_bucket(window_secs: i64) -> Option<i64> {
    BUCKETS_SECS
        .into_iter()
        .find(|b| (window_secs.max(0) + b - 1) / b < MAX_POINTS)
}

/// One aggregated bucket.
#[derive(Debug, Clone, PartialEq)]
pub struct MetricPoint {
    /// Bucket start.
    pub t: DateTime<Utc>,
    /// Mean value.
    pub avg: f64,
    /// Smallest value.
    pub min: f64,
    /// Largest value.
    pub max: f64,
    /// Number of samples.
    pub count: i64,
}

/// Aggregates of `metric` for `device_id` over `[from, to)` in `bucket_secs`
/// buckets, ascending, at most [`MAX_POINTS`]. Runs with a 2 s statement
/// timeout for the rest of the transaction.
pub async fn metric_series(
    tx: &mut Tx<'_>,
    device_id: Uuid,
    metric: &str,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    bucket_secs: i64,
) -> Result<Vec<MetricPoint>> {
    sqlx::query("SET LOCAL statement_timeout = '2s'")
        .execute(&mut **tx)
        .await?;
    let rows = sqlx::query(
        "select time_bucket(make_interval(secs => $5), time) as t,
                avg(value) as avg, min(value) as min, max(value) as max, count(*) as count
         from tenant.metrics_v
         where device_id = $1 and metric = $2 and time >= $3 and time < $4
         group by 1 order by 1 limit $6",
    )
    .bind(device_id)
    .bind(metric)
    .bind(from)
    .bind(to)
    .bind(bucket_secs as f64)
    .bind(MAX_POINTS)
    .fetch_all(&mut **tx)
    .await?;
    rows.iter()
        .map(|r| {
            Ok(MetricPoint {
                t: r.try_get("t")?,
                avg: r.try_get("avg")?,
                min: r.try_get("min")?,
                max: r.try_get("max")?,
                count: r.try_get("count")?,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::pick_bucket;

    #[test]
    fn picks_smallest_fitting_bucket() {
        assert_eq!(pick_bucket(0), Some(60));
        assert_eq!(pick_bucket(3600), Some(60));
        assert_eq!(pick_bucket(1999 * 60), Some(60));
        assert_eq!(pick_bucket(1999 * 60 + 1), Some(300));
        assert_eq!(pick_bucket(2 * 86_400), Some(300));
        assert_eq!(pick_bucket(30 * 86_400), Some(3600));
        assert_eq!(pick_bucket(1999 * 86_400), Some(86_400));
        assert_eq!(pick_bucket(1999 * 86_400 + 1), None);
    }
}
