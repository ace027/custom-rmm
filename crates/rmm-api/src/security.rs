//! Read-only route for the security settings agents report: one row per active
//! Windows device. Every query runs under the caller's scope.

use axum::Json;
use axum::extract::{Query, State};
use rmm_db::scope::begin_scoped;
use rmm_db::security::{self, StatusFilter, StatusRow};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::types::Uuid;
use utoipa::{IntoParams, ToSchema};

use crate::caller::Caller;
use crate::state::AppState;
use crate::{ApiError, ErrorBody, cursor};

const DEFAULT_LIMIT: i64 = 50;
const MAX_LIMIT: i64 = 200;

// The bodies below mirror `rmm_proto::security` and are read from the stored
// document, so a setting it lacks comes out as null instead of failing.

/// An on/off setting.
#[derive(Debug, Default, Serialize, Deserialize, ToSchema)]
#[serde(default)]
pub struct SwitchCheck {
    /// Whether it is on; null when it could not be read.
    pub value: Option<bool>,
    /// Why it could not be read.
    pub error: Option<String>,
}

/// BitLocker on the Windows drive.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct EncryptionBody {
    /// The drive is encrypted and its key is protected. False on an
    /// `encrypted` drive means that protection is suspended.
    pub protected: bool,
    /// `decrypted`, `encrypted`, `encrypting` or `decrypting`.
    pub state: Option<String>,
}

/// Drive encryption.
#[derive(Debug, Default, Serialize, Deserialize, ToSchema)]
#[serde(default)]
pub struct EncryptionCheck {
    /// Null when it could not be read.
    pub value: Option<EncryptionBody>,
    /// Why it could not be read.
    pub error: Option<String>,
}

/// The security chip.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct TpmBody {
    /// Windows can use a TPM.
    pub present: bool,
    /// `1.2` or `2.0`.
    pub version: Option<String>,
}

/// TPM.
#[derive(Debug, Default, Serialize, Deserialize, ToSchema)]
#[serde(default)]
pub struct TpmCheck {
    /// Null when it could not be read.
    pub value: Option<TpmBody>,
    /// Why it could not be read.
    pub error: Option<String>,
}

/// An antivirus or firewall product.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct ProductBody {
    /// Product name.
    pub name: String,
    /// It is on and protecting the device.
    pub enabled: bool,
    /// Its definitions are current, if known.
    pub up_to_date: Option<bool>,
    /// Days since its definitions changed, if known.
    pub definitions_age_days: Option<u32>,
}

/// Antivirus products.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct AntivirusBody {
    /// `security_center` (every registered product) or `defender` (Windows
    /// Server: only Microsoft Defender is seen, so another product may be
    /// protecting a device whose Defender is off).
    pub source: String,
    /// The products; empty means that there is none.
    pub products: Vec<ProductBody>,
}

/// Antivirus.
#[derive(Debug, Default, Serialize, Deserialize, ToSchema)]
#[serde(default)]
pub struct AntivirusCheck {
    /// Null when it could not be read.
    pub value: Option<AntivirusBody>,
    /// Why it could not be read.
    pub error: Option<String>,
}

/// Windows Firewall per network type.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct FirewallBody {
    /// On for domain networks.
    pub domain: bool,
    /// On for private networks.
    pub private: bool,
    /// On for public networks.
    pub public: bool,
    /// Other firewall products; null when unknown, as on Windows Server.
    pub other_products: Option<Vec<ProductBody>>,
}

/// Firewall.
#[derive(Debug, Default, Serialize, Deserialize, ToSchema)]
#[serde(default)]
pub struct FirewallCheck {
    /// Null when it could not be read.
    pub value: Option<FirewallBody>,
    /// Why it could not be read.
    pub error: Option<String>,
}

/// One entry of the local Administrators group.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct AdministratorBody {
    /// Security identifier.
    pub sid: String,
    /// `DOMAIN\name`, if it could be looked up.
    pub name: Option<String>,
    /// `user`, `group` (its members are not listed) or `other`.
    pub kind: String,
    /// Whether the account is disabled; known for local accounts only.
    pub disabled: Option<bool>,
}

/// The local Administrators group.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct AdministratorsBody {
    /// Direct members.
    pub members: Vec<AdministratorBody>,
    /// There are more than are listed.
    pub truncated: bool,
}

/// Local administrators.
#[derive(Debug, Default, Serialize, Deserialize, ToSchema)]
#[serde(default)]
pub struct AdministratorsCheck {
    /// Null when it could not be read.
    pub value: Option<AdministratorsBody>,
    /// Why it could not be read.
    pub error: Option<String>,
}

/// Remote Desktop settings.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct RemoteDesktopBody {
    /// Connections are allowed.
    pub enabled: bool,
    /// Sign-in is required before a session starts (NLA), if known.
    pub nla_required: Option<bool>,
}

