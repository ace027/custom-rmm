//! Missing updates over HTTP: per device, per client, status list, scoping,
//! schedules and decisions.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use rmm_api::auth::{AuthConfig, Authenticator, DEV_ISSUER, rsa_private_der_from_pem};
use rmm_api::{AppState, TrustRoots};
use rmm_db::patch::{ScanUpdate, apply_scan};
use rmm_db::repo::{self, NewDevice};
use rmm_db::scope::{Scope, begin_scoped};
use rmm_db::shell;
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use sqlx::types::Uuid;
use sqlx::types::chrono::{DateTime, Utc};
use tower::ServiceExt;

const AUD: &str = "api://rmm-test";
const PSA: &str = "psa-app-1";

fn now() -> u64 {
    u64::try_from(Utc::now().timestamp()).unwrap()
}

fn bearer(extra: Value) -> String {
    let mut c = json!({"iss": DEV_ISSUER, "aud": AUD, "exp": now() + 600, "sub": "s", "oid": "s"});
    c.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    let k = EncodingKey::from_rsa_der(&rsa_private_der_from_pem(DEV_KEY.as_bytes()).unwrap());
    format!(
        "Bearer {}",
        encode(&Header::new(Algorithm::RS256), &c, &k).unwrap()
    )
}

fn admin() -> String {
    bearer(json!({"oid": "admin-oid", "name": "Admin", "roles": ["RMM.Admin"]}))
}

fn tech(azp: &str) -> String {
    bearer(json!({"oid": "tech-oid", "name": "Tess Tech", "azp": azp,
        "roles": ["RMM.Technician"]}))
}

