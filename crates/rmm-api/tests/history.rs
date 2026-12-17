//! Event timeline, action-run list, enrollment-token list and revoke over HTTP:
//! paging, filters, cursors, per-role scoping and "a revoked token cannot enroll".
#![allow(clippy::unwrap_used, clippy::expect_used)]

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use ed25519_dalek::{Signer, SigningKey};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use rmm_api::auth::{AuthConfig, Authenticator, DEV_ISSUER, rsa_private_der_from_pem};
use rmm_api::{AppState, TrustRoots};
use rmm_db::repo::{self, NewAgent, NewDevice};
use rmm_db::scope::{Scope, begin_scoped};
use rmm_db::shell;
use rmm_proto::enroll::{EnrollRequest, HwFacts};
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use sqlx::types::Uuid;
use sqlx::{PgPool, Row};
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
    site_a: Uuid,
    b: Uuid,
    c: Uuid,
    dev_a: Uuid,
    dev_b: Uuid,
    dev_c: Uuid,
    agent_a: Uuid,
    /// Tokens of A (newest first is the reverse of this order) and of B.
    tokens_a: Vec<Uuid>,
    token_b: Uuid,
}

async fn seed_device(pool: &PgPool, client: Uuid, site: Uuid, n: u8) -> (Uuid, Uuid) {
    let mut tx = begin_scoped(pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    let device = repo::insert_device(
        &mut tx,
        NewDevice {
            client_id: client,
            site_id: site,
            hw_fingerprint: vec![n; 32],
            fp_strength: "strong".into(),
            smbios_uuid: None,
            system_serial: None,
            board_serial: None,
            os_family: "linux".into(),
            hostname: format!("box-{n}"),
            status: "active".into(),
            possible_clone_of: None,
        },
    )
    .await
    .unwrap();
    let agent = repo::insert_agent(
        &mut tx,
        NewAgent {
            client_id: client,
            device_id: device,
            credential_pubkey: [n; 32],
            nkey: format!("nkey-{n}"),
            version: "0.1.0".into(),
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    (device, agent)
}

#[allow(clippy::too_many_arguments)]
async fn insert_token(
    pool: &PgPool,
    client: Uuid,
    site: Uuid,
    mins_ago: i64,
    expires_hours: i64,
    max_uses: i32,
    uses: i32,
    revoked: bool,
) -> Uuid {
    sqlx::query_scalar(
        "insert into tenant.enrollment_token
           (client_id, site_id, token_hash, expires_at, max_uses, uses, revoked, created_by, created_at)
         values ($1, $2, $3, now() + make_interval(hours => $4::int), $5, $6, $7, 'seed',
                 now() - make_interval(mins => $8::int))
         returning id",
    )
    .bind(client)
    .bind(site)
    .bind(Uuid::new_v4().as_bytes().repeat(2))
    .bind(expires_hours as i32)
    .bind(max_uses)
    .bind(uses)
    .bind(revoked)
    .bind(mins_ago as i32)
    .fetch_one(pool)
    .await
    .unwrap()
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
    tx.commit().await.unwrap();
    for (i, psa) in [(0, "psa-a"), (1, "psa-b")] {
        sqlx::query("update tenant.client set psa_company_id = $2 where id = $1")
            .bind(clients[i].0)
            .bind(psa)
            .execute(&pool)
            .await
            .unwrap();
    }
    let (dev_a, agent_a) = seed_device(&pool, clients[0].0, clients[0].1, 1).await;
    let (dev_b, _) = seed_device(&pool, clients[1].0, clients[1].1, 2).await;
    let (dev_c, _) = seed_device(&pool, clients[2].0, clients[2].1, 3).await;

    // Events of A's device: five, two share a timestamp; types alternate.
    for (mins, ty) in [
        (0, "boot"),
        (10, "net"),
        (10, "boot"),
        (20, "net"),
        (30, "boot"),
    ] {
        sqlx::query(
            "insert into tenant.device_event (client_id, device_id, at, type, after)
             values ($1, $2, now() - make_interval(mins => $3), $4, '{}'::jsonb)",
        )
        .bind(clients[0].0)
        .bind(dev_a)
        .bind(60 - mins)
        .bind(ty)
        .execute(&pool)
        .await
        .unwrap();
    }
    // One event on B's device.
    sqlx::query(
        "insert into tenant.device_event (client_id, device_id, type) values ($1, $2, 'boot')",
    )
    .bind(clients[1].0)
    .bind(dev_b)
    .execute(&pool)
    .await
    .unwrap();

    // Five runs of A's device; two share a timestamp.
    sqlx::query(
        "insert into msp.action_definition (content_id, id, version, capability, envelope, uploaded_by)
         values ($1, 'act', 1, 'cap', $2, 'test')",
    )
    .bind(vec![7u8; 32])
    .bind(vec![1u8])
    .execute(&pool)
    .await
    .unwrap();
    for (mins, status) in [
        (0, "queued"),
        (10, "succeeded"),
        (10, "failed"),
        (20, "succeeded"),
        (30, "queued"),
    ] {
        sqlx::query(
            "insert into tenant.action_run
               (cmd_id, client_id, agent_id, device_id, definition_content_id, requested_by, status, created_at)
             values ($1, $2, $3, $4, $5, 'seed', $6, now() - make_interval(mins => $7))",
        )
        .bind(Uuid::new_v4())
        .bind(clients[0].0)
        .bind(agent_a)
        .bind(dev_a)
        .bind(vec![7u8; 32])
        .bind(status)
        .bind(60 - mins)
        .execute(&pool)
        .await
        .unwrap();
    }

    // Tokens of A, oldest first: active, expired, used up, revoked, active.
    let site = clients[0].1;
    let tokens_a = vec![
        insert_token(&pool, clients[0].0, site, 50, 24, 5, 0, false).await,
        insert_token(&pool, clients[0].0, site, 40, -1, 5, 0, false).await,
        insert_token(&pool, clients[0].0, site, 30, 24, 2, 2, false).await,
        insert_token(&pool, clients[0].0, site, 20, 24, 5, 0, true).await,
        insert_token(&pool, clients[0].0, site, 10, 24, 5, 1, false).await,
    ];
    let token_b = insert_token(&pool, clients[1].0, clients[1].1, 5, 24, 5, 0, false).await;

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
        site_a: clients[0].1,
        b: clients[1].0,
        c: clients[2].0,
        dev_a,
        dev_b,
        dev_c,
        agent_a,
        tokens_a,
        token_b,
    }
}

async fn send(ctx: &Ctx, method: &str, path: &str, auth: Option<String>) -> (StatusCode, Value) {
    let mut req = Request::builder().method(method).uri(path);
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

async fn get(ctx: &Ctx, path: &str, auth: Option<String>) -> (StatusCode, Value) {
    send(ctx, "GET", path, auth).await
}

async fn ok(ctx: &Ctx, path: &str, auth: String) -> Value {
    let (s, v) = get(ctx, path, Some(auth)).await;
    assert_eq!(s, StatusCode::OK, "{path}: {v}");
    v
}

fn field(page: &Value, key: &str) -> Vec<Value> {
    page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d[key].clone())
        .collect()
}

/// Walk every page of `base` (which already has a query string) with limit 2.
async fn walk(ctx: &Ctx, base: &str, key: &str) -> Vec<Value> {
    let mut seen = vec![];
    let mut cursor: Option<String> = None;
    loop {
        let q = match &cursor {
            Some(c) => format!("{base}&limit=2&cursor={c}"),
            None => format!("{base}&limit=2"),
        };
        let v = ok(ctx, &q, admin()).await;
        assert!(v["items"].as_array().unwrap().len() <= 2);
        seen.extend(field(&v, key));
        cursor = v["next_cursor"].as_str().map(str::to_owned);
        if cursor.is_none() {
            return seen;
        }
    }
}

async fn audit_count(pool: &PgPool, action: &str) -> i64 {
    sqlx::query("select count(*) from msp.audit_event where action = $1")
        .bind(action)
        .fetch_one(pool)
        .await
        .unwrap()
        .get(0)
}

fn tamper(c: &str) -> String {
    let mut t = c.to_owned();
    let first = if t.starts_with('A') { "B" } else { "A" };
    t.replace_range(0..1, first);
    t
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn events_page_newest_first_and_filter(pool: PgPool) {
    let ctx = setup(pool).await;
    let base = format!("/api/v1/devices/{}/events?x=1", ctx.dev_a);
    let ids = walk(&ctx, &base, "id").await;
    assert_eq!(ids.len(), 5);
    let mut want: Vec<i64> = ids.iter().map(|i| i.as_i64().unwrap()).collect();
    want.sort_unstable();
    want.dedup();
    assert_eq!(want.len(), 5, "each event exactly once");

    let all = ok(
        &ctx,
        &format!("/api/v1/devices/{}/events", ctx.dev_a),
        admin(),
    )
    .await;
    let ats = field(&all, "at");
    assert!(
        ats.windows(2)
            .all(|w| w[0].as_str().unwrap() >= w[1].as_str().unwrap())
    );
    assert!(all["next_cursor"].is_null());
    assert_eq!(field(&all, "type")[0], "boot");

    let boots = walk(&ctx, &format!("{base}&type=boot"), "type").await;
    assert_eq!(boots.len(), 3);
    assert!(boots.iter().all(|t| t == "boot"));

    // A device with no events yields an empty page.
    let v = ok(
        &ctx,
        &format!("/api/v1/devices/{}/events", ctx.dev_c),
        admin(),
    )
    .await;
    assert!(v["items"].as_array().unwrap().is_empty());
    assert!(v["next_cursor"].is_null());
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn events_reject_bad_input_and_scope(pool: PgPool) {
    let ctx = setup(pool).await;
    let base = format!("/api/v1/devices/{}/events", ctx.dev_a);
    for q in ["limit=0", "limit=201", "cursor=garbage"] {
        let (s, _) = get(&ctx, &format!("{base}?{q}"), Some(admin())).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{q}");
    }
    let v = ok(&ctx, &format!("{base}?limit=2"), admin()).await;
    let c = v["next_cursor"].as_str().unwrap();
    let (s, _) = get(
        &ctx,
        &format!("{base}?limit=2&cursor={}", tamper(c)),
        Some(admin()),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    // Bound to its filters.
    let (s, _) = get(
        &ctx,
        &format!("{base}?limit=2&type=net&cursor={c}"),
        Some(admin()),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    let (s, _) = get(&ctx, &base, None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, _) = get(
        &ctx,
        &format!("/api/v1/devices/{}/events", Uuid::new_v4()),
        Some(admin()),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    // Technician: assigned client only.
    ok(&ctx, &base, tech()).await;
    let (s, _) = get(
        &ctx,
        &format!("/api/v1/devices/{}/events", ctx.dev_b),
        Some(tech()),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    // Integration: linked clients only.
    ok(
        &ctx,
        &format!("/api/v1/devices/{}/events", ctx.dev_b),
        app(),
    )
    .await;
    let (s, _) = get(
        &ctx,
        &format!("/api/v1/devices/{}/events", ctx.dev_c),
        Some(app()),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn runs_page_filter_and_scope(pool: PgPool) {
    let ctx = setup(pool).await;
    let base = format!(
        "/api/v1/action-runs?client_id={}&device_id={}",
        ctx.a, ctx.dev_a
    );
    let ids = walk(&ctx, &base, "cmd_id").await;
    assert_eq!(ids.len(), 5);
    let mut dedup = ids.clone();
    dedup.sort_by_key(|v| v.as_str().unwrap().to_owned());
    dedup.dedup();
    assert_eq!(dedup.len(), 5);

    let all = ok(&ctx, &base, admin()).await;
    let times = field(&all, "created_at");
    assert!(
        times
            .windows(2)
            .all(|w| w[0].as_str().unwrap() >= w[1].as_str().unwrap())
    );
    assert_eq!(all["items"][0]["definition_content_id"], "07".repeat(32));

    let q = format!("{base}&status=succeeded");
    assert_eq!(field(&ok(&ctx, &q, admin()).await, "status").len(), 2);
    let q = format!("{base}&agent_id={}", ctx.agent_a);
    assert_eq!(field(&ok(&ctx, &q, admin()).await, "cmd_id").len(), 5);
    let q = format!("{base}&agent_id={}", Uuid::new_v4());
    assert!(field(&ok(&ctx, &q, admin()).await, "cmd_id").is_empty());

    for q in [
        format!("{base}&status=bogus"),
        format!("{base}&limit=0"),
        format!("{base}&cursor=garbage"),
        format!("/api/v1/action-runs?client_id={}", ctx.a),
        "/api/v1/action-runs".to_owned(),
    ] {
        let (s, _) = get(&ctx, &q, Some(admin())).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{q}");
    }
    let v = ok(&ctx, &format!("{base}&limit=2"), admin()).await;
    let c = v["next_cursor"].as_str().unwrap();
    let (s, _) = get(
        &ctx,
        &format!("{base}&limit=2&cursor={}", tamper(c)),
        Some(admin()),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    assert_eq!(field(&ok(&ctx, &base, tech()).await, "cmd_id").len(), 5);
    assert_eq!(field(&ok(&ctx, &base, app()).await, "cmd_id").len(), 5);
    // Another client's device under an assigned client id yields nothing.
    let other = format!(
        "/api/v1/action-runs?client_id={}&device_id={}",
        ctx.b, ctx.dev_a
    );
    assert!(field(&ok(&ctx, &other, admin()).await, "cmd_id").is_empty());
    let hidden = format!(
        "/api/v1/action-runs?client_id={}&device_id={}",
        ctx.b, ctx.dev_b
    );
    assert!(field(&ok(&ctx, &hidden, tech()).await, "cmd_id").is_empty());
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn tokens_list_state_filter_and_no_hash(pool: PgPool) {
    let ctx = setup(pool).await;
    let base = format!("/api/v1/enrollment-tokens?client_id={}", ctx.a);
    let ids = walk(&ctx, &base, "id").await;
    let newest_first: Vec<Value> = ctx
        .tokens_a
        .iter()
        .rev()
        .map(|t| json!(t.to_string()))
        .collect();
    assert_eq!(ids, newest_first);

    let all = ok(&ctx, &base, admin()).await;
    assert_eq!(
        field(&all, "state"),
        ["active", "revoked", "used_up", "expired", "active"]
    );
    for item in all["items"].as_array().unwrap() {
        let o = item.as_object().unwrap();
        assert!(!o.contains_key("token_hash") && !o.contains_key("token"));
    }

    for (st, n) in [
        ("active", 2),
        ("revoked", 1),
        ("expired", 1),
        ("used_up", 1),
    ] {
        let v = ok(&ctx, &format!("{base}&state={st}"), admin()).await;
        assert_eq!(field(&v, "state").len(), n, "{st}");
        assert!(field(&v, "state").iter().all(|s| s == st));
    }
    let v = ok(&ctx, &format!("{base}&site_id={}", ctx.site_a), admin()).await;
    assert_eq!(field(&v, "id").len(), 5);
    let v = ok(&ctx, &format!("{base}&site_id={}", Uuid::new_v4()), admin()).await;
    assert!(field(&v, "id").is_empty());

    for q in [
        format!("{base}&state=bogus"),
        format!("{base}&limit=201"),
        format!("{base}&cursor=garbage"),
        "/api/v1/enrollment-tokens".to_owned(),
    ] {
        let (s, _) = get(&ctx, &q, Some(admin())).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{q}");
    }
    let v = ok(&ctx, &format!("{base}&limit=2"), admin()).await;
    let c = v["next_cursor"].as_str().unwrap();
    let (s, _) = get(
        &ctx,
        &format!("{base}&limit=2&cursor={}", tamper(c)),
        Some(admin()),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    // Scoping: technician sees A, not B; Integration sees A and B, not C.
    assert_eq!(field(&ok(&ctx, &base, tech()).await, "id").len(), 5);
    let b = format!("/api/v1/enrollment-tokens?client_id={}", ctx.b);
    assert!(field(&ok(&ctx, &b, tech()).await, "id").is_empty());
    assert_eq!(field(&ok(&ctx, &b, app()).await, "id").len(), 1);
    let c = format!("/api/v1/enrollment-tokens?client_id={}", ctx.c);
    assert!(field(&ok(&ctx, &c, app()).await, "id").is_empty());
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn revoke_is_idempotent_audited_and_scoped(pool: PgPool) {
    let ctx = setup(pool).await;
    let path = |t: Uuid| format!("/api/v1/enrollment-tokens/{t}/revoke");
    let target = ctx.tokens_a[0];

    let (s, _) = send(&ctx, "POST", &path(target), Some(tech())).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _) = send(&ctx, "POST", &path(target), None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    assert_eq!(audit_count(&ctx.pool, "enrollment_token.revoke").await, 0);

    // Integration revokes; the second call is a quiet no-op.
    let (s, _) = send(&ctx, "POST", &path(target), Some(app())).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(audit_count(&ctx.pool, "enrollment_token.revoke").await, 1);
    let (s, _) = send(&ctx, "POST", &path(target), Some(app())).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(audit_count(&ctx.pool, "enrollment_token.revoke").await, 1);
    let v = ok(
        &ctx,
        &format!(
            "/api/v1/enrollment-tokens?client_id={}&state=revoked",
            ctx.a
        ),
        admin(),
    )
    .await;
    assert_eq!(field(&v, "id").len(), 2);

    let (s, _) = send(&ctx, "POST", &path(Uuid::new_v4()), Some(admin())).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    // Out of the technician's scope is not even visible (and not allowed anyway).
    let (s, _) = send(&ctx, "POST", &path(ctx.token_b), Some(tech())).await;
    assert_eq!(s, StatusCode::FORBIDDEN);

    // A token of a disabled client can still be revoked.
    sqlx::query("update tenant.client set status = 'disabled' where id = $1")
        .bind(ctx.b)
        .execute(&ctx.pool)
        .await
        .unwrap();
    let (s, _) = send(&ctx, "POST", &path(ctx.token_b), Some(admin())).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(audit_count(&ctx.pool, "enrollment_token.revoke").await, 2);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn integration_cannot_revoke_unlinked_client_token(pool: PgPool) {
    let ctx = setup(pool).await;
    let t = insert_token(
        &ctx.pool,
        ctx.c,
        {
            sqlx::query_scalar("select id from tenant.site where client_id = $1")
                .bind(ctx.c)
                .fetch_one(&ctx.pool)
                .await
                .unwrap()
        },
        1,
        24,
        5,
        0,
        false,
    )
    .await;
    let p = format!("/api/v1/enrollment-tokens/{t}/revoke");
    let (s, _) = send(&ctx, "POST", &p, Some(app())).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = send(&ctx, "POST", &p, Some(admin())).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
}

fn enroll_request(token: &str) -> EnrollRequest {
    let sk = SigningKey::from_bytes(&[9; 32]);
    let mut r = EnrollRequest {
        token: token.to_owned(),
        agent_pubkey: sk.verifying_key().to_bytes(),
        hw: HwFacts {
            smbios_uuid: Some("12345678-1234-1234-1234-123456789abc".into()),
            system_serial: Some("SN-1".into()),
            board_serial: Some("BOARD-9".into()),
            manufacturer: Some("Acme".into()),
            model: Some("X1".into()),
        },
        os_family: "windows".into(),
        os_version: "11".into(),
        hostname: "pc-1".into(),
        agent_version: "0.1.0".into(),
        ts: now(),
        proof: vec![],
    };
    r.proof = sk.sign(&r.signing_bytes()).to_bytes().to_vec();
    r
}

async fn post_enroll(ctx: &Ctx, r: &EnrollRequest) -> StatusCode {
    let req = Request::post("/v1/enroll")
        .header("content-type", "application/json")
        .body(Body::from(serde_json::to_vec(r).unwrap()))
        .unwrap();
    ctx.app.clone().oneshot(req).await.unwrap().status()
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn revoked_token_cannot_enroll(pool: PgPool) {
    let ctx = setup(pool).await;
    let req = Request::post("/api/v1/enrollment-tokens")
        .header("authorization", admin())
        .header("content-type", "application/json")
        .body(Body::from(
            json!({"client_id": ctx.a, "site_id": ctx.site_a, "expires_in_hours": 24,
                "max_uses": 5, "allow_reattach": false})
            .to_string(),
        ))
        .unwrap();
    let res = ctx.app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::CREATED);
    let body = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    let v: Value = serde_json::from_slice(&body).unwrap();
    let secret = v["token"].as_str().unwrap().to_owned();
    let id = v["token_id"].as_str().unwrap().to_owned();

    let (s, _) = send(
        &ctx,
        "POST",
        &format!("/api/v1/enrollment-tokens/{id}/revoke"),
        Some(admin()),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);

    // Same rejection tests/enroll.rs expects for an unusable token.
    assert_eq!(
        post_enroll(&ctx, &enroll_request(&secret)).await,
        StatusCode::UNAUTHORIZED
    );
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
