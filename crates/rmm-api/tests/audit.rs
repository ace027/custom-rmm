//! Audit log read over HTTP: scoping per role, paging, cursor tampering,
//! self-auditing of every read, and `offline_since` on the device detail.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use rmm_api::auth::{AuthConfig, Authenticator, DEV_ISSUER, rsa_private_der_from_pem};
use rmm_api::{AppState, TrustRoots};
use rmm_db::repo::{self, NewDevice};
use rmm_db::scope::{Scope, begin_scoped};
use rmm_db::shell;
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use sqlx::types::Uuid;
use tower::ServiceExt;

const AUD: &str = "api://rmm-test";
const APP_ID: &str = "app-1";
const TECH: &str = "tech-1";

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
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
    bearer(json!({"name": "Admin", "roles": ["RMM.Admin"]}))
}

fn tech() -> String {
    bearer(json!({"sub": TECH, "oid": TECH, "name": "T", "roles": ["RMM.Technician"]}))
}

fn app() -> String {
    bearer(json!({"idtyp": "app", "azp": APP_ID, "roles": ["RMM.Integration"]}))
}

struct Ctx {
    app: Router,
    pool: PgPool,
    a: Uuid,
    b: Uuid,
    c: Uuid,
    dev_a: Uuid,
}

async fn seed_audit(pool: &PgPool, client: Option<Uuid>, n: usize) {
    for i in 0..n {
        sqlx::query(
            "insert into msp.audit_event (actor, action, client_id, target, detail)
             values ('seed', 'seed.op', $1, $2, '{}'::jsonb)",
        )
        .bind(client)
        .bind(format!("t{i}"))
        .execute(pool)
        .await
        .unwrap();
    }
}