async fn client(pool: &PgPool, name: &str, linked: bool) -> (Uuid, Uuid) {
    let mut tx = begin_scoped(pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    let client = repo::create_client(&mut tx, name).await.unwrap();
    let site = repo::create_site(&mut tx, client, "HQ", "UTC")
        .await
        .unwrap();
    if linked {
        sqlx::query("update tenant.client set psa_company_id = $2 where id = $1")
            .bind(client)
            .bind(name)
            .execute(&mut *tx)
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();
    (client, site)
}

async fn device(pool: &PgPool, (client, site): (Uuid, Uuid), n: u8, status: &str) -> Uuid {
    let mut tx = begin_scoped(pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    let id = repo::insert_device(
        &mut tx,
        NewDevice {
            client_id: client,
            site_id: site,
            hw_fingerprint: vec![n; 32],
            fp_strength: "strong".into(),
            smbios_uuid: None,
            system_serial: None,
            board_serial: None,
            os_family: "windows".into(),
            hostname: format!("pc-{n}"),
            status: status.into(),
            possible_clone_of: None,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    id
}

fn update(key: &str, class: &str, severity: Option<&str>) -> Value {
    json!({"key": key, "title": format!("Update {key}"), "kb": ["KB1", "KB2"],
        "classification": class, "severity": severity, "installed_version": null,
        "available_version": null, "size_bytes": 5, "released_at": 1_700_000_000})
}

fn at(secs: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(1_765_000_000 + secs, 0).unwrap()
}

async fn store(pool: &PgPool, client: Uuid, device: Uuid, s: ScanUpdate) -> bool {
    let mut tx = begin_scoped(pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    sqlx::query("set local role rmm_ingest")
        .execute(&mut *tx)
        .await
        .unwrap();
    let applied = apply_scan(&mut tx, client, device, &s).await.unwrap();
    tx.commit().await.unwrap();
    applied
}

fn scan(source: &'static str, secs: i64, hash: u8, updates: Vec<Value>) -> ScanUpdate {
    ScanUpdate {
        source,
        at: at(secs),
        error: None,
        restart_required: false,
        truncated: false,
        content_hash: [hash; 32],
        updates: Value::Array(updates),
    }
}

async fn app(pool: &PgPool) -> Router {
    let api_pool = PgPoolOptions::new()
        .max_connections(4)
        .after_connect(|conn, _| {
            Box::pin(async move {
                sqlx::query("SET ROLE rmm_api").execute(conn).await?;
                Ok(())
            })
        })
        .connect_with((*pool.connect_options()).clone())
        .await
        .unwrap();
    let auth = Authenticator::from_config(AuthConfig {
        tenant_id: None,
        audience: AUD.into(),
        allow_dev: true,
        dev_pubkey_pem: Some(DEV_PUB.as_bytes().to_vec()),
    })
    .unwrap()
    .with_integration_app_ids([PSA]);
    let roots = TrustRoots {
        keys: vec![],
        threshold: 1,
    };
    rmm_api::router(AppState::new(
        api_pool,
        auth,
        None,
        roots,
        "wss://nats.test".into(),
    ))
}

async fn get(app: &Router, path: &str, auth: &str) -> (StatusCode, Value) {
    let req = Request::get(path)
        .header("authorization", auth)
        .body(Body::empty())
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let body = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, serde_json::from_slice(&body).unwrap_or_default())
}

fn keys(v: &Value) -> Vec<&str> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|u| u["key"].as_str().unwrap())
        .collect()
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn a_scan_replaces_only_its_own_source(pool: PgPool) {
    let c = client(&pool, "A", false).await;
    let d = device(&pool, c, 1, "active").await;
    let app = app(&pool).await;
    let path = format!("/api/v1/devices/{d}/updates");

    let (st, v) = get(&app, &path, &admin()).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(v, json!({"scans": [], "updates": []}));

    let win = vec![update("w1", "security", None), update("w2", "driver", None)];
    assert!(store(&pool, c.0, d, scan("windows", 0, 1, win)).await);
    let app_update = vec![update("a@1", "app", None)];
    assert!(store(&pool, c.0, d, scan("winget", 1, 1, app_update)).await);
    let win = vec![update("w2", "driver", None), update("w3", "security", None)];
    assert!(store(&pool, c.0, d, scan("windows", 60, 2, win)).await);

    let (_, v) = get(&app, &path, &admin()).await;
    assert_eq!(keys(&v["updates"]), ["w2", "w3", "a@1"]);
    assert_eq!(v["updates"][0]["kb"], json!(["KB1", "KB2"]));
    // first_seen_at survives a rescan.
    assert_eq!(v["updates"][0]["first_seen_at"], at(0).to_rfc3339());
    assert_eq!(v["updates"][1]["first_seen_at"], at(60).to_rfc3339());

    // An older scan delivered late changes nothing.
    assert!(!store(&pool, c.0, d, scan("windows", 30, 3, vec![])).await);
    // A failed scan keeps the last known updates and says so.
    let failed = ScanUpdate {
        error: Some("0x8024402C".into()),
        ..scan("windows", 90, 9, vec![])
    };
    assert!(store(&pool, c.0, d, failed).await);
    let (_, v) = get(&app, &path, &admin()).await;
    assert_eq!(keys(&v["updates"]), ["w2", "w3", "a@1"]);
    assert_eq!(v["scans"][0]["error"], "0x8024402C");
    assert_eq!(v["scans"][0]["scanned_at"], at(60).to_rfc3339());
    assert_eq!(v["scans"][0]["attempted_at"], at(90).to_rfc3339());

    // One event per change: two sources first seen, one change; not the
    // failure or the late scan.
    let events: i64 = sqlx::query_scalar(
        "select count(*) from tenant.webhook_outbox where event_type = 'device.updates_changed'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(events, 3);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn client_list_and_status_count_active_devices(pool: PgPool) {
    let c = client(&pool, "A", false).await;
    let d1 = device(&pool, c, 1, "active").await;
    let d2 = device(&pool, c, 2, "active").await;
    let never = device(&pool, c, 3, "active").await;
    let gone = device(&pool, c, 4, "archived").await;
    let both = update("w1", "security", Some("critical"));
    for d in [d1, d2, gone] {
        store(&pool, c.0, d, scan("windows", 0, 1, vec![both.clone()])).await;
    }
    store(
        &pool,
        c.0,
        d1,
        ScanUpdate {
            restart_required: true,
            ..scan("winget", 0, 1, vec![update("a@1", "app", None)])
        },
    )
    .await;
    let app = app(&pool).await;

    let (st, v) = get(&app, &format!("/api/v1/clients/{}/updates", c.0), &admin()).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(keys(&v), ["w1", "a@1"]);
    assert_eq!(v[0]["device_count"], 2);
    assert_eq!(v[0]["kb"], json!(["KB1", "KB2"]));
    let other_site = format!("/api/v1/clients/{}/updates?site_id={}", c.0, Uuid::new_v4());
    assert_eq!(get(&app, &other_site, &admin()).await.1, json!([]));

    let mut seen = Vec::new();
    let mut path = "/api/v1/patch-status?limit=2".to_owned();
    loop {
        let (st, v) = get(&app, &path, &admin()).await;
        assert_eq!(st, StatusCode::OK);
        seen.extend(v["items"].as_array().unwrap().clone());
        match v["next_cursor"].as_str() {
            Some(n) => path = format!("/api/v1/patch-status?limit=2&cursor={n}"),
            None => break,
        }
    }
    assert_eq!(seen.len(), 3);
    let of = |id: Uuid| {
        seen.iter()
            .find(|i| i["device_id"] == id.to_string())
            .unwrap()
    };
    let one = of(d1);
    assert_eq!(
        [
            &one["missing"],
            &one["missing_security"],
            &one["missing_critical"],
            &one["missing_apps"]
        ],
        [2, 1, 1, 1]
    );
    assert_eq!(one["restart_required"], true);
    assert!(one["oldest_security_released_at"].is_string());
    assert_eq!(of(never)["windows_scanned_at"], Value::Null);
    assert_eq!(
        get(&app, "/api/v1/patch-status?limit=0", &admin()).await.0,
        StatusCode::BAD_REQUEST
    );
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn other_clients_are_invisible(pool: PgPool) {
    let a = client(&pool, "A", true).await;
    let b = client(&pool, "B", false).await;
    let da = device(&pool, a, 1, "active").await;
    let db = device(&pool, b, 2, "active").await;
    for (c, d) in [(a, da), (b, db)] {
        let up = vec![update("w1", "security", None)];
        store(&pool, c.0, d, scan("windows", 0, 1, up)).await;
    }
    let mut tx = begin_scoped(&pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    shell::upsert_technician(&mut tx, "tech-oid", "Tess Tech")
        .await
        .unwrap();
    shell::add_technician_client(&mut tx, "tech-oid", a.0)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let app = app(&pool).await;
    let integration = bearer(json!({"idtyp": "app", "azp": PSA, "roles": ["RMM.Integration"]}));
    for auth in [tech(PSA), integration] {
        for (path, want) in [
            (format!("/api/v1/devices/{da}/updates"), StatusCode::OK),
            (
                format!("/api/v1/devices/{db}/updates"),
                StatusCode::NOT_FOUND,
            ),
            (format!("/api/v1/clients/{}/updates", a.0), StatusCode::OK),
            (
                format!("/api/v1/clients/{}/updates", b.0),
                StatusCode::NOT_FOUND,
            ),
        ] {
            assert_eq!(get(&app, &path, &auth).await.0, want, "{path}");
        }
        let (_, v) = get(&app, "/api/v1/patch-status", &auth).await;
        assert_eq!(v["items"].as_array().unwrap().len(), 1);
        assert_eq!(v["items"][0]["device_id"], da.to_string());
        assert_eq!(v["items"][0]["missing"], 1);
    }
}

async fn send(app: &Router, method: &str, path: &str, auth: &str, body: Value) -> StatusCode {
    let req = Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", auth)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    app.clone().oneshot(req).await.unwrap().status()
}

fn schedule() -> Value {
    json!({"enabled": true, "days": [6, 2, 2], "start_time": "22:30", "duration_minutes": 240,
        "timezone": "America/New_York"})
}

fn with(mut v: Value, extra: Value) -> Value {
    v.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    v
}

const W1: &str = "00000000-0000-0000-0000-000000000001";
const W2: &str = "00000000-0000-0000-0000-000000000002";
const W3: &str = "00000000-0000-0000-0000-000000000003";

/// State of every missing update of a device, by key.
async fn states(app: &Router, device: Uuid) -> Vec<(String, String)> {
    let (_, v) = get(app, &format!("/api/v1/devices/{device}/updates"), &admin()).await;
    v["updates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|u| {
            let s = |k: &str| u[k].as_str().unwrap().to_owned();
            (s("key"), s("state"))
        })
        .collect()
}

fn pairs(want: &[(&str, &str)]) -> Vec<(String, String)> {
    want.iter()
        .map(|(k, s)| ((*k).to_owned(), (*s).to_owned()))
        .collect()
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn decisions_win_over_rules_and_nothing_is_approved_by_default(pool: PgPool) {
    let c = client(&pool, "A", false).await;
    let d = device(&pool, c, 1, "active").await;
    let app = app(&pool).await;
    let mut fresh = update(W3, "security", None);
    fresh["released_at"] = json!(now());
    let win = vec![
        update(W1, "security", None),
        update(W2, "driver", None),
        fresh,
    ];
    store(&pool, c.0, d, scan("windows", 0, 1, win)).await;
    let apps = vec![
        update("Google.Chrome@1.0", "app", None),
        update("Other.App@1.0", "app", None),
    ];
    store(&pool, c.0, d, scan("winget", 0, 1, apps)).await;
    let pending = [
        (W1, "pending"),
        (W2, "pending"),
        (W3, "pending"),
        ("Google.Chrome@1.0", "pending"),
        ("Other.App@1.0", "pending"),
    ];
    assert_eq!(states(&app, d).await, pairs(&pending));

    // Rules: old security updates and one app. The fresh update has to wait.
    let policies = format!("/api/v1/clients/{}/patch-policies", c.0);
    let rules = json!({"auto_classifications": ["security"], "auto_apps": ["google.CHROME"]});
    let body = with(schedule(), rules);
    assert_eq!(
        send(&app, "PUT", &policies, &admin(), body.clone()).await,
        StatusCode::OK
    );
    let by_rule = [
        (W1, "approved_by_rule"),
        (W2, "pending"),
        (W3, "pending"),
        ("Google.Chrome@1.0", "approved_by_rule"),
        ("Other.App@1.0", "pending"),
    ];
    assert_eq!(states(&app, d).await, pairs(&by_rule));

    // People: decline what the rule approves, approve what it does not.
    let decide = format!("/api/v1/clients/{}/update-decisions", c.0);
    let up = |s: &str, k: &str| json!({"source": s, "key": k});
    let in_an_hour = DateTime::from_timestamp(Utc::now().timestamp() + 3600, 0)
        .unwrap()
        .to_rfc3339();
    for body in [
        json!({"updates": [up("windows", W1)], "decision": "declined", "note": "breaks printing"}),
        json!({"updates": [up("windows", W2), up("winget", "Other.App@1.0")],
            "decision": "approved"}),
        json!({"updates": [up("winget", "Google.Chrome@1.0")], "decision": "deferred",
            "defer_until": in_an_hour}),
    ] {
        let st = send(&app, "PUT", &decide, &admin(), body).await;
        assert_eq!(st, StatusCode::NO_CONTENT);
    }
    let decided = [
        (W1, "declined"),
        (W2, "approved"),
        (W3, "pending"),
        ("Google.Chrome@1.0", "deferred"),
        ("Other.App@1.0", "approved"),
    ];
    assert_eq!(states(&app, d).await, pairs(&decided));
    let (_, v) = get(&app, &format!("/api/v1/clients/{}/updates", c.0), &admin()).await;
    let first = v
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["key"] == W1)
        .unwrap();
    assert_eq!(first["approved_count"], 0);
    assert_eq!(first["note"], "breaks printing");
    let (_, v) = get(&app, "/api/v1/patch-status", &admin()).await;
    assert_eq!(v["items"][0]["pending"], 1);

    // A deferral that ran out no longer counts; a new version is undecided.
    sqlx::query("update tenant.patch_decision set defer_until = now() - interval '1 hour' where decision = 'deferred'")
        .execute(&pool)
        .await
        .unwrap();
    let apps = vec![
        update("Google.Chrome@1.0", "app", None),
        update("Other.App@2.0", "app", None),
    ];
    store(&pool, c.0, d, scan("winget", 60, 2, apps)).await;
    let now = states(&app, d).await;
    assert_eq!(
        now[3..],
        pairs(&[
            ("Google.Chrome@1.0", "approved_by_rule"),
            ("Other.App@2.0", "pending"),
        ])
    );

    // Forgetting a decision brings the rule back.
    let clear = json!({"updates": [up("windows", W1)], "decision": "none"});
    assert_eq!(
        send(&app, "PUT", &decide, &admin(), clear).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(states(&app, d).await[0].1, "approved_by_rule");

    // Rules of a schedule that is off approve nothing.
    let rules = json!({"auto_classifications": ["security"], "auto_after_days": 0,
        "auto_apps": ["google.chrome"]});
    for (enabled, want) in [(false, "pending"), (true, "approved_by_rule")] {
        let p = with(with(schedule(), rules.clone()), json!({"enabled": enabled}));
        assert_eq!(
            send(&app, "PUT", &policies, &admin(), p).await,
            StatusCode::OK
        );
        let now = states(&app, d).await;
        assert_eq!([now[0].1.as_str(), now[3].1.as_str()], [want; 2]);
    }

    // A schedule of the device's site replaces the client's, rules included.
    let site = with(schedule(), json!({"site_id": c.1, "enabled": false}));
    assert_eq!(
        send(&app, "PUT", &policies, &admin(), site).await,
        StatusCode::OK
    );
    assert_eq!(states(&app, d).await[0].1, "pending");

    let audited: i64 = sqlx::query_scalar(
        "select count(*) from msp.audit_event where action like 'patch.%' and client_id = $1",
    )
    .bind(c.0)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(audited, 4 + 5, "four schedules, five decisions");
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn bad_decisions_store_nothing(pool: PgPool) {
    let c = client(&pool, "A", false).await;
    let d = device(&pool, c, 1, "active").await;
    let up = vec![update(W1, "security", None)];
    store(&pool, c.0, d, scan("windows", 0, 1, up)).await;
    let app = app(&pool).await;
    let path = format!("/api/v1/clients/{}/update-decisions", c.0);
    let one = json!([{"source": "windows", "key": W1}]);
    for body in [
        json!({"updates": [], "decision": "approved"}),
        json!({"updates": one, "decision": "deferred"}),
        json!({"updates": one, "decision": "deferred", "defer_until": "2020-01-01T00:00:00Z"}),
        json!({"updates": one, "decision": "approved", "defer_until": "2099-01-01T00:00:00Z"}),
        json!({"updates": one, "decision": "approved", "note": "a\u{0}b"}),
        json!({"updates": [{"source": "winget", "key": "--all@1"}], "decision": "approved"}),
        // Known and unknown together: neither is approved.
        json!({"updates": [{"source": "windows", "key": W1}, {"source": "windows", "key": W2}],
            "decision": "approved"}),
    ] {
        let st = send(&app, "PUT", &path, &admin(), body.clone()).await;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    }
    assert_eq!(states(&app, d).await, pairs(&[(W1, "pending")]));
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn schedules_are_checked_listed_and_removed(pool: PgPool) {
    let c = client(&pool, "A", false).await;
    let other = client(&pool, "B", false).await;
    let app = app(&pool).await;
    let path = format!("/api/v1/clients/{}/patch-policies", c.0);
    for bad in [
        json!({"days": []}),
        json!({"days": [0]}),
        json!({"start_time": "24:00"}),
        json!({"start_time": "9:00"}),
        json!({"duration_minutes": 10}),
        json!({"timezone": "Mars/Base"}),
        json!({"timezone": "localtime"}),
        json!({"timezone": "a\u{0}"}),
        json!({"auto_after_days": -1}),
        json!({"auto_classifications": ["app"]}),
        json!({"auto_apps": ["--all"]}),
        json!({"site_id": other.1}),
    ] {
        let st = send(&app, "PUT", &path, &admin(), with(schedule(), bad.clone())).await;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
    }
    let (_, v) = get(&app, &path, &admin()).await;
    assert_eq!(v["items"], json!([]));
    assert_eq!(v["install_ready"], false);

    let mut off = schedule();
    off.as_object_mut().unwrap().remove("enabled");
    assert_eq!(
        send(&app, "PUT", &path, &admin(), off).await,
        StatusCode::OK
    );
    let (_, v) = get(&app, &path, &admin()).await;
    assert_eq!(v["items"][0]["enabled"], false);
    assert_eq!(v["items"][0]["restart"], "never");
    assert_eq!(v["items"][0]["days"], json!([2, 6]));
    assert_eq!(v["items"][0]["start_time"], "22:30");
    assert_eq!(v["items"][0]["auto_classifications"], json!([]));
    assert!(v["items"][0]["window_ends_at"].is_string());

    // Writing it again replaces it.
    assert_eq!(
        send(&app, "PUT", &path, &admin(), schedule()).await,
        StatusCode::OK
    );
    let (_, v) = get(&app, &path, &admin()).await;
    assert_eq!(v["items"].as_array().unwrap().len(), 1);
    assert_eq!(v["items"][0]["enabled"], true);

    let site = format!("{path}?site_id={}", c.1);
    let del = |p: String| {
        let app = app.clone();
        async move { send(&app, "DELETE", &p, &admin(), Value::Null).await }
    };
    assert_eq!(del(site).await, StatusCode::NOT_FOUND);
    assert_eq!(del(path.clone()).await, StatusCode::NO_CONTENT);
    assert_eq!(del(path).await, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn windows_follow_the_local_clock(pool: PgPool) {
    // (days, start, minutes, zone, now) -> (start, end), all UTC.
    let cases = [
        // Tuesday 22:30 in New York is Wednesday 03:30 UTC; still open after
        // local midnight.
        (
            "{2}",
            "22:30",
            240,
            "America/New_York",
            "2026-12-02T06:00:00Z",
            "2026-12-02T03:30:00Z",
            "2026-12-02T07:30:00Z",
        ),
        // Over: the next one is a week later.
        (
            "{2}",
            "22:30",
            240,
            "America/New_York",
            "2026-12-02T07:30:00Z",
            "2026-12-09T03:30:00Z",
            "2026-12-09T07:30:00Z",
        ),
        // The same local time in summer is an hour earlier in UTC.
        (
            "{2}",
            "22:30",
            60,
            "America/New_York",
            "2026-07-06T00:00:00Z",
            "2026-07-08T02:30:00Z",
            "2026-07-08T03:30:00Z",
        ),
        // Every day: today's comes first.
        (
            "{1,2,3,4,5,6,7}",
            "01:00",
            30,
            "UTC",
            "2026-12-02T00:59:00Z",
            "2026-12-02T01:00:00Z",
            "2026-12-02T01:30:00Z",
        ),
        // Far east of UTC, where the local day is already tomorrow.
        (
            "{4}",
            "00:15",
            60,
            "Pacific/Auckland",
            "2026-12-02T11:30:00Z",
            "2026-12-02T11:15:00Z",
            "2026-12-02T12:15:00Z",
        ),
        // Clocks go forward: over at 07:00 local time as usual, not at 08:00.
        (
            "{6}",
            "23:00",
            480,
            "America/New_York",
            "2027-03-14T05:00:00Z",
            "2027-03-14T04:00:00Z",
            "2027-03-14T11:00:00Z",
        ),
        // Clocks go back: over after eight hours, at 06:00 local time.
        (
            "{6}",
            "23:00",
            480,
            "America/New_York",
            "2027-11-07T05:00:00Z",
            "2027-11-07T03:00:00Z",
            "2027-11-07T11:00:00Z",
        ),
        // 02:30 to 03:30 does not exist on that day; the next one does.
        (
            "{7}",
            "02:30",
            60,
            "America/New_York",
            "2027-03-08T12:00:00Z",
            "2027-03-21T06:30:00Z",
            "2027-03-21T07:30:00Z",
        ),
    ];
    for (days, start, mins, zone, at, from, to) in cases {
        let (s, e): (DateTime<Utc>, DateTime<Utc>) = sqlx::query_as(
            "select starts_at, ends_at from tenant.patch_window(
                 $1::text::smallint[], $2::text::time, $3, $4, $5::text::timestamptz)",
        )
        .bind(days)
        .bind(start)
        .bind(mins)
        .bind(zone)
        .bind(at)
        .fetch_one(&pool)
        .await
        .unwrap();
        let t = |s: &str| s.parse::<DateTime<Utc>>().unwrap();
        assert_eq!((s, e), (t(from), t(to)), "{zone} {at}");
    }
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn only_the_right_people_decide(pool: PgPool) {
    let a = client(&pool, "A", true).await;
    let b = client(&pool, "B", true).await;
    for (n, c) in [(1, a), (2, b)] {
        let d = device(&pool, c, n, "active").await;
        let up = vec![update(W1, "security", None)];
        store(&pool, c.0, d, scan("windows", 0, 1, up)).await;
    }
    let mut tx = begin_scoped(&pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    shell::upsert_technician(&mut tx, "tech-oid", "Tess Tech")
        .await
        .unwrap();
    shell::add_technician_client(&mut tx, "tech-oid", a.0)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let app = app(&pool).await;
    let integration = bearer(json!({"idtyp": "app", "azp": PSA, "roles": ["RMM.Integration"]}));
    let approve = json!({"updates": [{"source": "windows", "key": W1}], "decision": "approved"});
    let decisions = |c: Uuid| format!("/api/v1/clients/{c}/update-decisions");
    let policies = |c: Uuid| format!("/api/v1/clients/{c}/patch-policies");
    for (auth, client, want) in [
        (integration.clone(), a.0, StatusCode::FORBIDDEN),
        (tech(PSA), b.0, StatusCode::NOT_FOUND),
        (tech(PSA), a.0, StatusCode::NO_CONTENT),
    ] {
        let st = send(&app, "PUT", &decisions(client), &auth, approve.clone()).await;
        assert_eq!(st, want);
    }
    for auth in [integration.clone(), tech(PSA)] {
        for method in ["PUT", "DELETE"] {
            let st = send(&app, method, &policies(a.0), &auth, schedule()).await;
            assert_eq!(st, StatusCode::FORBIDDEN, "{method}");
        }
        assert_eq!(get(&app, &policies(a.0), &auth).await.0, StatusCode::OK);
    }
    // Reading another client's schedule is refused, and its update is
    // untouched by the approval at the first client.
    assert_eq!(
        get(&app, &policies(b.0), &tech(PSA)).await.0,
        StatusCode::NOT_FOUND
    );
    let (_, v) = get(&app, &format!("/api/v1/clients/{}/updates", b.0), &admin()).await;
    assert_eq!(v[0]["decision"], Value::Null);
    assert_eq!(v[0]["approved_count"], 0);
}

const DEV_KEY: &str = "-----BEGIN RSA PRIVATE KEY-----
MIIEowIBAAKCAQEAnwjZGao2uARmrdBW/iGXPrOmw0RZoMXO2hiNqo3Moq61Byvo
OuFnBCcIM5NHrOB9qxvKuhPS2MuzsCpm1PXNC80T/sH28J4XX2+IRFpF8ohQyBN8
N6zfoU+iUzRi+r0S63Gh81s2ySEJ2foLkLpPeHEgIQoMbDWH88oPIl76kZfW4rl4
KWCd4U3g6ATgDpT1GPeD6btEfAqetPPY8ZMmbwAqtn4x3KrazWuBMAM5PUyVpG8A
Se29uGszpsaifMVqICFmc+hjYZ8fQiwCxD1kVXKoEi3x+tP+S06CBQ7ab5OmWJi0
HT0spk0KPoelLvsK0KwCiPHPxS7J/uqU2aJaXwIDAQABAoIBABe5qTGz+//N4EeT
6jZ1amvXP0yoOLrMZ8SPnyrPhrTKXYVZXobSM50h+Y5ALZQz1WuedMr3xB/Fm+Pv
H3IrzVAyYwZBh4Zz/0aki+6ujPrWrT578a8YojAdgjjpes6vQFBRnniAphaxUBft
vqXztYFhVwq2xg2qmsKa5VEaXEU15nqi0EtYe5+VzZbOMI2NRJ2j5lW12S3yUo58
FbsTYbcoP5gXX1UKyq5qxRe8L8tt/OMyLyfujrOzN7UTVor1pNXDprhxPeOziZjP
kyXCYVb67rz+2KZMrYdD5a19j2MoxTzh+9y8X22kYUeOnhvCvjczEfs9jnulO0p/
kF6YCPECgYEA04Y1RV+RZxXDRJV+J6Yb/XpEMULmA9uM86XdsblRj29bk0AAgTNt
3oF7NdweSfJPpfY9RqaSQIFcRLURvb+zkycEfj5ippAeoLjNhMNY+gL4kSIhmQFU
nguv8ugeCP5OowdE0CfFSlXEa5mnKKMDh75WhY3Dw4RNUMhrThCSzscCgYEAwHlC
N39LvthIJr2fy44n5cPQ1TBLMAgdFrtwOF2yPQr0kFT5+VY0sUY3/6Scpz6v8oDk
6yYZ4cEngmd7CX4yfxbYWEzGUxbaFnj/6sM91Kv3Yw5hTCQC+xNOGO9ZKgeqcGH5
kAv69NOCtEYKoArOOHml66BOwkCgWxUQatYkX6kCgYEA0pQdnH7T5mhICZM6EIbR
/rsmAFS1YMnFvRo3ZqMzizQ1Wpaw6e8lRgppeuk0TjGpEXPe9OMHXqhqDwykKN8c
Czcgxf2dgGyh0Sepkq5Xei5S/0mXYRduAhlohM6IeDOUXcDyxLeTNbnE3coOG+qN
rSnUQQktBwxDXFTqXsEpJikCgYBFuuiJcJ3Be1vQZTyCI3NC44lB4ygqM5ZOSQPj
99X+FXz62T5i3Z9jZhwdisaSNLzLr3S/2GLiDfdBYDoL+2NR9bXVb6MeMRY7tASL
ScaZyN9sTKZlTlqiGaFemUAFYReXdXdTf3OgxQwCQanRx3hkr3W0ArTl3UH7HYuA
GSq+WQKBgDkV2DcRKvDK1RIlEPYSyXnP3V0xQ5j3s/xZbfqzqMq2SYYbPA3r23Ty
kj4UNoQqBmzJ5CVUWUx6MLTqX3IFCJErSXbfjiD6CSWl6rObT4VUOoeg9Qho2MBJ
SWf9oefLMwUqfemP0ZQM+bJ2VQMG5rll3zGtfkOS6T0JN70mQNIs
-----END RSA PRIVATE KEY-----
";
const DEV_PUB: &str = "-----BEGIN PUBLIC KEY-----
MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAnwjZGao2uARmrdBW/iGX
PrOmw0RZoMXO2hiNqo3Moq61ByvoOuFnBCcIM5NHrOB9qxvKuhPS2MuzsCpm1PXN
C80T/sH28J4XX2+IRFpF8ohQyBN8N6zfoU+iUzRi+r0S63Gh81s2ySEJ2foLkLpP
eHEgIQoMbDWH88oPIl76kZfW4rl4KWCd4U3g6ATgDpT1GPeD6btEfAqetPPY8ZMm
bwAqtn4x3KrazWuBMAM5PUyVpG8ASe29uGszpsaifMVqICFmc+hjYZ8fQiwCxD1k
VXKoEi3x+tP+S06CBQ7ab5OmWJi0HT0spk0KPoelLvsK0KwCiPHPxS7J/uqU2aJa
XwIDAQAB
-----END PUBLIC KEY-----
";
