//! Deployment profile: production (default) refuses development shortcuts.

use std::collections::BTreeMap;
use std::str::FromStr;

/// Fake authenticator AAGUID shipped in `deploy/.env.example`.
const DEV_AAGUID: &str = "726d6d2d6465762d66616b652d6b6579";
/// Postgres password shipped in `deploy/.env.example`.
const EXAMPLE_DB_PASSWORD: &str = "dev-only-pg-password";

/// Deployment profile selected by `RMM_PROFILE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    Production,
    Dev,
}

impl Profile {
    /// Unset or `production` is production, `dev` is dev, anything else an error.
    pub fn from_vars(vars: &BTreeMap<String, String>) -> Result<Self, String> {
        match vars.get("RMM_PROFILE").map(String::as_str) {
            None | Some("production") => Ok(Self::Production),
            Some("dev") => Ok(Self::Dev),
            Some(_) => Err("RMM_PROFILE must be `production` or `dev`".to_string()),
        }
    }
}

/// Server process a configuration is checked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Api,
    Ingest,
    Authd,
    Notify,
    Results,
    Migrate,
}

impl FromStr for Role {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "api" => Ok(Self::Api),
            "ingest" => Ok(Self::Ingest),
            "authd" => Ok(Self::Authd),
            "notify" => Ok(Self::Notify),
            "results" => Ok(Self::Results),
            "migrate" => Ok(Self::Migrate),
            _ => Err("role must be api, ingest, authd, notify, results or migrate".to_string()),
        }
    }
}

/// One setting that is unsafe for production. Never contains a secret value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    pub var: &'static str,
    pub message: String,
}

fn unsafe_setting(var: &'static str, message: &str) -> Violation {
    Violation {
        var,
        message: message.to_string(),
    }
}

/// Host part of a URL authority (userinfo and port removed).
fn host_of(rest: &str) -> &str {
    let authority = rest.split('/').next().unwrap_or("");
    let authority = authority.rsplit('@').next().unwrap_or("");
    if let Some(inner) = authority.strip_prefix('[') {
        return inner.split(']').next().unwrap_or("");
    }
    authority.split(':').next().unwrap_or("")
}

/// Password of a `scheme://user:password@host/db` URL, if it has one.
fn db_password(url: &str) -> Option<&str> {
    let rest = url.split_once("://")?.1;
    let authority = rest.split('/').next().unwrap_or("");
    let (userinfo, _) = authority.rsplit_once('@')?;
    let (_, password) = userinfo.split_once(':')?;
    Some(password)
}

/// Every reason `vars` is unsafe for `role` in production; empty in dev.
pub fn check(role: Role, vars: &BTreeMap<String, String>) -> Vec<Violation> {
    match Profile::from_vars(vars) {
        Err(message) => {
            return vec![Violation {
                var: "RMM_PROFILE",
                message,
            }];
        }
        Ok(Profile::Dev) => return Vec::new(),
        Ok(Profile::Production) => {}
    }
    let mut out = Vec::new();
    if role != Role::Migrate {
        check_serving(role, vars, &mut out);
    }
    if let Some(url) = vars.get("RMM_DATABASE_URL") {
        match db_password(url) {
            None => out.push(unsafe_setting("RMM_DATABASE_URL", "has no password")),
            Some("") => out.push(unsafe_setting("RMM_DATABASE_URL", "has an empty password")),
            Some(p) if p == EXAMPLE_DB_PASSWORD => {
                out.push(unsafe_setting(
                    "RMM_DATABASE_URL",
                    "uses the example password from deploy/.env.example",
                ));
            }
            Some(_) => {}
        }
    }
    out
}

