//! Technician authentication: Entra ID OIDC access tokens plus an optional,
//! explicitly enabled development issuer.

use std::collections::{HashMap, HashSet};
use std::marker::PhantomData;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::FromRequestParts;
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use jsonwebtoken::jwk::{AlgorithmParameters, JwkSet};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use serde::{Deserialize, Serialize};

use crate::ApiError;
use crate::state::AppState;

/// Issuer string of development tokens.
pub const DEV_ISSUER: &str = "rmm-dev";
/// App role that grants administrative access.
pub const ROLE_ADMIN: &str = "RMM.Admin";
/// App role that grants technician access (shell, assigned clients).
pub const ROLE_TECHNICIAN: &str = "RMM.Technician";
/// App role that PSA application tokens must carry.
pub const ROLE_INTEGRATION: &str = "RMM.Integration";

/// Whether a verified token represents a signed-in person or an application.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallerKind {
    /// Delegated (user) token.
    User,
    /// App-only token of an allowlisted application.
    App,
}

/// A verified token: its public claims, caller kind and authorized party.
#[derive(Debug, Clone)]
pub struct Verified {
    /// Public claims.
    pub claims: Claims,
    /// User or application token.
    pub kind: CallerKind,
    /// The token's `azp` (empty when absent).
    pub azp: String,
}

/// Every claim the verifier looks at; [`Claims`] is the public subset.
#[derive(Deserialize)]
struct TokenClaims {
    sub: String,
    #[serde(default)]
    oid: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    roles: Vec<String>,
    #[serde(default)]
    tid: String,
    #[serde(default)]
    ver: String,
    #[serde(default)]
    scp: String,
    #[serde(default)]
    idtyp: Option<String>,
    #[serde(default)]
    azp: String,
}

/// Decode the first PEM block; returns its label and DER bytes.
fn pem_block(pem: &[u8]) -> Result<(String, Vec<u8>), String> {
    let text = std::str::from_utf8(pem).map_err(|_| "PEM is not UTF-8".to_string())?;
    let start = text.find("-----BEGIN ").ok_or("no PEM header")?;
    let rest = &text[start + 11..];
    let label_end = rest.find("-----").ok_or("bad PEM header")?;
    let label = rest[..label_end].to_owned();
    let body = &rest[label_end + 5..];
    let end = body.find("-----END ").ok_or("no PEM footer")?;
    let b64: String = body[..end].chars().filter(|c| !c.is_whitespace()).collect();
    let der = data_encoding::BASE64
        .decode(b64.as_bytes())
        .map_err(|e| format!("bad PEM base64: {e}"))?;
    Ok((label, der))
}

/// One DER element: `(tag, content, rest)`.
fn der_next(buf: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, rest) = buf.split_first()?;
    let (&first, rest) = rest.split_first()?;
    let (len, rest) = if first < 0x80 {
        (usize::from(first), rest)
    } else {
        let n = usize::from(first & 0x7f);
        if n == 0 || n > 4 || rest.len() < n {
            return None;
        }
        let len = rest[..n]
            .iter()
            .fold(0usize, |a, b| (a << 8) | usize::from(*b));
        (len, &rest[n..])
    };
    (rest.len() >= len).then(|| (tag, &rest[..len], &rest[len..]))
}

/// PKCS#1 `RSAPublicKey` DER from a PEM `RSA PUBLIC KEY` or `PUBLIC KEY` block.
pub fn rsa_public_der_from_pem(pem: &[u8]) -> Result<Vec<u8>, String> {
    let (label, der) = pem_block(pem)?;
    match label.as_str() {
        "RSA PUBLIC KEY" => Ok(der),
        "PUBLIC KEY" => {
            let (_, seq, _) = der_next(&der).ok_or("bad SPKI")?;
            let (_, _alg, rest) = der_next(seq).ok_or("bad SPKI")?;
            let (tag, bits, _) = der_next(rest).ok_or("bad SPKI")?;
            if tag != 0x03 || bits.first() != Some(&0) {
                return Err("bad SPKI bit string".into());
            }
            Ok(bits[1..].to_vec())
        }
        other => Err(format!("unsupported PEM label {other}")),
    }
}

