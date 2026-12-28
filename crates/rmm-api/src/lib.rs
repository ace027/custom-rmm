//! HTTP API routes and OpenAPI document.

pub mod actions;
pub mod admin;
pub mod artifacts;
pub mod attestation;
pub mod audit;
pub mod auth;
pub mod bulk;
pub mod caller;
pub mod catalog;
pub mod cursor;
pub mod devices;
pub mod distribution;
pub mod drafts;
pub mod enroll;
pub mod fleet;
pub mod history;
pub mod integration;
pub mod metrics;
pub mod patch_policy;
pub mod patch_runs;
pub mod patch_scheduler;
pub mod patches;
pub mod recording;
pub mod recording_crypto;
pub mod relay;
pub mod scan;
pub mod security;
pub mod shell;
pub mod software;
pub mod state;
pub mod technicians;
pub mod tools;
pub mod webhooks;

use axum::extract::DefaultBodyLimit;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use serde::Serialize;
use utoipa::openapi::security::{HttpAuthScheme, HttpBuilder, SecurityScheme};
use utoipa::{Modify, OpenApi, ToSchema};

pub use state::{AppState, TrustRoots, load_command_key};

/// Body returned by the health endpoint.
#[derive(Debug, Serialize, ToSchema)]
pub struct Health {
    /// Always `ok` when the process is serving.
    pub status: String,
}

/// JSON error body.
#[derive(Debug, Serialize, ToSchema)]
pub struct ErrorBody {
    /// Human-readable reason.
    pub error: String,
}

/// Errors returned by handlers; rendered as `{"error": "..."}`.
#[derive(Debug)]
pub enum ApiError {
    /// 400.
    BadRequest(String),
    /// 401 (deliberately uninformative).
    Unauthorized,
    /// 403.
    Forbidden,
    /// 404.
    NotFound(String),
    /// 409.
    Conflict(String),
    /// 410.
    Gone(String),
    /// 412.
    PreconditionFailed(String),
    /// 422.
    Unprocessable(String),
    /// 413.
    PayloadTooLarge(String),
    /// 429.
    TooManyRequests,
    /// 503.
    Unavailable(String),
    /// 500; the cause is logged, not returned.
    Internal,
}

impl ApiError {
    pub(crate) fn internal(err: impl std::fmt::Display) -> Self {
        tracing::error!(%err, "internal error");
        Self::Internal
    }
}

impl From<rmm_db::DbError> for ApiError {
    fn from(err: rmm_db::DbError) -> Self {
        Self::internal(err)
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(err: sqlx::Error) -> Self {
        Self::internal(err)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, msg) = match self {
            Self::BadRequest(m) => (StatusCode::BAD_REQUEST, m),
            Self::Unauthorized => (StatusCode::UNAUTHORIZED, "unauthorized".to_string()),
            Self::Forbidden => (StatusCode::FORBIDDEN, "forbidden".to_string()),
            Self::NotFound(m) => (StatusCode::NOT_FOUND, m),
            Self::Conflict(m) => (StatusCode::CONFLICT, m),
            Self::Gone(m) => (StatusCode::GONE, m),
            Self::PreconditionFailed(m) => (StatusCode::PRECONDITION_FAILED, m),
            Self::PayloadTooLarge(m) => (StatusCode::PAYLOAD_TOO_LARGE, m),
            Self::Unprocessable(m) => (StatusCode::UNPROCESSABLE_ENTITY, m),
            Self::Unavailable(m) => (StatusCode::SERVICE_UNAVAILABLE, m),
            Self::TooManyRequests => (StatusCode::TOO_MANY_REQUESTS, "rate limited".to_string()),
            Self::Internal => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal error".to_string(),
            ),
        };
        (status, Json(ErrorBody { error: msg })).into_response()
    }
}

/// Liveness probe.
#[utoipa::path(
    get,
    path = "/healthz",
    responses((status = 200, description = "Service is healthy", body = Health))
)]
async fn healthz() -> Json<Health> {
    Json(Health {
        status: "ok".to_string(),
    })
}

struct BearerAuth;