/// Production checks for the processes that serve requests (not `migrate`).
fn check_serving(role: Role, vars: &BTreeMap<String, String>, out: &mut Vec<Violation>) {
    let get = |k: &str| vars.get(k).map_or("", |s| s.trim());
    if get("RMM_AUTH_ALLOW_DEV") == "1" {
        out.push(unsafe_setting(
            "RMM_AUTH_ALLOW_DEV",
            "development tokens must not be enabled",
        ));
    }
    if !get("RMM_AUTH_DEV_PUBKEY_FILE").is_empty() {
        out.push(unsafe_setting(
            "RMM_AUTH_DEV_PUBKEY_FILE",
            "development token key must not be set",
        ));
    }
    if get("RMM_WEBAUTHN_AAGUIDS")
        .split(',')
        .any(|a| a.trim().replace('-', "").eq_ignore_ascii_case(DEV_AAGUID))
    {
        out.push(unsafe_setting(
            "RMM_WEBAUTHN_AAGUIDS",
            "lists the development fake authenticator AAGUID",
        ));
    }
    // The notify worker verifies no signatures, so it has no root keys.
    if role != Role::Notify && get("RMM_ROOT_PUBKEYS").is_empty() {
        out.push(unsafe_setting(
            "RMM_ROOT_PUBKEYS",
            "must list at least one root public key",
        ));
    }
    if role == Role::Notify {
        if !get("RMM_NOTIFY_DEV_RECEIVER_HOSTS").is_empty() {
            out.push(unsafe_setting(
                "RMM_NOTIFY_DEV_RECEIVER_HOSTS",
                "dev receiver hosts must not be set (dev profile only)",
            ));
        }
        for var in ["RMM_WEBHOOK_KEY_FILE", "RMM_WEBHOOK_HOST_ALLOWLIST"] {
            if get(var).is_empty() {
                out.push(unsafe_setting(var, "must be set"));
            }
        }
    }
    if role == Role::Api {
        for var in ["RMM_ENTRA_TENANT_ID", "RMM_ENTRA_AUDIENCE"] {
            if get(var).is_empty() {
                out.push(unsafe_setting(var, "must be set"));
            }
        }
        match get("RMM_NATS_PUBLIC_URL").strip_prefix("wss://") {
            None => out.push(unsafe_setting(
                "RMM_NATS_PUBLIC_URL",
                "must be set and start with wss://",
            )),
            Some(rest) if matches!(host_of(rest), "" | "localhost" | "127.0.0.1" | "::1") => {
                out.push(unsafe_setting(
                    "RMM_NATS_PUBLIC_URL",
                    "must name the public host, not localhost",
                ));
            }
            Some(_) => {}
        }
        if get("RMM_RECORDING_KEY_FILE").is_empty() {
            out.push(unsafe_setting("RMM_RECORDING_KEY_FILE", "must be set"));
        }
    }
}

/// Check the process environment; print each violation and fail if any.
pub fn enforce(role: Role) -> anyhow::Result<()> {
    let vars: BTreeMap<String, String> = std::env::vars().collect();
    let violations = check(role, &vars);
    for violation in &violations {
        eprintln!("config: {}: {}", violation.var, violation.message);
    }
    if violations.is_empty() {
        Ok(())
    } else {
        anyhow::bail!("{} configuration violation(s); see above", violations.len())
    }
}

/// Fail unless the process runs in the dev profile (for dev-only subcommands).
pub fn require_dev(command: &str) -> anyhow::Result<()> {
    let vars: BTreeMap<String, String> = std::env::vars().collect();
    match Profile::from_vars(&vars) {
        Ok(Profile::Dev) => Ok(()),
        Ok(Profile::Production) => {
            anyhow::bail!("{command} is disabled in the production profile (set RMM_PROFILE=dev)")
        }
        Err(e) => anyhow::bail!("{e}"),
    }
}

#[cfg(test)]
mod dev_receiver_tests {
    use super::*;

    fn notify_vars(profile: Option<&str>) -> BTreeMap<String, String> {
        let mut v: BTreeMap<String, String> = [
            ("RMM_WEBHOOK_KEY_FILE", "/k"),
            ("RMM_WEBHOOK_HOST_ALLOWLIST", "example.com"),
            ("RMM_NOTIFY_DEV_RECEIVER_HOSTS", "host.docker.internal"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        if let Some(p) = profile {
            v.insert("RMM_PROFILE".into(), p.into());
        }
        v
    }

    #[test]
    fn dev_receiver_hosts_flagged_outside_dev_only() {
        for p in [None, Some("production")] {
            let got: Vec<_> = check(Role::Notify, &notify_vars(p))
                .iter()
                .map(|v| v.var)
                .collect();
            assert_eq!(got, ["RMM_NOTIFY_DEV_RECEIVER_HOSTS"]);
        }
        assert!(check(Role::Notify, &notify_vars(Some("dev"))).is_empty());
    }
}
