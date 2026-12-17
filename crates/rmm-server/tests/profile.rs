//! Production profile checks over plain variable maps.
#![allow(clippy::unwrap_used, clippy::expect_used)]

// The package has no library target, so the module is compiled in directly.
#[allow(dead_code)]
#[path = "../src/profile.rs"]
mod profile;

use std::collections::BTreeMap;

use profile::{Profile, Role, check};

const ROLES: [Role; 4] = [Role::Api, Role::Ingest, Role::Authd, Role::Results];

fn good() -> BTreeMap<String, String> {
    [
        ("RMM_ROOT_PUBKEYS", "aa"),
        ("RMM_DATABASE_URL", "postgres://rmm:s3cret@db:5432/rmm"),
        ("RMM_ENTRA_TENANT_ID", "tenant"),
        ("RMM_ENTRA_AUDIENCE", "api://rmm"),
        ("RMM_NATS_PUBLIC_URL", "wss://rmm.example.com/nats"),
        ("RMM_RECORDING_KEY_FILE", "/run/key"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect()
}

fn vars_of(role: Role, m: &BTreeMap<String, String>) -> Vec<&'static str> {
    check(role, m).into_iter().map(|x| x.var).collect()
}

fn with(k: &str, v: &str) -> BTreeMap<String, String> {
    let mut m = good();
    m.insert(k.to_string(), v.to_string());
    m
}

#[test]
fn clean_production_has_no_violations() {
    for role in ROLES {
        assert!(check(role, &good()).is_empty(), "{role:?}");
    }
}

#[test]
fn migrate_checks_only_the_database_password() {
    let only_url = with("RMM_DATABASE_URL", "postgres://rmm:s3cret@db/rmm")
        .into_iter()
        .filter(|(k, _)| k == "RMM_DATABASE_URL")
        .collect::<BTreeMap<_, _>>();
    assert!(check(Role::Migrate, &only_url).is_empty());
    let bad = with("RMM_DATABASE_URL", "postgres://rmm:@db/rmm");
    assert_eq!(vars_of(Role::Migrate, &bad), ["RMM_DATABASE_URL"]);
}

#[test]
fn each_shortcut_alone_is_one_violation() {
    let cases = [
        ("RMM_AUTH_ALLOW_DEV", "1"),
        ("RMM_AUTH_DEV_PUBKEY_FILE", "/x.pem"),
        (
            "RMM_WEBAUTHN_AAGUIDS",
            "aa, 726D6D2D6465762D66616B652D6B6579",
        ),
        (
            "RMM_WEBAUTHN_AAGUIDS",
            "726d6d2d-6465-762d-6661-6b652d6b6579",
        ),
        ("RMM_ROOT_PUBKEYS", ""),
        ("RMM_ENTRA_TENANT_ID", ""),
        ("RMM_ENTRA_AUDIENCE", ""),
        ("RMM_NATS_PUBLIC_URL", "ws://rmm.example.com/nats"),
        ("RMM_NATS_PUBLIC_URL", "wss://localhost:443/nats"),
        ("RMM_NATS_PUBLIC_URL", "wss://127.0.0.1/nats"),
        (
            "RMM_DATABASE_URL",
            "postgres://rmm:dev-only-pg-password@db/rmm",
        ),
        ("RMM_DATABASE_URL", "postgres://rmm@db/rmm"),
        ("RMM_RECORDING_KEY_FILE", ""),
    ];
    for (k, val) in cases {
        let got = vars_of(Role::Api, &with(k, val));
        assert_eq!(got.len(), 1, "{k}={val}: {got:?}");
        assert_eq!(got[0], k);
    }
    let mut m = good();
    m.remove("RMM_NATS_PUBLIC_URL");
    assert_eq!(vars_of(Role::Api, &m), ["RMM_NATS_PUBLIC_URL"]);
}

#[test]
fn violations_are_reported_together_without_secrets() {
    let mut m = with("RMM_AUTH_ALLOW_DEV", "1");
    m.insert("RMM_ROOT_PUBKEYS".into(), String::new());
    m.insert(
        "RMM_DATABASE_URL".into(),
        "postgres://rmm:dev-only-pg-password@db/rmm".into(),
    );
    let got = check(Role::Api, &m);
    assert_eq!(got.len(), 3);
    assert!(
        got.iter()
            .all(|x| !x.message.contains("dev-only-pg-password"))
    );
}

#[test]
fn dev_profile_reports_nothing() {
    let mut m = with("RMM_AUTH_ALLOW_DEV", "1");
    m.insert("RMM_PROFILE".into(), "dev".into());
    for role in ROLES {
        assert!(check(role, &m).is_empty());
    }
}

#[test]
fn profile_parsing() {
    assert_eq!(
        Profile::from_vars(&BTreeMap::new()),
        Ok(Profile::Production)
    );
    assert_eq!(
        Profile::from_vars(&with("RMM_PROFILE", "production")),
        Ok(Profile::Production)
    );
    assert_eq!(
        Profile::from_vars(&with("RMM_PROFILE", "dev")),
        Ok(Profile::Dev)
    );
    assert!(Profile::from_vars(&with("RMM_PROFILE", "Dev")).is_err());
    assert_eq!(
        vars_of(Role::Api, &with("RMM_PROFILE", "Dev")),
        ["RMM_PROFILE"]
    );
}

#[test]
fn non_api_roles_skip_api_only_variables() {
    let mut m = good();
    for k in [
        "RMM_ENTRA_TENANT_ID",
        "RMM_ENTRA_AUDIENCE",
        "RMM_NATS_PUBLIC_URL",
        "RMM_RECORDING_KEY_FILE",
    ] {
        m.remove(k);
    }
    for role in [Role::Ingest, Role::Authd, Role::Results] {
        assert!(check(role, &m).is_empty(), "{role:?}");
    }
    assert_eq!(check(Role::Api, &m).len(), 4);
}

#[test]
fn notify_needs_key_file_and_allowlist_but_no_root_keys() {
    let mut m = good();
    m.remove("RMM_ROOT_PUBKEYS");
    assert_eq!(
        vars_of(Role::Notify, &m),
        ["RMM_WEBHOOK_KEY_FILE", "RMM_WEBHOOK_HOST_ALLOWLIST"]
    );
    m.insert("RMM_WEBHOOK_KEY_FILE".into(), "/run/key".into());
    m.insert("RMM_WEBHOOK_HOST_ALLOWLIST".into(), " ".into());
    assert_eq!(vars_of(Role::Notify, &m), ["RMM_WEBHOOK_HOST_ALLOWLIST"]);
    m.insert("RMM_WEBHOOK_HOST_ALLOWLIST".into(), "*.example.com".into());
    assert!(check(Role::Notify, &m).is_empty());
    assert_eq!("notify".parse::<Role>(), Ok(Role::Notify));
}