/// PKCS#1 `RSAPrivateKey` DER from a PEM `RSA PRIVATE KEY` or `PRIVATE KEY` block.
pub fn rsa_private_der_from_pem(pem: &[u8]) -> Result<Vec<u8>, String> {
    let (label, der) = pem_block(pem)?;
    match label.as_str() {
        "RSA PRIVATE KEY" => Ok(der),
        "PRIVATE KEY" => {
            let (_, seq, _) = der_next(&der).ok_or("bad PKCS#8")?;
            let (_, _version, rest) = der_next(seq).ok_or("bad PKCS#8")?;
            let (_, _alg, rest) = der_next(rest).ok_or("bad PKCS#8")?;
            let (tag, key, _) = der_next(rest).ok_or("bad PKCS#8")?;
            if tag != 0x04 {
                return Err("bad PKCS#8 key".into());
            }
            Ok(key.to_vec())
        }
        other => Err(format!("unsupported PEM label {other}")),
    }
}

const JWKS_TTL: Duration = Duration::from_secs(3600);
const JWKS_MIN_REFETCH: Duration = Duration::from_secs(60);
const LEEWAY_SECS: u64 = 60;

/// Identity extracted from a validated token.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Claims {
    /// Token subject.
    pub sub: String,
    /// Entra object id.
    #[serde(default)]
    pub oid: String,
    /// Display name.
    #[serde(default)]
    pub name: String,
    /// App roles granted to the caller.
    #[serde(default)]
    pub roles: Vec<String>,
}

impl Claims {
    /// The caller's one stable identity: the Entra object id when present
    /// (the same for every application in the tenant), else the subject
    /// (development tokens). Audit rows and technician ids both use it, so a
    /// technician-list entry can be matched to the audit trail.
    pub fn identity(&self) -> &str {
        if self.oid.is_empty() {
            &self.sub
        } else {
            &self.oid
        }
    }

    /// Stable actor string for audit rows.
    pub fn actor(&self) -> String {
        self.identity().to_owned()
    }

    /// Technician id of the caller (401 when the token names nobody).
    pub fn tech_id(&self) -> Result<&str, ApiError> {
        match self.identity() {
            "" => Err(ApiError::Unauthorized),
            id => Ok(id),
        }
    }

    /// Whether the caller holds `role`.
    pub fn has_role(&self, role: &str) -> bool {
        self.roles.iter().any(|r| r == role)
    }
}