impl Modify for BearerAuth {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        let components = openapi.components.get_or_insert_with(Default::default);
        components.add_security_scheme(
            "bearer",
            SecurityScheme::Http(
                HttpBuilder::new()
                    .scheme(HttpAuthScheme::Bearer)
                    .bearer_format("JWT")
                    .build(),
            ),
        );
    }
}

/// OpenAPI document for the RMM API.
#[derive(Debug, OpenApi)]
#[openapi(
    info(title = "RMM API"),
    paths(
        healthz,
        enroll::enroll,
        admin::create_enrollment_token,
        admin::revoke_agent,
        admin::approve_device,
        admin::reject_device,
        admin::merge_device,
        admin::archive_device,
        admin::get_trust,
        admin::put_trust,
        fleet::list_agents,
        fleet::get_rollout,
        fleet::change_rollout,
        artifacts::upload_artifact,
        artifacts::download_artifact,
        actions::put_catalog,
        catalog::list_catalog,
        drafts::list_blocks,
        drafts::get_definition,
        drafts::list_drafts,
        drafts::create_draft,
        drafts::get_draft,
        drafts::save_draft,
        drafts::delete_draft,
        drafts::validate_draft,
        drafts::submit_draft,
        drafts::withdraw_draft,
        drafts::reject_draft,
        drafts::signing_request,
        actions::issue_action,
        actions::get_action_run,
        bulk::preview,
        bulk::execute,
        technicians::list_credentials,
        technicians::revoke_credential,
        technicians::register_begin,
        technicians::register_finish,
        technicians::techlist_draft,
        shell::create_grant,
        shell::open_shell,
        relay::shell_ws,
        recording::get_recording,
        integration::put_client,
        integration::put_site,
        integration::offboard_client,
        integration::put_technician_clients,
        audit::list_audit,
        devices::list_devices,
        devices::get_device,
        history::list_device_events,
        metrics::get_metrics,
        scan::inventory_scan,
        scan::update_scan,
        patches::device_updates,
        patches::client_updates,
        patches::patch_status,
        security::security_status,
        software::list_software,
        software::software_status,
        patch_policy::list_policies,
        patch_policy::put_policy,
        patch_policy::delete_policy,
        patch_policy::put_decisions,
        patch_runs::list_runs,
        patch_runs::get_run,
        history::list_action_runs,
        history::list_enrollment_tokens,
        history::revoke_enrollment_token,
        webhooks::create_webhook,
        webhooks::list_webhooks,
        webhooks::rotate_webhook,
        webhooks::delete_webhook,
        webhooks::list_dead_letters,
        webhooks::replay_delivery
    ),
    components(schemas(
        Health,
        ErrorBody,
        admin::CreateTokenRequest,
        admin::CreateTokenResponse,
        fleet::AgentRow,
        fleet::AgentList,
        fleet::LatestRelease,
        fleet::VersionCount,
        fleet::Rollout,
        artifacts::UploadResponse,
        actions::CatalogEntry,
        catalog::CatalogItem,
        drafts::BlockArg,
        drafts::BlockItem,
        drafts::CapabilityItem,
        drafts::CatalogLimits,
        drafts::BlockList,
        drafts::DefinitionBody,
        drafts::CreateDraftRequest,
        drafts::SaveDraftRequest,
        drafts::SubmitDraftRequest,
        drafts::RejectDraftRequest,
        drafts::DraftItem,
        drafts::DraftBody,
        drafts::ValidationResult,
        drafts::ValidationIssue,
        drafts::SigningRequest,
        actions::IssueRequest,
        actions::IssueResponse,
        actions::ActionRunResponse,
        bulk::BulkRequest,
        bulk::ExecuteRequest,
        bulk::PreviewDevice,
        bulk::PreviewResponse,
        bulk::ExecuteResponse,
        technicians::AuthenticatorSelection,
        technicians::CredentialItem,
        technicians::CredentialList,
        technicians::RegisterBeginResponse,
        technicians::RegisterFinishRequest,
        technicians::RegisterFinishResponse,
        shell::GrantRequest,
        shell::GrantResponse,
        shell::OpenRequest,
        shell::OpenResponse,
        shell::RunAs,
        integration::ClientBody,
        integration::SiteBody,
        integration::ClientResponse,
        integration::SiteResponse,
        integration::OffboardResponse,
        integration::TechnicianClientsBody,
        integration::TechnicianClientsResponse,
        audit::AuditItem,
        audit::AuditPage,
        devices::AgentBody,
        devices::DeviceItem,
        devices::DevicePage,
        devices::DeviceDetailBody,
        metrics::PointBody,
        metrics::MetricsBody,
        patches::UpdateScanItem,
        patches::DeviceUpdateItem,
        patches::DeviceUpdatesBody,
        patches::ClientUpdateItem,
        patches::PatchStatusItem,
        patches::PatchStatusPage,
        security::SwitchCheck,
        security::EncryptionBody,
        security::EncryptionCheck,
        security::TpmBody,
        security::TpmCheck,
        security::ProductBody,
        security::AntivirusBody,
        security::AntivirusCheck,
        security::FirewallBody,
        security::FirewallCheck,
        security::AdministratorBody,
        security::AdministratorsBody,
        security::AdministratorsCheck,
        security::RemoteDesktopBody,
        security::RemoteDesktopCheck,
        security::SecurityChecksBody,
        security::SecurityStatusItem,
        security::SecurityStatusPage,
        software::SoftwareItem,
        software::SoftwarePage,
        software::SoftwareStatusItem,
        software::SoftwareStatusPage,
        patch_policy::PolicyItem,
        patch_policy::PolicyList,
        patch_policy::PolicyBody,
        patch_policy::RestartMode,
        patch_policy::UpdateRef,
        patch_policy::DecisionRequest,
        patch_policy::DecisionKind,
        patch_runs::PatchRunItem,
        patch_runs::PatchRunPage,
        patch_runs::PatchRunUpdate,
        patch_runs::PatchRunBody,
        history::EventItem,
        history::EventPage,
        history::RunItem,
        history::RunPage,
        history::TokenItem,
        history::TokenPage,
        webhooks::CreateWebhookRequest,
        webhooks::CreateWebhookResponse,
        webhooks::RotateWebhookResponse,
        webhooks::WebhookItem,
        webhooks::DeadLetterItem,
        webhooks::DeadLetterPage
    )),
    modifiers(&BearerAuth)
)]
pub struct ApiDoc;