async fn setup(pool: PgPool) -> Ctx {
    let mut tx = begin_scoped(&pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    let mut clients = vec![];
    for name in ["A", "B", "C"] {
        let c = repo::create_client(&mut tx, name).await.unwrap();
        let s = repo::create_site(&mut tx, c, "HQ", "UTC").await.unwrap();
        clients.push((c, s));
    }
    shell::upsert_technician(&mut tx, TECH, "Tech One")
        .await
        .unwrap();
    assert!(
        shell::add_technician_client(&mut tx, TECH, clients[0].0)
            .await
            .unwrap()
    );
    let dev_a = repo::insert_device(
        &mut tx,
        NewDevice {
            client_id: clients[0].0,
            site_id: clients[0].1,
            hw_fingerprint: vec![1; 32],
            fp_strength: "strong".into(),
            smbios_uuid: None,
            system_serial: None,
            board_serial: None,
            os_family: "linux".into(),
            hostname: "box-1".into(),
            status: "active".into(),
            possible_clone_of: None,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    for (i, psa) in [(0, "psa-a"), (1, "psa-b")] {
        sqlx::query("update tenant.client set psa_company_id = $2 where id = $1")
            .bind(clients[i].0)
            .bind(psa)
            .execute(&pool)
            .await
            .unwrap();
    }
    // A: 3, B: 2, C: 1, no client: 1.
    seed_audit(&pool, Some(clients[0].0), 3).await;
    seed_audit(&pool, Some(clients[1].0), 2).await;
    seed_audit(&pool, Some(clients[2].0), 1).await;
    seed_audit(&pool, None, 1).await;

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
    .with_integration_app_ids([APP_ID]);
    let state = AppState::new(
        api_pool,
        auth,
        None,
        TrustRoots::default(),
        "wss://nats.test".into(),
    );
    Ctx {
        app: rmm_api::router(state),
        pool,
        a: clients[0].0,
        b: clients[1].0,
        c: clients[2].0,
        dev_a,
    }
}

async fn get(ctx: &Ctx, path: &str, auth: Option<String>) -> (StatusCode, Value) {
    let mut req = Request::builder().method("GET").uri(path);
    if let Some(a) = auth {
        req = req.header("authorization", a);
    }
    let res = ctx
        .app
        .clone()
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = res.status();
    let b = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, serde_json::from_slice(&b).unwrap_or(Value::Null))
}

fn clients_of(page: &Value) -> Vec<Option<String>> {
    page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["client_id"].as_str().map(str::to_owned))
        .collect()
}

async fn count_reads(ctx: &Ctx) -> i64 {
    sqlx::query_scalar("select count(*) from msp.audit_event where action = 'audit.read'")
        .fetch_one(&ctx.pool)
        .await
        .unwrap()
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn admin_sees_every_row_including_no_client(pool: PgPool) {
    let ctx = setup(pool).await;
    let (s, v) = get(&ctx, "/api/v1/audit?action=seed.op", Some(admin())).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let cs = clients_of(&v);
    assert_eq!(cs.len(), 7);
    assert!(cs.contains(&None));
    // Newest first.
    let ids: Vec<i64> = v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_i64().unwrap())
        .collect();
    assert!(ids.windows(2).all(|w| w[0] > w[1]));
    assert!(v["next_cursor"].is_null());
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn technician_sees_only_assigned_clients(pool: PgPool) {
    let ctx = setup(pool).await;
    let (s, v) = get(&ctx, "/api/v1/audit?action=seed.op", Some(tech())).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(clients_of(&v), vec![Some(ctx.a.to_string()); 3]);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn integration_sees_only_linked_clients(pool: PgPool) {
    let ctx = setup(pool).await;
    let (s, v) = get(&ctx, "/api/v1/audit?action=seed.op", Some(app())).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let cs = clients_of(&v);
    assert_eq!(cs.len(), 5);
    assert!(cs.iter().all(|c| {
        c.as_deref() == Some(&ctx.a.to_string()) || c.as_deref() == Some(&ctx.b.to_string())
    }));
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn only_admins_see_registry_data(pool: PgPool) {
    let ctx = setup(pool).await;
    let value = |data: Value| json!({"name": "Pw", "size": 16, "truncated": false, "type": "REG_SZ", "data": data});
    let other =
        json!({"name": "o", "size": 2, "type": "OTHER", "data": {"code": 9, "hex": "s3cret"}});
    let service = json!({"name": "Spooler", "status": "running"});
    let rows = [
        (
            "tools.request",
            json!({"op": "registry.set_value", "params": {
            "path": "HKLM\\SOFTWARE\\X", "name": "Pw",
            "value": {"type": "REG_SZ", "data": "s3cret"}}}),
        ),
        (
            "tools.result",
            json!({"op": "registry.set_value",
            "before": value(json!("s3cret")), "after": value(json!(["s3cret"]))}),
        ),
        (
            "tools.result",
            json!({"op": "registry.delete_key",
            "before": {"keys": [{"path": "HKLM\\SOFTWARE\\X", "values": [value(json!("s3cret")), other]}]}}),
        ),
        (
            "tools.result",
            json!({"op": "services.stop", "before": service}),
        ),
        // Other events keep their detail.
        ("seed.detail", json!({"data": "kept"})),
    ];
    for (action, detail) in &rows {
        sqlx::query(
            "insert into msp.audit_event (actor, action, client_id, target, detail)
             values ('seed', $1, $2, 't', $3)",
        )
        .bind(action)
        .bind(ctx.a)
        .bind(detail)
        .execute(&ctx.pool)
        .await
        .unwrap();
    }
    let details = |page: &Value| -> Vec<Value> {
        let items = page["items"].as_array().unwrap();
        let mut d: Vec<Value> = items
            .iter()
            .filter(|i| i["actor"] == "seed" && i["action"] != "seed.op")
            .map(|i| i["detail"].clone())
            .collect();
        d.reverse();
        d
    };
    let (s, v) = get(&ctx, "/api/v1/audit", Some(admin())).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let all: Vec<Value> = rows.iter().map(|(_, d)| d.clone()).collect();
    assert_eq!(details(&v), all);

    for caller in [tech(), app()] {
        let (s, v) = get(&ctx, "/api/v1/audit", Some(caller)).await;
        assert_eq!(s, StatusCode::OK, "{v}");
        assert!(!v.to_string().contains("s3cret"), "{v}");
        let d = details(&v);
        assert_eq!(d.len(), rows.len());
        assert_eq!(
            d[0]["params"],
            json!({"path": "HKLM\\SOFTWARE\\X", "name": "Pw",
                   "value": {"type": "REG_SZ", "hidden": true}})
        );
        let hidden =
            json!({"name": "Pw", "size": 16, "truncated": false, "type": "REG_SZ", "hidden": true});
        assert_eq!((&d[1]["before"], &d[1]["after"]), (&hidden, &hidden));
        assert_eq!(d[2]["before"]["keys"][0]["values"][1]["type"], "OTHER");
        assert_eq!(&d[3..], &all[3..]);
    }
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn technician_without_clients_sees_nothing(pool: PgPool) {
    let ctx = setup(pool).await;
    let mut tx = begin_scoped(&ctx.pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    shell::upsert_technician(&mut tx, "tech-2", "Tech Two")
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let other = bearer(
        json!({"sub": "tech-2", "oid": "tech-2", "name": "T2", "roles": ["RMM.Technician"]}),
    );
    let (s, v) = get(&ctx, "/api/v1/audit", Some(other)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v["items"].as_array().unwrap().is_empty());
    // The empty read is still audited.
    assert_eq!(count_reads(&ctx).await, 1);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn client_filter_outside_scope_is_empty_and_not_planted(pool: PgPool) {
    let ctx = setup(pool).await;
    let (s, v) = get(
        &ctx,
        &format!("/api/v1/audit?client_id={}", ctx.c),
        Some(tech()),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v["items"].as_array().unwrap().is_empty());
    // The probe is recorded, but not inside the other client's trail.
    let planted: i64 = sqlx::query_scalar(
        "select count(*) from msp.audit_event where action = 'audit.read' and client_id = $1",
    )
    .bind(ctx.c)
    .fetch_one(&ctx.pool)
    .await
    .unwrap();
    assert_eq!(planted, 0);
    assert_eq!(count_reads(&ctx).await, 1);

    let (s, v) = get(
        &ctx,
        &format!("/api/v1/audit?action=seed.op&client_id={}", ctx.b),
        Some(admin()),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["items"].as_array().unwrap().len(), 2);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn paging_with_limit_two_visits_every_row_once(pool: PgPool) {
    let ctx = setup(pool).await;
    let mut seen = vec![];
    let mut cursor: Option<String> = None;
    for _ in 0..10 {
        let mut path = "/api/v1/audit?action=seed.op&limit=2".to_string();
        if let Some(c) = &cursor {
            path.push_str(&format!("&cursor={c}"));
        }
        let (s, v) = get(&ctx, &path, Some(admin())).await;
        assert_eq!(s, StatusCode::OK, "{v}");
        for i in v["items"].as_array().unwrap() {
            seen.push(i["id"].as_i64().unwrap());
        }
        cursor = v["next_cursor"].as_str().map(str::to_owned);
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(seen.len(), 7);
    let mut dedup = seen.clone();
    dedup.sort_unstable();
    dedup.dedup();
    assert_eq!(dedup.len(), 7);
    assert!(seen.windows(2).all(|w| w[0] > w[1]));
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn bad_limit_and_tampered_cursors_are_rejected(pool: PgPool) {
    let ctx = setup(pool).await;
    for q in ["limit=0", "limit=201", "cursor=!!", "cursor=AAAA"] {
        let (s, _) = get(&ctx, &format!("/api/v1/audit?{q}"), Some(admin())).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{q}");
    }
    let long = "x".repeat(129);
    let (s, _) = get(&ctx, &format!("/api/v1/audit?action={long}"), Some(admin())).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    // A real cursor is bound to its filters and to its bytes.
    let (_, v) = get(&ctx, "/api/v1/audit?action=seed.op&limit=2", Some(admin())).await;
    let c = v["next_cursor"].as_str().unwrap().to_string();
    let (s, _) = get(
        &ctx,
        &format!("/api/v1/audit?action=other&cursor={c}"),
        Some(admin()),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let mut bytes = c.into_bytes();
    bytes[2] = if bytes[2] == b'A' { b'B' } else { b'A' };
    let tampered = String::from_utf8(bytes).unwrap();
    let (s, _) = get(
        &ctx,
        &format!("/api/v1/audit?action=seed.op&cursor={tampered}"),
        Some(admin()),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn every_read_is_audited_with_the_callers_identity(pool: PgPool) {
    let ctx = setup(pool).await;
    assert_eq!(count_reads(&ctx).await, 0);
    let (s, _) = get(
        &ctx,
        &format!("/api/v1/audit?client_id={}&limit=1", ctx.a),
        Some(tech()),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(count_reads(&ctx).await, 1);
    let row: (String, Option<Uuid>, String, Value) = sqlx::query_as(
        "select actor, client_id, target, detail from msp.audit_event where action = 'audit.read'",
    )
    .fetch_one(&ctx.pool)
    .await
    .unwrap();
    assert_eq!(row.0, TECH.to_string());
    assert_eq!(row.1, Some(ctx.a));
    assert_eq!(row.2, "audit");
    assert_eq!(row.3["count"], 1);
    assert_eq!(row.3["client_id"], ctx.a.to_string());

    // A later read lists the earlier audit.read.
    let (_, v) = get(&ctx, "/api/v1/audit?action=audit.read", Some(admin())).await;
    assert_eq!(v["items"].as_array().unwrap().len(), 1);
    assert_eq!(v["items"][0]["actor"], row.0);
    assert_eq!(count_reads(&ctx).await, 2);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn auth_is_enforced(pool: PgPool) {
    let ctx = setup(pool).await;
    let (s, _) = get(&ctx, "/api/v1/audit", None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let roleless = bearer(json!({"name": "Nobody", "roles": []}));
    let (s, _) = get(&ctx, "/api/v1/audit", Some(roleless)).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    assert_eq!(count_reads(&ctx).await, 0);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn device_detail_and_list_show_offline_since(pool: PgPool) {
    let ctx = setup(pool).await;
    let path = format!("/api/v1/devices/{}", ctx.dev_a);
    let (s, v) = get(&ctx, &path, Some(admin())).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v["offline_since"].is_null());

    sqlx::query("update tenant.device set offline_since = now() where id = $1")
        .bind(ctx.dev_a)
        .execute(&ctx.pool)
        .await
        .unwrap();
    let (_, v) = get(&ctx, &path, Some(admin())).await;
    assert!(v["offline_since"].as_str().is_some(), "{v}");
    let (_, v) = get(&ctx, "/api/v1/devices", Some(admin())).await;
    assert!(v["items"][0]["offline_since"].as_str().is_some(), "{v}");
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