/// Fail with 403 unless `claims` holds `role`.
pub fn require_role(claims: &Claims, role: &str) -> Result<(), ApiError> {
    if claims.has_role(role) {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

/// Settings for [`Authenticator::from_config`].
#[derive(Debug, Clone, Default)]
pub struct AuthConfig {
    /// Entra tenant id; Entra validation is disabled when `None`.
    pub tenant_id: Option<String>,
    /// Expected `aud` claim.
    pub audience: String,
    /// Accept development tokens (only with `RMM_AUTH_ALLOW_DEV=1`).
    pub allow_dev: bool,
    /// PEM public key that verifies development tokens.
    pub dev_pubkey_pem: Option<Vec<u8>>,
}

#[derive(Default)]
struct EntraState {
    issuer: Option<String>,
    jwks_uri: Option<String>,
    keys: HashMap<String, DecodingKey>,
    fetched_at: Option<Instant>,
}

struct Entra {
    discovery_url: String,
    state: tokio::sync::Mutex<EntraState>,
}

struct Inner {
    audience: String,
    entra: Option<Entra>,
    dev: Option<DecodingKey>,
    refetch_interval: Duration,
    http: reqwest::Client,
    tenant_id: Option<String>,
    integration_app_ids: HashSet<String>,
}

/// Validates technician bearer tokens.
#[derive(Clone)]
pub struct Authenticator {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Authenticator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Authenticator")
            .field("entra", &self.inner.entra.is_some())
            .field("dev", &self.inner.dev.is_some())
            .finish()
    }
}

#[derive(Deserialize)]
struct Discovery {
    issuer: String,
    jwks_uri: String,
}

#[derive(Deserialize)]
struct IssOnly {
    iss: Option<String>,
}

impl Authenticator {
    /// Build from explicit settings. Development keys are ignored unless
    /// `allow_dev` is set.
    pub fn from_config(cfg: AuthConfig) -> Result<Self, String> {
        let discovery = cfg.tenant_id.as_deref().map(|tid| {
            format!("https://login.microsoftonline.com/{tid}/v2.0/.well-known/openid-configuration")
        });
        Self::build(cfg, discovery)
    }

    /// Like [`Authenticator::from_config`] but with an explicit discovery URL
    /// (tests and sovereign clouds).
    pub fn with_discovery_url(cfg: AuthConfig, discovery_url: &str) -> Result<Self, String> {
        Self::build(cfg, Some(discovery_url.to_owned()))
    }

    fn build(cfg: AuthConfig, discovery_url: Option<String>) -> Result<Self, String> {
        let dev = if cfg.allow_dev {
            match &cfg.dev_pubkey_pem {
                Some(pem) => {
                    tracing::warn!("RMM_AUTH_ALLOW_DEV is set: development tokens are accepted");
                    Some(DecodingKey::from_rsa_der(&rsa_public_der_from_pem(pem)?))
                }
                None => None,
            }
        } else {
            None
        };
        let tenant_id = cfg.tenant_id.clone().filter(|t| !t.is_empty());
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .map_err(|e| format!("http client: {e}"))?;
        Ok(Self {
            inner: Arc::new(Inner {
                audience: cfg.audience,
                entra: discovery_url.map(|discovery_url| Entra {
                    discovery_url,
                    state: tokio::sync::Mutex::new(EntraState::default()),
                }),
                dev,
                refetch_interval: JWKS_MIN_REFETCH,
                http,
                tenant_id,
                integration_app_ids: HashSet::new(),
            }),
        })
    }

    /// Override the minimum time between JWKS refetches on an unknown key id.
    /// Only effective before the authenticator is cloned.
    #[must_use]
    pub fn with_refetch_interval(mut self, interval: Duration) -> Self {
        if let Some(inner) = Arc::get_mut(&mut self.inner) {
            inner.refetch_interval = interval;
        }
        self
    }

    /// Set the Entra application (client) ids allowed to present app tokens.
    /// Only effective before the authenticator is cloned.
    #[must_use]
    pub fn with_integration_app_ids<I, S>(mut self, ids: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        if let Some(inner) = Arc::get_mut(&mut self.inner) {
            inner.integration_app_ids = ids.into_iter().map(Into::into).collect();
        }
        self
    }

    /// Build from the process environment.
    pub fn from_env() -> Result<Self, String> {
        let tenant_id = std::env::var("RMM_ENTRA_TENANT_ID")
            .ok()
            .filter(|s| !s.is_empty());
        let audience = std::env::var("RMM_ENTRA_AUDIENCE").unwrap_or_default();
        let allow_dev = std::env::var("RMM_AUTH_ALLOW_DEV").as_deref() == Ok("1");
        let dev_pubkey_pem = match std::env::var("RMM_AUTH_DEV_PUBKEY_FILE") {
            Ok(path) if allow_dev => {
                Some(std::fs::read(&path).map_err(|e| format!("read {path}: {e}"))?)
            }
            _ => None,
        };
        if audience.is_empty() {
            return Err("RMM_ENTRA_AUDIENCE is not set".into());
        }
        let app_ids = std::env::var("RMM_INTEGRATION_APP_IDS").unwrap_or_default();
        let app_ids = app_ids
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        Ok(Self::from_config(AuthConfig {
            tenant_id,
            audience,
            allow_dev,
            dev_pubkey_pem,
        })?
        .with_integration_app_ids(app_ids))
    }

    fn validation(&self, issuer: &str) -> Validation {
        let mut v = Validation::new(Algorithm::RS256);
        v.leeway = LEEWAY_SECS;
        v.validate_nbf = true;
        v.set_audience(&[&self.inner.audience]);
        v.set_issuer(&[issuer]);
        v.set_required_spec_claims(&["exp", "aud", "iss"]);
        v
    }

    /// Decide the caller kind of a signature-verified token (fail closed).
    fn classify(&self, t: &TokenClaims, dev: bool) -> Result<CallerKind, ApiError> {
        if t.sub.is_empty() {
            return Err(ApiError::Unauthorized);
        }
        let kind = if dev {
            if t.idtyp.as_deref() == Some("app") {
                CallerKind::App
            } else {
                CallerKind::User
            }
        } else {
            let tenant = self.inner.tenant_id.as_deref();
            if t.ver != "2.0" || tenant.is_none() || tenant != Some(t.tid.as_str()) {
                return Err(ApiError::Unauthorized);
            }
            let has_scp = !t.scp.is_empty();
            match (has_scp, t.idtyp.as_deref()) {
                (true, None | Some("user")) => CallerKind::User,
                (false, None | Some("app")) if t.oid == t.sub => CallerKind::App,
                _ => return Err(ApiError::Unauthorized),
            }
        };
        if kind == CallerKind::App
            && (!self.inner.integration_app_ids.contains(&t.azp)
                || !t.roles.iter().any(|r| r == ROLE_INTEGRATION))
        {
            return Err(ApiError::Unauthorized);
        }
        Ok(kind)
    }

    /// Whether `azp` is an allowlisted integration (PSA) application id.
    pub fn is_integration_app(&self, azp: &str) -> bool {
        self.inner.integration_app_ids.contains(azp)
    }

    /// Validate a bearer token and return its claims.
    pub async fn verify(&self, token: &str) -> Result<Claims, ApiError> {
        self.verify_with_kind(token).await.map(|(c, _)| c)
    }

    /// Validate a bearer token and return its claims with the caller kind.
    pub async fn verify_with_kind(&self, token: &str) -> Result<(Claims, CallerKind), ApiError> {
        self.verify_full(token).await.map(|v| (v.claims, v.kind))
    }

    /// Validate a bearer token and return claims, caller kind and the token's `azp`.
    pub async fn verify_full(&self, token: &str) -> Result<Verified, ApiError> {
        let header = decode_header(token).map_err(|_| ApiError::Unauthorized)?;
        if header.alg != Algorithm::RS256 {
            return Err(ApiError::Unauthorized);
        }
        let iss = jsonwebtoken::dangerous::insecure_decode::<IssOnly>(token)
            .map_err(|_| ApiError::Unauthorized)?
            .claims
            .iss
            .unwrap_or_default();

        let (t, dev) = if iss == DEV_ISSUER {
            let key = self.inner.dev.as_ref().ok_or(ApiError::Unauthorized)?;
            let d = decode::<TokenClaims>(token, key, &self.validation(DEV_ISSUER))
                .map_err(|_| ApiError::Unauthorized)?;
            (d.claims, true)
        } else {
            let kid = header.kid.ok_or(ApiError::Unauthorized)?;
            let (key, issuer) = self.entra_key(&kid).await?;
            let d = decode::<TokenClaims>(token, &key, &self.validation(&issuer))
                .map_err(|_| ApiError::Unauthorized)?;
            (d.claims, false)
        };
        let kind = self.classify(&t, dev)?;
        let claims = Claims {
            sub: t.sub,
            oid: t.oid,
            name: t.name,
            roles: t.roles,
        };
        Ok(Verified {
            claims,
            kind,
            azp: t.azp,
        })
    }

    async fn entra_key(&self, kid: &str) -> Result<(DecodingKey, String), ApiError> {
        let entra = self.inner.entra.as_ref().ok_or(ApiError::Unauthorized)?;
        let mut st = entra.state.lock().await;
        let age = st.fetched_at.map(|t| t.elapsed());
        let expired = age.is_none_or(|a| a >= JWKS_TTL);
        let unknown = !st.keys.contains_key(kid);
        let may_refetch = age.is_none_or(|a| a >= self.inner.refetch_interval);
        if expired || (unknown && may_refetch) {
            self.refresh(entra, &mut st).await.map_err(|err| {
                tracing::warn!(%err, "jwks refresh failed");
                ApiError::Unauthorized
            })?;
        }
        let key = st.keys.get(kid).cloned().ok_or(ApiError::Unauthorized)?;
        let issuer = st.issuer.clone().ok_or(ApiError::Unauthorized)?;
        Ok((key, issuer))
    }

    async fn refresh(&self, entra: &Entra, st: &mut EntraState) -> Result<(), String> {
        if st.jwks_uri.is_none() {
            let d: Discovery = self
                .inner
                .http
                .get(&entra.discovery_url)
                .send()
                .await
                .and_then(reqwest::Response::error_for_status)
                .map_err(|e| format!("discovery: {e}"))?
                .json()
                .await
                .map_err(|e| format!("discovery body: {e}"))?;
            st.issuer = Some(d.issuer);
            st.jwks_uri = Some(d.jwks_uri);
        }
        let uri = st.jwks_uri.clone().unwrap_or_default();
        let set: JwkSet = self
            .inner
            .http
            .get(&uri)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|e| format!("jwks: {e}"))?
            .json()
            .await
            .map_err(|e| format!("jwks body: {e}"))?;
        let mut keys = HashMap::new();
        for jwk in &set.keys {
            let Some(kid) = jwk.common.key_id.clone() else {
                continue;
            };
            if !matches!(jwk.algorithm, AlgorithmParameters::RSA(_)) {
                continue;
            }
            if let Ok(k) = DecodingKey::from_jwk(jwk) {
                keys.insert(kid, k);
            }
        }
        st.keys = keys;
        st.fetched_at = Some(Instant::now());
        Ok(())
    }
}