/// Remote Desktop.
#[derive(Debug, Default, Serialize, Deserialize, ToSchema)]
#[serde(default)]
pub struct RemoteDesktopCheck {
    /// Null when it could not be read.
    pub value: Option<RemoteDesktopBody>,
    /// Why it could not be read.
    pub error: Option<String>,
}

/// Every setting an agent reads. In each, `value` is null when it could not be
/// read and `error` then says why; that is not the same as "off".
#[derive(Debug, Default, Serialize, Deserialize, ToSchema)]
#[serde(default)]
pub struct SecurityChecksBody {
    /// Encryption of the Windows drive.
    pub encryption: EncryptionCheck,
    /// Security chip.
    pub tpm: TpmCheck,
    /// Secure Boot.
    pub secure_boot: SwitchCheck,
    /// Antivirus.
    pub antivirus: AntivirusCheck,
    /// Windows Firewall.
    pub firewall: FirewallCheck,
    /// Local administrators.
    pub administrators: AdministratorsCheck,
    /// Remote Desktop.
    pub remote_desktop: RemoteDesktopCheck,
    /// Whether the file server accepts SMB 1.
    pub smb1: SwitchCheck,
    /// User Account Control.
    pub uac: SwitchCheck,
}

/// The security settings of one device.
#[derive(Debug, Serialize, ToSchema)]
pub struct SecurityStatusItem {
    /// Device id.
    #[schema(value_type = String)]
    pub device_id: Uuid,
    /// Owning client.
    #[schema(value_type = String)]
    pub client_id: Uuid,
    /// Site.
    #[schema(value_type = String)]
    pub site_id: Uuid,
    /// Hostname.
    pub hostname: String,
    /// When the settings were read (RFC 3339); null means never.
    pub checked_at: Option<String>,
    /// The settings; null when they were never read.
    pub checks: Option<SecurityChecksBody>,
}

/// A page of security settings.
#[derive(Debug, Serialize, ToSchema)]
pub struct SecurityStatusPage {
    /// Active Windows devices, ordered by id.
    pub items: Vec<SecurityStatusItem>,
    /// Cursor of the next page; null on the last page.
    pub next_cursor: Option<String>,
}

/// Query of the security status list.
#[derive(Debug, Deserialize, IntoParams)]
pub struct SecurityStatusQuery {
    /// Only devices of this client.
    #[param(value_type = Option<String>)]
    pub client_id: Option<Uuid>,
    /// Only devices at this site.
    #[param(value_type = Option<String>)]
    pub site_id: Option<Uuid>,
    /// Opaque cursor from a previous page; valid only with the same filters.
    pub cursor: Option<String>,
    /// Page size, 1..=200 (default 50).
    pub limit: Option<i64>,
}

fn item(r: StatusRow) -> Result<SecurityStatusItem, ApiError> {
    let checks = r
        .checks
        .map(serde_json::from_value)
        .transpose()
        .map_err(|e| ApiError::internal(format!("stored security settings: {e}")))?;
    Ok(SecurityStatusItem {
        device_id: r.device_id,
        client_id: r.client_id,
        site_id: r.site_id,
        hostname: r.hostname,
        checked_at: r.checked_at.map(|t| t.to_rfc3339()),
        checks,
    })
}

/// The security settings of each active Windows device. Devices whose agent
/// never reported them are listed with a null `checked_at`.
#[utoipa::path(
    get,
    path = "/api/v1/security-status",
    params(SecurityStatusQuery),
    security(("bearer" = [])),
    responses(
        (status = 200, description = "A page of devices", body = SecurityStatusPage),
        (status = 400, description = "Invalid limit or cursor", body = ErrorBody),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Caller has no role granting device access", body = ErrorBody)
    )
)]
pub async fn security_status(
    State(state): State<AppState>,
    caller: Caller,
    Query(q): Query<SecurityStatusQuery>,
) -> Result<Json<SecurityStatusPage>, ApiError> {
    let limit = q.limit.unwrap_or(DEFAULT_LIMIT);
    if !(1..=MAX_LIMIT).contains(&limit) {
        return Err(ApiError::BadRequest("limit must be 1..200".into()));
    }
    let tag: [u8; 32] =
        Sha256::digest(format!("security-status:{:?}:{:?}", q.client_id, q.site_id)).into();
    let after = q
        .cursor
        .as_deref()
        .map(|c| cursor::decode_seq(c, &tag).map(|(_, id)| id))
        .transpose()?;
    let f = StatusFilter {
        client_id: q.client_id,
        site_id: q.site_id,
        after,
        limit: limit + 1,
    };
    let mut tx = begin_scoped(&state.pool, &caller.scope, &caller.claims.actor()).await?;
    let mut rows = security::status(&mut tx, &f).await?;
    drop(tx);
    let more = rows.len() as i64 > limit;
    rows.truncate(limit as usize);
    let next_cursor = match rows.last() {
        Some(last) if more => Some(cursor::encode_seq(0, last.device_id, &tag)),
        _ => None,
    };
    Ok(Json(SecurityStatusPage {
        items: rows.into_iter().map(item).collect::<Result<_, _>>()?,
        next_cursor,
    }))
}
