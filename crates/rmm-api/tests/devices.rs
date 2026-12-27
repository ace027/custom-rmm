//! Device list and detail routes over HTTP, against a database with dev-issuer
//! tokens: filters, signed cursors and cross-client isolation per role.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use rmm_api::auth::{AuthConfig, Authenticator, DEV_ISSUER, rsa_private_der_from_pem};
use rmm_api::{AppState, TrustRoots};
use rmm_db::repo::{self, NewAgent, NewDevice};
use rmm_db::scope::{Scope, begin_scoped};
use rmm_db::shell;
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use sqlx::types::Uuid;
use sqlx::types::chrono::DateTime;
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
    /// Active, not linked to the PSA.
    c: Uuid,
    /// Devices of A (3), B (2), C (1).
    dev_a: Vec<Uuid>,
    dev_b: Vec<Uuid>,
    dev_c: Uuid,
}

async fn seed_device(pool: &PgPool, client: Uuid, site: Uuid, n: u8) -> Uuid {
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
    repo::insert_agent(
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
    device
}

/// Wait until every device is below the visibility horizon. The horizon is
/// cluster-wide, so an open transaction in a concurrent test database can
/// briefly hide freshly committed rows.
async fn settle(pool: &PgPool) {
    for _ in 0..200 {
        let (all, visible): (i64, i64) = sqlx::query_as(
            "select count(*), count(*) filter (where change_xid < pg_snapshot_xmin(pg_current_snapshot()))
             from tenant.device",
        )
        .fetch_one(pool)
        .await
        .unwrap();
        if all == visible {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("devices never became visible");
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
    let mut dev_a = vec![];
    for n in 1..=3 {
        dev_a.push(seed_device(&pool, clients[0].0, clients[0].1, n).await);
    }
    let mut dev_b = vec![];
    for n in 4..=5 {
        dev_b.push(seed_device(&pool, clients[1].0, clients[1].1, n).await);
    }
    let dev_c = seed_device(&pool, clients[2].0, clients[2].1, 6).await;

    settle(&pool).await;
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

fn ids(page: &Value) -> Vec<Uuid> {
    page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["id"].as_str().unwrap().parse().unwrap())
        .collect()
}

async fn list(ctx: &Ctx, query: &str, auth: String) -> Vec<Uuid> {
    let (s, v) = get(ctx, &format!("/api/v1/devices{query}"), Some(auth)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    ids(&v)
}

fn sorted(mut v: Vec<Uuid>) -> Vec<Uuid> {
    v.sort();
    v
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn admin_lists_everything(pool: PgPool) {
    let ctx = setup(pool).await;
    let mut want: Vec<Uuid> = ctx.dev_a.iter().chain(&ctx.dev_b).copied().collect();
    want.push(ctx.dev_c);
    assert_eq!(sorted(list(&ctx, "", admin()).await), sorted(want));
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn technician_is_confined_to_assigned_clients(pool: PgPool) {
    let ctx = setup(pool).await;
    assert_eq!(
        sorted(list(&ctx, "", tech()).await),
        sorted(ctx.dev_a.clone())
    );
    // Asking for another client's devices yields nothing, not an error.
    assert!(
        list(&ctx, &format!("?client_id={}", ctx.b), tech())
            .await
            .is_empty()
    );
    let (s, _) = get(
        &ctx,
        &format!("/api/v1/devices/{}", ctx.dev_b[0]),
        Some(tech()),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = get(
        &ctx,
        &format!("/api/v1/devices/{}", ctx.dev_a[0]),
        Some(tech()),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn integration_sees_linked_clients_only(pool: PgPool) {
    let ctx = setup(pool).await;
    let want: Vec<Uuid> = ctx.dev_a.iter().chain(&ctx.dev_b).copied().collect();
    assert_eq!(sorted(list(&ctx, "", app()).await), sorted(want));
    let (s, _) = get(&ctx, &format!("/api/v1/devices/{}", ctx.dev_c), Some(app())).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert!(
        list(&ctx, &format!("?client_id={}", ctx.c), app())
            .await
            .is_empty()
    );
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn filters_narrow_the_list(pool: PgPool) {
    let ctx = setup(pool).await;
    assert_eq!(
        sorted(list(&ctx, &format!("?client_id={}", ctx.b), admin()).await),
        sorted(ctx.dev_b.clone())
    );
    assert_eq!(
        sorted(list(&ctx, &format!("?site_id={}", ctx.site_a), admin()).await),
        sorted(ctx.dev_a.clone())
    );
    sqlx::query("update tenant.device set status = 'flagged' where id = $1")
        .bind(ctx.dev_b[0])
        .execute(&ctx.pool)
        .await
        .unwrap();
    assert_eq!(
        list(&ctx, "?status=flagged", admin()).await,
        vec![ctx.dev_b[0]]
    );
    assert_eq!(list(&ctx, "?status=active", admin()).await.len(), 5);
    let (s, _) = get(&ctx, "/api/v1/devices?status=bogus", Some(admin())).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    assert_eq!(
        list(&ctx, "?updated_since=2000-01-01T00:00:00Z", admin())
            .await
            .len(),
        6
    );
    // The future matches nothing.
    assert!(
        list(&ctx, "?updated_since=2999-01-01T00:00:00Z", admin())
            .await
            .is_empty()
    );
    let (s, _) = get(
        &ctx,
        "/api/v1/devices?updated_since=yesterday",
        Some(admin()),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn paging_visits_every_row_once(pool: PgPool) {
    let ctx = setup(pool).await;
    let mut seen = vec![];
    let mut cursor: Option<String> = None;
    let mut pages = 0;
    loop {
        let q = match &cursor {
            Some(c) => format!("/api/v1/devices?limit=2&cursor={c}"),
            None => "/api/v1/devices?limit=2".into(),
        };
        let (s, v) = get(&ctx, &q, Some(admin())).await;
        assert_eq!(s, StatusCode::OK, "{v}");
        seen.extend(ids(&v));
        pages += 1;
        cursor = v["next_cursor"].as_str().map(str::to_owned);
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(pages, 3);
    assert_eq!(seen.len(), 6);
    assert_eq!(sorted(seen.clone()).len(), 6);
    let mut dedup = seen.clone();
    dedup.sort();
    dedup.dedup();
    assert_eq!(dedup.len(), 6);

    // A page that is exactly full carries no cursor.
    let (_, v) = get(&ctx, "/api/v1/devices?limit=6", Some(admin())).await;
    assert!(v["next_cursor"].is_null());
    assert_eq!(ids(&v).len(), 6);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn since_seq_resumes_after_a_change(pool: PgPool) {
    let ctx = setup(pool).await;
    let (_, v) = get(&ctx, "/api/v1/devices", Some(admin())).await;
    // The plain list is ordered by id; the high-water mark is the largest seq.
    let seq = v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["change_seq"].as_i64().unwrap())
        .max()
        .unwrap();
    assert!(
        list(&ctx, &format!("?since_seq={seq}"), admin())
            .await
            .is_empty()
    );
    sqlx::query("update tenant.device set hostname = 'renamed' where id = $1")
        .bind(ctx.dev_a[0])
        .execute(&ctx.pool)
        .await
        .unwrap();
    settle(&ctx.pool).await;
    let got = list(&ctx, &format!("?since_seq={seq}"), admin()).await;
    assert_eq!(got, vec![ctx.dev_a[0]]);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn bad_limits_and_cursors_are_rejected(pool: PgPool) {
    let ctx = setup(pool).await;
    for q in ["limit=201", "limit=0", "limit=-1"] {
        let (s, _) = get(&ctx, &format!("/api/v1/devices?{q}"), Some(admin())).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{q}");
    }
    let (s, _) = get(&ctx, "/api/v1/devices?limit=200", Some(admin())).await;
    assert_eq!(s, StatusCode::OK);

    let (_, v) = get(&ctx, "/api/v1/devices?limit=2", Some(admin())).await;
    let c = v["next_cursor"].as_str().unwrap().to_owned();

    // Flip the first character: tampered token.
    let mut t = c.clone();
    let first = if t.starts_with('A') { "B" } else { "A" };
    t.replace_range(0..1, first);
    let (s, _) = get(
        &ctx,
        &format!("/api/v1/devices?limit=2&cursor={t}"),
        Some(admin()),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = get(&ctx, "/api/v1/devices?cursor=garbage", Some(admin())).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    // Bound to its filter set.
    let (s, _) = get(
        &ctx,
        &format!("/api/v1/devices?limit=2&status=active&cursor={c}"),
        Some(admin()),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = get(
        &ctx,
        &format!("/api/v1/devices?limit=2&cursor={c}"),
        Some(admin()),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn detail_returns_inventory_and_agent(pool: PgPool) {
    let ctx = setup(pool).await;
    sqlx::query(
        "update tenant.device set os_version = '24.04', cpu_model = 'EPYC', cpu_cores = 8,
                ram_bytes = 17179869184, disk_total_bytes = 1000, disk_free_bytes = 400,
                inventory = $2, inventory_at = now()
         where id = $1",
    )
    .bind(ctx.dev_a[0])
    .bind(json!({"volumes": [{"mount": "/", "total": 1000}], "bios": "x"}))
    .execute(&ctx.pool)
    .await
    .unwrap();

    let (s, v) = get(
        &ctx,
        &format!("/api/v1/devices/{}", ctx.dev_a[0]),
        Some(admin()),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["client_id"], ctx.a.to_string());
    assert_eq!(v["os_version"], "24.04");
    assert_eq!(v["cpu_model"], "EPYC");
    assert_eq!(v["cpu_cores"], 8);
    assert_eq!(v["ram_bytes"], 17_179_869_184_i64);
    assert_eq!(v["disk_free_bytes"], 400);
    assert_eq!(v["volumes"], json!([{"mount": "/", "total": 1000}]));
    assert_eq!(v["inventory"]["bios"], "x");
    assert_eq!(v["agent"]["version"], "0.1.0");

    // No inventory yet: volumes default to an empty list.
    let (s, v) = get(
        &ctx,
        &format!("/api/v1/devices/{}", ctx.dev_a[1]),
        Some(admin()),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["volumes"], json!([]));
    assert!(v["inventory"].is_null());

    let (s, _) = get(
        &ctx,
        &format!("/api/v1/devices/{}", Uuid::new_v4()),
        Some(admin()),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn auth_is_enforced(pool: PgPool) {
    let ctx = setup(pool).await;
    let (s, _) = get(&ctx, "/api/v1/devices", None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let roleless = bearer(json!({"name": "Nobody", "roles": []}));
    let (s, _) = get(&ctx, "/api/v1/devices", Some(roleless.clone())).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _) = get(
        &ctx,
        &format!("/api/v1/devices/{}", ctx.dev_a[0]),
        Some(roleless),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
}

/// Every field of the stored document, so a route that drops one fails.
fn security_checks() -> rmm_proto::security::SecurityChecks {
    use rmm_proto::security::*;
    let product = Product {
        name: "Windows Defender".into(),
        enabled: true,
        up_to_date: Some(true),
        definitions_age_days: Some(3),
    };
    SecurityChecks {
        encryption: Ok(Encryption {
            protected: false,
            state: Some(EncryptionState::Encrypted),
        })
        .into(),
        tpm: Ok(Tpm {
            present: true,
            version: Some("2.0".into()),
        })
        .into(),
        secure_boot: Ok(true).into(),
        antivirus: Ok(Antivirus {
            source: AntivirusSource::SecurityCenter,
            products: vec![product.clone()],
        })
        .into(),
        firewall: Ok(Firewall {
            domain: true,
            private: true,
            public: false,
            other_products: Some(vec![product]),
        })
        .into(),
        administrators: Ok(Administrators {
            members: vec![Member {
                sid: "S-1-5-21-1-2-3-500".into(),
                name: Some("PC\\Administrator".into()),
                kind: MemberKind::User,
                disabled: Some(true),
            }],
            truncated: true,
        })
        .into(),
        remote_desktop: Ok(RemoteDesktop {
            enabled: true,
            nla_required: Some(false),
        })
        .into(),
        smb1: Err("the file server does not say".into()).into(),
        uac: Ok(false).into(),
    }
}

async fn store_security(ctx: &Ctx, client: Uuid, device: Uuid, secs: i64, doc: &Value) -> bool {
    let mut tx = begin_scoped(&ctx.pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    // The role ingest writes with, so its grants are covered.
    sqlx::query("set local role rmm_ingest")
        .execute(&mut *tx)
        .await
        .unwrap();
    let at = DateTime::from_timestamp(1_765_000_000 + secs, 0).unwrap();
    let stored = rmm_db::security::store(&mut tx, client, device, at, doc)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    stored
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn security_status_lists_windows_devices(pool: PgPool) {
    let ctx = setup(pool).await;
    // Everything but one device of A runs Windows.
    sqlx::query("update tenant.device set os_family = 'windows' where id <> $1")
        .bind(ctx.dev_a[0])
        .execute(&ctx.pool)
        .await
        .unwrap();
    let doc = serde_json::to_value(security_checks()).unwrap();
    let (a, dev) = (ctx.a, ctx.dev_a[1]);
    assert!(store_security(&ctx, a, dev, 60, &json!({"uac": {"value": true}})).await);
    assert!(store_security(&ctx, a, dev, 120, &doc).await);
    assert!(!store_security(&ctx, a, dev, 0, &json!({})).await, "older");
    assert!(store_security(&ctx, ctx.b, ctx.dev_b[0], 0, &json!({})).await);

    let mut seen = Vec::new();
    let mut path = "/api/v1/security-status?limit=2".to_owned();
    loop {
        let (st, v) = get(&ctx, &path, Some(admin())).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        seen.extend(v["items"].as_array().unwrap().clone());
        match v["next_cursor"].as_str() {
            Some(n) => path = format!("/api/v1/security-status?limit=2&cursor={n}"),
            None => break,
        }
    }
    assert_eq!(seen.len(), 5, "the Linux device is left out");
    let of = |id: Uuid| {
        seen.iter()
            .find(|i| i["device_id"] == id.to_string())
            .unwrap()
    };
    assert_eq!(of(dev)["checks"], doc);
    assert!(of(dev)["checked_at"].is_string());
    // Never reported, and reported without a setting: neither reads as "off".
    let never = of(ctx.dev_a[2]);
    assert_eq!(
        (&never["checked_at"], &never["checks"]),
        (&Value::Null, &Value::Null)
    );
    assert_eq!(of(ctx.dev_b[0])["checks"]["uac"]["value"], Value::Null);

    // A technician sees assigned clients, the integration linked ones.
    let expect = [(tech(), 2), (app(), 4)];
    for (auth, count) in expect {
        let (st, v) = get(&ctx, "/api/v1/security-status", Some(auth)).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(v["items"].as_array().unwrap().len(), count, "{v}");
    }
    let one = format!("/api/v1/security-status?client_id={}", ctx.b);
    let (_, v) = get(&ctx, &one, Some(admin())).await;
    assert_eq!(v["items"].as_array().unwrap().len(), 2);
    let (_, v) = get(&ctx, &one, Some(tech())).await;
    assert_eq!(v["items"], json!([]));

    let (st, _) = get(&ctx, "/api/v1/security-status?limit=0", Some(admin())).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = get(&ctx, "/api/v1/security-status", None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
}

/// Names and versions, and whether some are missing; or why there is no list.
type Found<'a> = Result<(&'a [(&'a str, &'a str)], bool), &'a str>;

async fn store_software(
    ctx: &Ctx,
    client: Uuid,
    device: Uuid,
    secs: i64,
    found: Found<'_>,
) -> bool {
    use rmm_proto::software::{Program, ProgramList};
    let list = found.map(|(programs, incomplete)| {
        let programs = programs.iter().map(|(name, version)| Program {
            name: (*name).into(),
            version: Some((*version).into()),
            publisher: None,
        });
        ProgramList::new(programs, incomplete)
    });
    let new = rmm_db::software::NewList {
        programs: list
            .as_ref()
            .ok()
            .map(|l| serde_json::to_value(&l.programs).unwrap()),
        incomplete: list.as_ref().is_ok_and(|l| l.incomplete),
        error: list.err().map(Into::into),
    };
    let mut tx = begin_scoped(&ctx.pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    sqlx::query("set local role rmm_ingest")
        .execute(&mut *tx)
        .await
        .unwrap();
    let at = DateTime::from_timestamp(1_765_000_000 + secs, 0).unwrap();
    let stored = rmm_db::software::store(&mut tx, client, device, at, &new)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    stored
}

async fn all_pages(ctx: &Ctx, path: &str) -> Vec<Value> {
    let mut seen = Vec::new();
    let mut next = path.to_owned();
    loop {
        let (st, v) = get(ctx, &next, Some(admin())).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        seen.extend(v["items"].as_array().unwrap().clone());
        match v["next_cursor"].as_str() {
            Some(n) => next = format!("{path}&cursor={n}"),
            None => return seen,
        }
    }
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn installed_programs_are_grouped_per_client(pool: PgPool) {
    let ctx = setup(pool).await;
    sqlx::query("update tenant.device set os_family = 'windows'")
        .execute(&ctx.pool)
        .await
        .unwrap();
    let (a, [d0, d1, d2]) = (ctx.a, [ctx.dev_a[0], ctx.dev_a[1], ctx.dev_a[2]]);
    let old: &[_] = &[("Gone", "1")];
    let first: &[_] = &[("App", "1"), ("Zip", "2")];
    let second: &[_] = &[("App", "1"), ("App", "2")];
    assert!(store_software(&ctx, a, d0, 0, Ok((old, false))).await);
    assert!(store_software(&ctx, a, d0, 60, Ok((first, false))).await);
    assert!(!store_software(&ctx, a, d0, 30, Ok((old, false))).await);
    assert!(store_software(&ctx, a, d1, 0, Ok((second, true))).await);
    assert!(store_software(&ctx, a, d2, 0, Err("no access")).await);
    assert!(store_software(&ctx, ctx.b, ctx.dev_b[0], 0, Ok((old, false))).await);

    let programs = format!("/api/v1/software?client_id={a}");
    let items = all_pages(&ctx, &format!("{programs}&limit=1")).await;
    let mut got: Vec<_> = items
        .iter()
        .map(|i| {
            assert_eq!(i["publisher"], Value::Null);
            let mut ids: Vec<_> = i["device_ids"].as_array().unwrap().clone();
            ids.sort_by_key(ToString::to_string);
            (i["name"].clone(), i["version"].clone(), ids)
        })
        .collect();
    got.sort_by_key(|(n, v, _)| format!("{n}{v}"));
    let mut both = vec![json!(d0), json!(d1)];
    both.sort_by_key(ToString::to_string);
    assert_eq!(
        got,
        [
            (json!("App"), json!("1"), both),
            (json!("App"), json!("2"), vec![json!(d1)]),
            (json!("Zip"), json!("2"), vec![json!(d0)]),
        ],
        "each program once, and nothing of an older report or another client"
    );

    // Unknown, unreadable and cut lists can be told apart from an empty one.
    let states = all_pages(&ctx, "/api/v1/software-status?limit=2").await;
    assert_eq!(states.len(), 6);
    let of = |id: Uuid| {
        let i = states.iter().find(|i| i["device_id"] == json!(id)).unwrap();
        assert_eq!(i["checked_at"].is_null(), i["incomplete"].is_null());
        (&i["programs"], &i["error"], &i["incomplete"])
    };
    let null = &Value::Null;
    assert_eq!(of(d0), (&json!(2), null, &json!(false)));
    assert_eq!(of(d1), (&json!(2), null, &json!(true)));
    assert_eq!(of(d2), (null, &json!("no access"), &json!(false)));
    assert_eq!(of(ctx.dev_b[1]), (null, null, null));

    // Another client's programs are not visible to a technician.
    let other = format!("/api/v1/software?client_id={}", ctx.b);
    let (_, v) = get(&ctx, &other, Some(admin())).await;
    assert_eq!(v["items"].as_array().unwrap().len(), 1);
    let (st, v) = get(&ctx, &other, Some(tech())).await;
    assert_eq!((st, &v["items"]), (StatusCode::OK, &json!([])));
    let (_, v) = get(&ctx, "/api/v1/software-status", Some(tech())).await;
    assert_eq!(v["items"].as_array().unwrap().len(), 3);

    // A cursor belongs to its client.
    let (_, v) = get(&ctx, &format!("{programs}&limit=1"), Some(admin())).await;
    let cursor = v["next_cursor"].as_str().unwrap();
    for bad in [
        format!("{other}&cursor={cursor}"),
        format!("{programs}&limit=201"),
        "/api/v1/software".to_owned(),
        "/api/v1/software-status?limit=0".to_owned(),
    ] {
        let (st, _) = get(&ctx, &bad, Some(admin())).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{bad}");
    }
    for path in [programs.as_str(), "/api/v1/software-status"] {
        let (st, _) = get(&ctx, path, None).await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);
    }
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