pub(crate) fn bearer(parts: &Parts) -> Option<&str> {
    let value = parts.headers.get(AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("bearer")
        .then_some(token.trim())
        .filter(|t| !t.is_empty())
}

impl FromRequestParts<AppState> for Claims {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let token = bearer(parts).ok_or(ApiError::Unauthorized)?;
        match state.authenticator.verify_with_kind(token).await? {
            (claims, CallerKind::User) => Ok(claims),
            (_, CallerKind::App) => Err(ApiError::Forbidden),
        }
    }
}

/// Names the app role a [`RequireRole`] extractor demands.
pub trait RoleName {
    /// Roles accepted; the caller must hold any one of them.
    const ROLES: &'static [&'static str];
    /// The caller kind allowed to use the role.
    const KIND: CallerKind;
}

/// Marker for `RMM.Admin`.
#[derive(Debug, Clone, Copy)]
pub struct Admin;

impl RoleName for Admin {
    const ROLES: &'static [&'static str] = &[ROLE_ADMIN];
    const KIND: CallerKind = CallerKind::User;
}

/// Marker for `RMM.Technician`; `RMM.Admin` implies it.
#[derive(Debug, Clone, Copy)]
pub struct Technician;

impl RoleName for Technician {
    const ROLES: &'static [&'static str] = &[ROLE_TECHNICIAN, ROLE_ADMIN];
    const KIND: CallerKind = CallerKind::User;
}