async fn openapi() -> Json<utoipa::openapi::OpenApi> {
    Json(ApiDoc::openapi())
}

/// Build the API router.
pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/openapi.json", get(openapi))
        .route("/v1/enroll", post(enroll::enroll))
        .route(
            "/api/v1/enrollment-tokens",
            post(admin::create_enrollment_token).get(history::list_enrollment_tokens),
        )
        .route(
            "/api/v1/enrollment-tokens/{token_id}/revoke",
            post(history::revoke_enrollment_token),
        )
        .route(
            "/api/v1/devices/{device_id}/events",
            get(history::list_device_events),
        )
        .route(
            "/api/v1/devices/{device_id}/metrics",
            get(metrics::get_metrics),
        )
        .route(
            "/api/v1/devices/{device_id}/inventory-scan",
            post(scan::inventory_scan),
        )
        .route(
            "/api/v1/devices/{device_id}/update-scan",
            post(scan::update_scan),
        )
        .route(
            "/api/v1/devices/{device_id}/updates",
            get(patches::device_updates),
        )
        .route(
            "/api/v1/clients/{client_id}/updates",
            get(patches::client_updates),
        )
        .route("/api/v1/patch-status", get(patches::patch_status))
        .route("/api/v1/security-status", get(security::security_status))
        .route("/api/v1/software", get(software::list_software))
        .route("/api/v1/software-status", get(software::software_status))
        .route(
            "/api/v1/clients/{client_id}/patch-policies",
            get(patch_policy::list_policies)
                .put(patch_policy::put_policy)
                .delete(patch_policy::delete_policy),
        )
        .route(
            "/api/v1/clients/{client_id}/update-decisions",
            put(patch_policy::put_decisions),
        )
        .route(
            "/api/v1/clients/{client_id}/patch-runs",
            get(patch_runs::list_runs),
        )
        .route("/api/v1/patch-runs/{run_id}", get(patch_runs::get_run))
        .route("/api/v1/action-runs", get(history::list_action_runs))
        .route(
            "/api/v1/agents/{agent_id}/revoke",
            post(admin::revoke_agent),
        )
        .route("/api/v1/audit", get(audit::list_audit))
        .route("/api/v1/devices", get(devices::list_devices))
        .route("/api/v1/devices/{device_id}", get(devices::get_device))
        .route(
            "/api/v1/devices/{device_id}/approve",
            post(admin::approve_device),
        )
        .route(
            "/api/v1/devices/{device_id}/reject",
            post(admin::reject_device),
        )
        .route(
            "/api/v1/devices/{device_id}/merge",
            post(admin::merge_device),
        )
        .route(
            "/api/v1/devices/{device_id}/archive",
            post(admin::archive_device),
        )
        .route(
            "/api/v1/trust/{kind}",
            get(admin::get_trust).put(admin::put_trust),
        )
        .route("/api/v1/admin/agents", get(fleet::list_agents))
        .route(
            "/api/v1/admin/rollout",
            get(fleet::get_rollout).post(fleet::change_rollout),
        )
        .route(
            "/api/v1/admin/artifacts",
            post(artifacts::upload_artifact).layer(DefaultBodyLimit::max(artifacts::BODY_LIMIT)),
        )
        .route(
            "/v1/artifacts/{sha256_hex}",
            get(artifacts::download_artifact),
        )
        .route(
            "/api/v1/catalog",
            put(actions::put_catalog).get(catalog::list_catalog),
        )
        .route("/api/v1/catalog/blocks", get(drafts::list_blocks))
        .route("/api/v1/catalog/{content_id}", get(drafts::get_definition))
        .route(
            "/api/v1/catalog/drafts",
            get(drafts::list_drafts).post(drafts::create_draft),
        )
        .route(
            "/api/v1/catalog/drafts/{id}",
            get(drafts::get_draft)
                .put(drafts::save_draft)
                .delete(drafts::delete_draft),
        )
        .route(
            "/api/v1/catalog/drafts/{id}/validate",
            post(drafts::validate_draft),
        )
        .route(
            "/api/v1/catalog/drafts/{id}/submit",
            post(drafts::submit_draft),
        )
        .route(
            "/api/v1/catalog/drafts/{id}/withdraw",
            post(drafts::withdraw_draft),
        )
        .route(
            "/api/v1/catalog/drafts/{id}/reject",
            post(drafts::reject_draft),
        )
        .route(
            "/api/v1/catalog/drafts/{id}/signing-request",
            get(drafts::signing_request),
        )
        .route(
            "/api/v1/agents/{agent_id}/actions",
            post(actions::issue_action),
        )
        .route("/api/v1/action-runs/{cmd_id}", get(actions::get_action_run))
        .route("/api/v1/bulk-actions/preview", post(bulk::preview))
        .route("/api/v1/bulk-actions", post(bulk::execute))
        .route(
            "/api/v1/technicians/me/credentials",
            get(technicians::list_credentials),
        )
        .route(
            "/api/v1/technicians/me/credentials/{cred_id}",
            delete(technicians::revoke_credential),
        )
        .route(
            "/api/v1/technicians/me/credentials/register/begin",
            post(technicians::register_begin),
        )
        .route(
            "/api/v1/technicians/me/credentials/register/finish",
            post(technicians::register_finish),
        )
        .route(
            "/api/v1/admin/techlist-draft",
            get(technicians::techlist_draft),
        )
        .route("/api/v1/agents/{agent_id}/shell", post(shell::create_grant))
        .route(
            "/api/v1/shell-sessions/{grant_id}/open",
            post(shell::open_shell),
        )
        .route(
            "/api/v1/shell-sessions/{session_id}/ws",
            get(relay::shell_ws),
        )
        .route(
            "/api/v1/shell-sessions/{session_id}/recording",
            get(recording::get_recording),
        )
        .route(
            "/api/v1/integration/clients/{psa_company_id}",
            put(integration::put_client),
        )
        .route(
            "/api/v1/integration/clients/{psa_company_id}/sites/{psa_site_id}",
            put(integration::put_site),
        )
        .route(
            "/api/v1/integration/clients/{psa_company_id}/offboard",
            post(integration::offboard_client),
        )
        .route(
            "/api/v1/integration/technicians/{tech_id}/clients",
            put(integration::put_technician_clients),
        )
        .route(
            "/api/v1/webhooks",
            post(webhooks::create_webhook).get(webhooks::list_webhooks),
        )
        .route(
            "/api/v1/webhooks/{id}/rotate",
            post(webhooks::rotate_webhook),
        )
        .route("/api/v1/webhooks/{id}", delete(webhooks::delete_webhook))
        .route(
            "/api/v1/webhooks/{id}/dead-letters",
            get(webhooks::list_dead_letters),
        )
        .route(
            "/api/v1/webhooks/deliveries/{delivery_id}/replay",
            post(webhooks::replay_delivery),
        )
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doc_title() {
        let doc = ApiDoc::openapi();
        assert_eq!(doc.info.title, "RMM API");
        assert_eq!(doc.info.version, env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn doc_lists_routes() {
        let doc = ApiDoc::openapi();
        for p in [
            "/healthz",
            "/v1/enroll",
            "/api/v1/enrollment-tokens",
            "/api/v1/agents/{agent_id}/revoke",
            "/api/v1/audit",
            "/api/v1/devices",
            "/api/v1/devices/{device_id}",
            "/api/v1/devices/{device_id}/events",
            "/api/v1/devices/{device_id}/metrics",
            "/api/v1/devices/{device_id}/inventory-scan",
            "/api/v1/devices/{device_id}/update-scan",
            "/api/v1/devices/{device_id}/updates",
            "/api/v1/clients/{client_id}/updates",
            "/api/v1/patch-status",
            "/api/v1/security-status",
            "/api/v1/software",
            "/api/v1/software-status",
            "/api/v1/action-runs",
            "/api/v1/enrollment-tokens/{token_id}/revoke",
            "/api/v1/devices/{device_id}/approve",
            "/api/v1/devices/{device_id}/reject",
            "/api/v1/devices/{device_id}/merge",
            "/api/v1/devices/{device_id}/archive",
            "/api/v1/trust/{kind}",
            "/api/v1/admin/artifacts",
            "/api/v1/admin/agents",
            "/api/v1/admin/rollout",
            "/v1/artifacts/{sha256_hex}",
            "/api/v1/catalog",
            "/api/v1/catalog/blocks",
            "/api/v1/catalog/{content_id}",
            "/api/v1/catalog/drafts",
            "/api/v1/catalog/drafts/{id}",
            "/api/v1/catalog/drafts/{id}/validate",
            "/api/v1/catalog/drafts/{id}/submit",
            "/api/v1/catalog/drafts/{id}/withdraw",
            "/api/v1/catalog/drafts/{id}/reject",
            "/api/v1/catalog/drafts/{id}/signing-request",
            "/api/v1/agents/{agent_id}/actions",
            "/api/v1/action-runs/{cmd_id}",
            "/api/v1/bulk-actions/preview",
            "/api/v1/bulk-actions",
            "/api/v1/technicians/me/credentials",
            "/api/v1/technicians/me/credentials/{cred_id}",
            "/api/v1/technicians/me/credentials/register/begin",
            "/api/v1/technicians/me/credentials/register/finish",
            "/api/v1/admin/techlist-draft",
            "/api/v1/agents/{agent_id}/shell",
            "/api/v1/shell-sessions/{grant_id}/open",
            "/api/v1/shell-sessions/{session_id}/ws",
            "/api/v1/shell-sessions/{session_id}/recording",
            "/api/v1/integration/clients/{psa_company_id}",
            "/api/v1/integration/clients/{psa_company_id}/sites/{psa_site_id}",
            "/api/v1/integration/clients/{psa_company_id}/offboard",
            "/api/v1/integration/technicians/{tech_id}/clients",
            "/api/v1/webhooks",
            "/api/v1/webhooks/{id}/rotate",
            "/api/v1/webhooks/{id}",
            "/api/v1/webhooks/{id}/dead-letters",
            "/api/v1/webhooks/deliveries/{delivery_id}/replay",
        ] {
            assert!(doc.paths.paths.contains_key(p), "missing {p}");
        }
    }
}