/// Marker for `RMM.Integration` (app tokens only).
#[derive(Debug, Clone, Copy)]
pub struct Integration;

impl RoleName for Integration {
    const ROLES: &'static [&'static str] = &[ROLE_INTEGRATION];
    const KIND: CallerKind = CallerKind::App;
}

/// Extractor: authenticated caller holding the role named by `R` (401/403).
#[derive(Debug)]
pub struct RequireRole<R>(pub Claims, pub PhantomData<R>);

impl<R: RoleName + Send + Sync> FromRequestParts<AppState> for RequireRole<R> {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let token = bearer(parts).ok_or(ApiError::Unauthorized)?;
        let (claims, kind) = state.authenticator.verify_with_kind(token).await?;
        if kind != R::KIND {
            return Err(ApiError::Forbidden);
        }
        if !R::ROLES.iter().any(|r| claims.has_role(r)) {
            return Err(ApiError::Forbidden);
        }
        Ok(Self(claims, PhantomData))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    const TID: &str = "tenant-1";
    const APP: &str = "psa-app";

    fn auth() -> Authenticator {
        Authenticator::from_config(AuthConfig {
            tenant_id: Some(TID.into()),
            ..AuthConfig::default()
        })
        .unwrap()
        .with_integration_app_ids([APP])
    }

    fn user() -> TokenClaims {
        TokenClaims {
            sub: "s".into(),
            oid: "o".into(),
            name: String::new(),
            roles: vec![],
            tid: TID.into(),
            ver: "2.0".into(),
            scp: "access_as_user".into(),
            idtyp: None,
            azp: String::new(),
        }
    }

    fn app() -> TokenClaims {
        TokenClaims {
            oid: "s".into(),
            scp: String::new(),
            roles: vec![ROLE_INTEGRATION.into()],
            azp: APP.into(),
            ..user()
        }
    }

    #[test]
    fn classifies_user_and_app() {
        let a = auth();
        assert_eq!(a.classify(&user(), false).unwrap(), CallerKind::User);
        assert_eq!(a.classify(&app(), false).unwrap(), CallerKind::App);
        let mut t = app();
        t.idtyp = Some("app".into());
        assert_eq!(a.classify(&t, false).unwrap(), CallerKind::App);
        // a user token carrying the integration role stays a user
        let mut u = user();
        u.roles = vec![ROLE_INTEGRATION.into()];
        assert_eq!(a.classify(&u, false).unwrap(), CallerKind::User);
    }

    #[test]
    fn rejects_unpinned_or_ambiguous_tokens() {
        let a = auth();
        let bad = |f: fn(&mut TokenClaims)| {
            let mut t = user();
            f(&mut t);
            assert!(a.classify(&t, false).is_err());
            let mut t = app();
            f(&mut t);
            assert!(a.classify(&t, false).is_err());
        };
        bad(|t| t.ver = "1.0".into());
        bad(|t| t.tid = "other".into());
        bad(|t| t.sub = String::new());
        bad(|t| t.idtyp = Some("device".into()));

        let mut t = app();
        t.scp = "x".into();
        t.idtyp = Some("app".into());
        assert!(a.classify(&t, false).is_err());

        let mut t = app();
        t.azp = "other-app".into();
        assert!(a.classify(&t, false).is_err());
        let mut t = app();
        t.roles.clear();
        assert!(a.classify(&t, false).is_err());
        let mut t = app();
        t.oid = "different".into();
        assert!(a.classify(&t, false).is_err());
        // empty scp is no scp: a user token without scp is not a user
        let mut t = user();
        t.scp = String::new();
        assert!(a.classify(&t, false).is_err());
    }

    #[test]
    fn integration_app_allowlist() {
        let a = auth();
        assert!(a.is_integration_app(APP));
        assert!(!a.is_integration_app("other-app"));
        assert!(!a.is_integration_app(""));
        // a user token minted by the PSA app classifies as User and keeps its azp
        let mut u = user();
        u.azp = APP.into();
        assert_eq!(a.classify(&u, false).unwrap(), CallerKind::User);
        assert!(a.is_integration_app(&u.azp));
    }

    #[test]
    fn no_configured_tenant_rejects_entra_tokens() {
        let a = Authenticator::from_config(AuthConfig::default()).unwrap();
        let mut t = user();
        t.tid = String::new();
        assert!(a.classify(&t, false).is_err());
        assert!(a.classify(&user(), false).is_err());
    }

    #[test]
    fn technician_accepts_admin_but_not_vice_versa() {
        let held = |r: &str| Claims {
            roles: vec![r.into()],
            ..Claims::default()
        };
        let ok = |c: &Claims, roles: &[&str]| roles.iter().any(|r| c.has_role(r));
        assert!(ok(&held(ROLE_ADMIN), Technician::ROLES));
        assert!(ok(&held(ROLE_TECHNICIAN), Technician::ROLES));
        assert!(!ok(&held(ROLE_TECHNICIAN), Admin::ROLES));
        assert!(!ok(&held(ROLE_INTEGRATION), Technician::ROLES));
    }

    #[test]
    fn identity_prefers_the_object_id() {
        let entra = Claims {
            sub: "pairwise-sub".into(),
            oid: "object-id".into(),
            ..Claims::default()
        };
        assert_eq!(entra.identity(), "object-id");
        assert_eq!(entra.actor(), "object-id");
        assert_eq!(entra.tech_id().ok(), Some("object-id"));

        let dev = Claims {
            sub: "dev-user".into(),
            ..Claims::default()
        };
        assert_eq!(dev.tech_id().ok(), Some("dev-user"));
        assert!(Claims::default().tech_id().is_err());
    }
}
