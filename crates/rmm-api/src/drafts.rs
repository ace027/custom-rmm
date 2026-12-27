//! Authoring catalog actions: the block list, full definitions, and unsigned
//! drafts up to the request file that `rmm-sign review` signs offline.
//!
//! Nothing here signs. A draft reaches an agent only after an admin has signed
//! its frozen payload with the catalog key and uploaded the envelope through
//! `PUT /api/v1/catalog`, which verifies the signature.

use std::collections::BTreeSet;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use rmm_db::drafts::{self, DraftRow};
use rmm_db::repo::{self, Tx};
use rmm_db::scope::{Scope, begin_scoped};
use rmm_recipe::definition::{Definition, Platform};
use rmm_recipe::validate::{
    ArgKind, BLOCKS, DEFAULT_MAX_LEN, MAX_DESCRIPTION, MAX_PARAMS, MAX_RETRIES, MAX_SCRIPT_BYTES,
    MAX_STEPS, MAX_STRING_LEN, MAX_TIMEOUT_S, PATCH_CAPABILITY, PLATFORMS_SINCE, SCRIPT_FIRST_LINE,
    SCRIPTS_SINCE, capability_allowed, validate_definition,
};
use rmm_trust::envelope::Envelope;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::types::{JsonValue, Uuid};
use utoipa::ToSchema;

use crate::actions::{check_definition, decode_content_id, load_trust};
use crate::auth::{Admin, RequireRole, Technician};
use crate::state::AppState;
use crate::{ApiError, ErrorBody};

/// Format marker of a signing request file.
pub const SIGNING_REQUEST_FORMAT: &str = "rmm.signing-request/1";
/// Largest draft accepted, as serialized JSON.
const MAX_DRAFT_BYTES: usize = 256 * 1024;
/// Most drafts one listing returns.
const MAX_ROWS: i64 = 500;
/// Longest rejection reason in bytes.
const MAX_REASON: usize = 1000;

fn hex(bytes: &[u8]) -> String {
    data_encoding::HEXLOWER.encode(bytes)
}

fn scope() -> Scope {
    Scope::Service("admin-catalog")
}

/// One argument of a building block.
#[derive(Debug, Serialize, ToSchema)]
pub struct BlockArg {
    /// Argument name.
    pub name: String,
    /// `string`, `int` or `bool`.
    pub kind: String,
    /// Whether a step must supply it.
    pub required: bool,
    /// Whether it must be written in the definition, not taken from a
    /// parameter or snapshot (script text).
    pub literal_only: bool,
}

/// One building block a step can use.
#[derive(Debug, Serialize, ToSchema)]
pub struct BlockItem {
    /// Block name.
    pub name: String,
    /// Capability group.
    pub capability: String,
    /// Arguments.
    pub args: Vec<BlockArg>,
    /// Whether later steps can use its captured value as a snapshot.
    pub produces_snapshot: bool,
}

/// A capability a definition can declare.
#[derive(Debug, Serialize, ToSchema)]
pub struct CapabilityItem {
    /// Capability group.
    pub name: String,
    /// Block capability groups such a definition may use.
    pub block_capabilities: Vec<String>,
    /// Whether the installed trust manifest lets agents run it.
    pub enabled: bool,
}

/// Limits the validator applies.
#[derive(Debug, Serialize, ToSchema)]
pub struct CatalogLimits {
    /// Longest `description` in bytes.
    pub max_description: usize,
    /// Most steps, all stages together.
    pub max_steps: usize,
    /// Most retries of one step.
    pub max_retries: u8,
    /// Longest overall timeout in seconds.
    pub max_timeout_s: u32,
    /// Most declared parameters.
    pub max_params: usize,
    /// `max_len` of a string parameter that declares none.
    pub default_max_len: u32,
    /// Largest `max_len` of a string parameter.
    pub max_string_len: u32,
    /// Oldest `min_agent_version` a new definition may set.
    pub lowest_min_agent_version: String,
    /// Oldest `min_agent_version` of a definition that uses `script.run`.
    pub script_min_agent_version: String,
    /// Most script text a definition may contain, in bytes.
    pub max_script_bytes: usize,
    /// The line every script must start with.
    pub script_first_line: String,
}

/// Everything needed to build a definition form.
#[derive(Debug, Serialize, ToSchema)]
pub struct BlockList {
    /// Available blocks.
    pub blocks: Vec<BlockItem>,
    /// Capabilities a definition can declare.
    pub capabilities: Vec<CapabilityItem>,
    /// Platforms a definition can list; it must list at least one.
    pub platforms: Vec<String>,
    /// Validator limits.
    pub limits: CatalogLimits,
}

/// A stored, signed definition with its steps.
#[derive(Debug, Serialize, ToSchema)]
pub struct DefinitionBody {
    /// Hex SHA-256 of the definition payload.
    pub content_id: String,
    /// The definition document.
    #[schema(value_type = Object)]
    pub definition: Definition,
}

/// Create a draft.
#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateDraftRequest {
    /// The definition JSON; may be incomplete. `version` is ignored.
    #[schema(value_type = Object)]
    pub definition: JsonValue,
}

/// Save a draft.
#[derive(Debug, Deserialize, ToSchema)]
pub struct SaveDraftRequest {
    /// The definition JSON; may be incomplete. `version` is ignored.
    #[schema(value_type = Object)]
    pub definition: JsonValue,
    /// The revision last read; a different stored one answers 409.
    pub revision: i32,
}

/// Submit a draft for signing.
#[derive(Debug, Deserialize, ToSchema)]
pub struct SubmitDraftRequest {
    /// The revision last read; a different stored one answers 409.
    pub revision: i32,
}

/// Reject a submitted draft.
#[derive(Debug, Deserialize, ToSchema)]
pub struct RejectDraftRequest {
    /// Why (1..=1000 bytes).
    pub reason: String,
}

/// A draft as listed.
#[derive(Debug, Serialize, ToSchema)]
pub struct DraftItem {
    /// Draft id.
    #[schema(value_type = String)]
    pub id: Uuid,
    /// Action id in the draft (empty until set).
    pub action_id: String,
    /// Title in the draft (empty until set).
    pub title: String,
    /// `draft`, `submitted` or `published`.
    pub state: String,
    /// Incremented by every change.
    pub revision: i32,
    /// Version assigned on submit.
    pub version: Option<i32>,
    /// Hex content id of the frozen payload, once submitted.
    pub content_id: Option<String>,
    /// Who created it.
    pub author: String,
    /// Who changed it last.
    pub updated_by: String,
    /// Why it was last rejected; cleared by the next save or submit.
    pub reject_reason: Option<String>,
    /// Creation time (RFC 3339).
    pub created_at: String,
    /// Time of the last change (RFC 3339).
    pub updated_at: String,
}

/// A draft with its content.
#[derive(Debug, Serialize, ToSchema)]
pub struct DraftBody {
    /// Metadata.
    #[serde(flatten)]
    pub item: DraftItem,
    /// The draft JSON.
    #[schema(value_type = Object)]
    pub definition: JsonValue,
}

/// Outcome of validating a draft.
#[derive(Debug, Serialize, ToSchema)]
pub struct ValidationResult {
    /// Whether the draft can be submitted.
    pub ok: bool,
    /// What is wrong. The validator stops at the first problem.
    pub errors: Vec<ValidationIssue>,
}

/// One validation problem.
#[derive(Debug, Serialize, ToSchema)]
pub struct ValidationIssue {
    /// Human-readable problem, naming the block and argument where it applies.
    pub message: String,
}

/// The file `rmm-sign review` reads. Byte fields are lowercase hex.
#[derive(Debug, Serialize, ToSchema)]
pub struct SigningRequest {
    /// Always `rmm.signing-request/1`.
    pub format: String,
    /// The exact payload to sign.
    pub payload: String,
    /// Signed envelope of the newest earlier version that still verifies.
    pub previous: Option<String>,
    /// The installed trust manifest envelope.
    pub manifest: Option<String>,
}

fn item(d: &DraftRow) -> DraftItem {
    DraftItem {
        id: d.id,
        action_id: d.action_id.clone(),
        title: text(&d.definition, "title"),
        state: d.state.clone(),
        revision: d.revision,
        version: d.version,
        content_id: d.content_id.as_deref().map(hex),
        author: d.author.clone(),
        updated_by: d.updated_by.clone(),
        reject_reason: d.reject_reason.clone(),
        created_at: d.created_at.to_rfc3339(),
        updated_at: d.updated_at.to_rfc3339(),
    }
}

fn body(d: DraftRow) -> DraftBody {
    DraftBody {
        item: item(&d),
        definition: d.definition,
    }
}

fn text(def: &JsonValue, field: &str) -> String {
    def.get(field)
        .and_then(JsonValue::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// Whether any string or key holds a NUL, which Postgres cannot store.
fn has_nul(v: &JsonValue) -> bool {
    match v {
        JsonValue::String(s) => s.contains('\0'),
        JsonValue::Array(a) => a.iter().any(has_nul),
        JsonValue::Object(o) => o.iter().any(|(k, v)| k.contains('\0') || has_nul(v)),
        _ => false,
    }
}

/// Check that a draft can be stored; it need not be a valid definition yet.
fn check_storable(def: &JsonValue) -> Result<(), ApiError> {
    if !def.is_object() {
        return Err(ApiError::Unprocessable(
            "definition must be an object".into(),
        ));
    }
    if def.to_string().len() > MAX_DRAFT_BYTES {
        return Err(ApiError::PayloadTooLarge("draft exceeds 256 KiB".into()));
    }
    if has_nul(def) {
        return Err(ApiError::Unprocessable(
            "definition must not contain NUL characters".into(),
        ));
    }
    Ok(())
}

/// Turn draft JSON into a validated definition with the given version. Unlike
/// definitions signed earlier, a new one must say where it runs.
fn build(def: &JsonValue, version: i32) -> Result<Definition, String> {
    let mut def = def.clone();
    if let Some(o) = def.as_object_mut() {
        o.insert("version".into(), version.into());
    }
    let def: Definition = serde_json::from_value(def).map_err(|e| e.to_string())?;
    if def.platforms.is_empty() {
        return Err("platforms must list at least one platform".into());
    }
    validate_definition(&def, BLOCKS).map_err(|e| e.to_string())?;
    Ok(def)
}

async fn audit(
    tx: &mut Tx<'_>,
    actor: &str,
    action: &str,
    d: &DraftRow,
    extra: Option<(&str, &str)>,
) -> Result<(), ApiError> {
    let mut detail = serde_json::json!({
        "action_id": d.action_id,
        "revision": d.revision,
        "version": d.version,
        "content_id": d.content_id.as_deref().map(hex),
    });
    if let Some((k, v)) = extra {
        detail[k] = v.into();
    }
    let target = format!("action_draft:{}", d.id);
    repo::insert_audit(tx, actor, action, None, &target, &detail).await?;
    Ok(())
}

/// The locked draft, which must be in `state`.
async fn locked(tx: &mut Tx<'_>, id: Uuid, state: &str) -> Result<DraftRow, ApiError> {
    let d = drafts::get(tx, id, true).await?.ok_or_else(unknown)?;
    if d.state != state {
        return Err(ApiError::Conflict(format!(
            "draft is {}, not {state}",
            d.state
        )));
    }
    Ok(d)
}

fn unknown() -> ApiError {
    ApiError::NotFound("unknown draft".into())
}

fn check_revision(d: &DraftRow, revision: i32) -> Result<(), ApiError> {
    if d.revision == revision {
        Ok(())
    } else {
        Err(ApiError::Conflict(
            "the draft was changed since it was read".into(),
        ))
    }
}

/// List the building blocks, capabilities and limits for a builder form.
#[utoipa::path(
    get,
    path = "/api/v1/catalog/blocks",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Blocks, capabilities and limits", body = BlockList),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Missing RMM.Admin", body = ErrorBody)
    )
)]
pub async fn list_blocks(
    State(state): State<AppState>,
    RequireRole(claims, _): RequireRole<Admin>,
) -> Result<Json<BlockList>, ApiError> {
    let mut tx = begin_scoped(&state.pool, &scope(), &claims.actor()).await?;
    let store = load_trust(&mut tx, &state).await?;
    let ceiling = store
        .manifest()
        .map(|m| m.capability_ceiling.clone())
        .unwrap_or_default();
    // Updates are installed by the patch scheduler; an action built here with
    // that block could never be run.
    let blocks = || BLOCKS.iter().filter(|b| b.capability != PATCH_CAPABILITY);
    let caps: BTreeSet<&str> = blocks().map(|b| b.capability).collect();
    Ok(Json(BlockList {
        blocks: blocks()
            .map(|b| BlockItem {
                name: b.name.to_owned(),
                capability: b.capability.to_owned(),
                args: b
                    .args
                    .iter()
                    .map(|(name, kind, required)| BlockArg {
                        name: (*name).to_owned(),
                        kind: match kind {
                            ArgKind::Str | ArgKind::Script => "string",
                            ArgKind::Int => "int",
                            ArgKind::Bool => "bool",
                        }
                        .to_owned(),
                        required: *required,
                        literal_only: *kind == ArgKind::Script,
                    })
                    .collect(),
                produces_snapshot: b.produces_snapshot,
            })
            .collect(),
        capabilities: caps
            .iter()
            .map(|cap| CapabilityItem {
                name: (*cap).to_owned(),
                block_capabilities: caps
                    .iter()
                    .filter(|b| capability_allowed(cap, b))
                    .map(|b| (*b).to_owned())
                    .collect(),
                enabled: ceiling.iter().any(|c| c == cap),
            })
            .collect(),
        platforms: Platform::ALL.map(|p| p.as_str().to_owned()).to_vec(),
        limits: CatalogLimits {
            max_description: MAX_DESCRIPTION,
            max_steps: MAX_STEPS,
            max_retries: MAX_RETRIES,
            max_timeout_s: MAX_TIMEOUT_S,
            max_params: MAX_PARAMS,
            default_max_len: DEFAULT_MAX_LEN,
            max_string_len: MAX_STRING_LEN,
            lowest_min_agent_version: PLATFORMS_SINCE.to_string(),
            script_min_agent_version: SCRIPTS_SINCE.to_string(),
            max_script_bytes: MAX_SCRIPT_BYTES,
            script_first_line: SCRIPT_FIRST_LINE.to_owned(),
        },
    }))
}

/// Read one stored definition with its steps. Technicians can read it too, so
/// that they see the text of a script before they run it.
#[utoipa::path(
    get,
    path = "/api/v1/catalog/{content_id}",
    params(("content_id" = String, Path, description = "Hex content id")),
    security(("bearer" = [])),
    responses(
        (status = 200, description = "The definition", body = DefinitionBody),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Integration identity or missing RMM.Admin/RMM.Technician", body = ErrorBody),
        (status = 404, description = "Unknown definition", body = ErrorBody),
        (status = 422, description = "Not a content id", body = ErrorBody)
    )
)]
pub async fn get_definition(
    State(state): State<AppState>,
    RequireRole(claims, _): RequireRole<Technician>,
    Path(content_id): Path<String>,
) -> Result<Json<DefinitionBody>, ApiError> {
    let id = decode_content_id(&content_id)?;
    let mut tx = begin_scoped(&state.pool, &scope(), &claims.actor()).await?;
    let row = rmm_db::actions::definition_by_content_id(&mut tx, &id)
        .await?
        .ok_or_else(|| ApiError::NotFound("unknown definition".into()))?;
    // Trust was verified at upload; decode only, same as the listing.
    let env = Envelope::from_bytes(&row.envelope).map_err(ApiError::internal)?;
    let definition =
        Definition::from_envelope_payload(&env.payload.0).map_err(ApiError::internal)?;
    Ok(Json(DefinitionBody {
        content_id: hex(&id),
        definition,
    }))
}

/// List drafts, most recently changed first (at most 500).
#[utoipa::path(
    get,
    path = "/api/v1/catalog/drafts",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Drafts", body = Vec<DraftItem>),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Missing RMM.Admin", body = ErrorBody)
    )
)]
pub async fn list_drafts(
    State(state): State<AppState>,
    RequireRole(claims, _): RequireRole<Admin>,
) -> Result<Json<Vec<DraftItem>>, ApiError> {
    let mut tx = begin_scoped(&state.pool, &scope(), &claims.actor()).await?;
    let rows = drafts::list(&mut tx, MAX_ROWS).await?;
    Ok(Json(rows.iter().map(item).collect()))
}

/// Create an unsigned draft.
#[utoipa::path(
    post,
    path = "/api/v1/catalog/drafts",
    request_body = CreateDraftRequest,
    security(("bearer" = [])),
    responses(
        (status = 201, description = "Draft created", body = DraftBody),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Missing RMM.Admin", body = ErrorBody),
        (status = 413, description = "Draft over 256 KiB", body = ErrorBody),
        (status = 422, description = "Not a JSON object", body = ErrorBody)
    )
)]
pub async fn create_draft(
    State(state): State<AppState>,
    RequireRole(claims, _): RequireRole<Admin>,
    Json(req): Json<CreateDraftRequest>,
) -> Result<(StatusCode, Json<DraftBody>), ApiError> {
    check_storable(&req.definition)?;
    let actor = claims.actor();
    let mut tx = begin_scoped(&state.pool, &scope(), &actor).await?;
    let action_id = text(&req.definition, "id");
    let d = drafts::insert(&mut tx, &action_id, &req.definition, &actor).await?;
    audit(&mut tx, &actor, "catalog.draft_create", &d, None).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(body(d))))
}

/// Read a draft.
#[utoipa::path(
    get,
    path = "/api/v1/catalog/drafts/{id}",
    params(("id" = String, Path, description = "Draft id")),
    security(("bearer" = [])),
    responses(
        (status = 200, description = "The draft", body = DraftBody),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Missing RMM.Admin", body = ErrorBody),
        (status = 404, description = "Unknown draft", body = ErrorBody)
    )
)]
pub async fn get_draft(
    State(state): State<AppState>,
    RequireRole(claims, _): RequireRole<Admin>,
    Path(id): Path<Uuid>,
) -> Result<Json<DraftBody>, ApiError> {
    let mut tx = begin_scoped(&state.pool, &scope(), &claims.actor()).await?;
    let d = drafts::get(&mut tx, id, false).await?.ok_or_else(unknown)?;
    Ok(Json(body(d)))
}

/// Save a draft that is not submitted.
#[utoipa::path(
    put,
    path = "/api/v1/catalog/drafts/{id}",
    params(("id" = String, Path, description = "Draft id")),
    request_body = SaveDraftRequest,
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Draft saved", body = DraftBody),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Missing RMM.Admin", body = ErrorBody),
        (status = 404, description = "Unknown draft", body = ErrorBody),
        (status = 409, description = "Changed since it was read, or no longer editable", body = ErrorBody),
        (status = 413, description = "Draft over 256 KiB", body = ErrorBody),
        (status = 422, description = "Not a JSON object", body = ErrorBody)
    )
)]
pub async fn save_draft(
    State(state): State<AppState>,
    RequireRole(claims, _): RequireRole<Admin>,
    Path(id): Path<Uuid>,
    Json(req): Json<SaveDraftRequest>,
) -> Result<Json<DraftBody>, ApiError> {
    check_storable(&req.definition)?;
    let actor = claims.actor();
    let mut tx = begin_scoped(&state.pool, &scope(), &actor).await?;
    check_revision(&locked(&mut tx, id, "draft").await?, req.revision)?;
    let action_id = text(&req.definition, "id");
    let d = drafts::save(&mut tx, id, &action_id, &req.definition, &actor).await?;
    audit(&mut tx, &actor, "catalog.draft_save", &d, None).await?;
    tx.commit().await?;
    Ok(Json(body(d)))
}

/// Delete a draft that is not submitted.
#[utoipa::path(
    delete,
    path = "/api/v1/catalog/drafts/{id}",
    params(("id" = String, Path, description = "Draft id")),
    security(("bearer" = [])),
    responses(
        (status = 204, description = "Draft deleted"),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Missing RMM.Admin", body = ErrorBody),
        (status = 404, description = "Unknown draft", body = ErrorBody),
        (status = 409, description = "Submitted or published", body = ErrorBody)
    )
)]
pub async fn delete_draft(
    State(state): State<AppState>,
    RequireRole(claims, _): RequireRole<Admin>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let actor = claims.actor();
    let mut tx = begin_scoped(&state.pool, &scope(), &actor).await?;
    let d = locked(&mut tx, id, "draft").await?;
    drafts::delete(&mut tx, id).await?;
    audit(&mut tx, &actor, "catalog.draft_delete", &d, None).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Check whether a stored draft could be submitted.
#[utoipa::path(
    post,
    path = "/api/v1/catalog/drafts/{id}/validate",
    params(("id" = String, Path, description = "Draft id")),
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Valid or not, with the problem", body = ValidationResult),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Missing RMM.Admin", body = ErrorBody),
        (status = 404, description = "Unknown draft", body = ErrorBody)
    )
)]
pub async fn validate_draft(
    State(state): State<AppState>,
    RequireRole(claims, _): RequireRole<Admin>,
    Path(id): Path<Uuid>,
) -> Result<Json<ValidationResult>, ApiError> {
    let mut tx = begin_scoped(&state.pool, &scope(), &claims.actor()).await?;
    let d = drafts::get(&mut tx, id, false).await?.ok_or_else(unknown)?;
    let errors: Vec<_> = build(&d.definition, 1)
        .err()
        .map(|message| ValidationIssue { message })
        .into_iter()
        .collect();
    Ok(Json(ValidationResult {
        ok: errors.is_empty(),
        errors,
    }))
}

/// Submit a draft: assign the next version and freeze the bytes to sign.
#[utoipa::path(
    post,
    path = "/api/v1/catalog/drafts/{id}/submit",
    params(("id" = String, Path, description = "Draft id")),
    request_body = SubmitDraftRequest,
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Draft submitted", body = DraftBody),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Missing RMM.Admin", body = ErrorBody),
        (status = 404, description = "Unknown draft", body = ErrorBody),
        (status = 409, description = "Changed since it was read, not a draft, or another draft of this action is submitted", body = ErrorBody),
        (status = 422, description = "The draft is not a valid definition", body = ErrorBody)
    )
)]
pub async fn submit_draft(
    State(state): State<AppState>,
    RequireRole(claims, _): RequireRole<Admin>,
    Path(id): Path<Uuid>,
    Json(req): Json<SubmitDraftRequest>,
) -> Result<Json<DraftBody>, ApiError> {
    let actor = claims.actor();
    let mut tx = begin_scoped(&state.pool, &scope(), &actor).await?;
    let d = locked(&mut tx, id, "draft").await?;
    check_revision(&d, req.revision)?;
    drafts::lock_action(&mut tx, &d.action_id).await?;
    let version = drafts::definitions_of(&mut tx, &d.action_id)
        .await?
        .first()
        .map_or(Some(1), |(v, _, _)| v.checked_add(1))
        .ok_or_else(|| ApiError::Conflict("this action has no versions left".into()))?;
    let def = build(&d.definition, version).map_err(ApiError::Unprocessable)?;
    let payload = def.to_canonical().map_err(ApiError::internal)?;
    let content_id: [u8; 32] = Sha256::digest(&payload).into();
    let d = drafts::submit(&mut tx, id, version, &payload, &content_id, &actor)
        .await?
        .ok_or_else(|| {
            ApiError::Conflict("another draft of this action is already submitted".into())
        })?;
    audit(&mut tx, &actor, "catalog.draft_submit", &d, None).await?;
    tx.commit().await?;
    Ok(Json(body(d)))
}

async fn reopen(
    state: &AppState,
    actor: &str,
    id: Uuid,
    reason: Option<&str>,
) -> Result<Json<DraftBody>, ApiError> {
    let mut tx = begin_scoped(&state.pool, &scope(), actor).await?;
    // Audited as it was, so the row names the version and bytes given up.
    let before = locked(&mut tx, id, "submitted").await?;
    let (action, extra) = match reason {
        Some(r) => ("catalog.draft_reject", Some(("reason", r))),
        None => ("catalog.draft_withdraw", None),
    };
    audit(&mut tx, actor, action, &before, extra).await?;
    let d = drafts::reopen(&mut tx, id, reason, actor).await?;
    tx.commit().await?;
    Ok(Json(body(d)))
}

/// Take a submitted draft back for editing.
#[utoipa::path(
    post,
    path = "/api/v1/catalog/drafts/{id}/withdraw",
    params(("id" = String, Path, description = "Draft id")),
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Editable again", body = DraftBody),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Missing RMM.Admin", body = ErrorBody),
        (status = 404, description = "Unknown draft", body = ErrorBody),
        (status = 409, description = "Not submitted", body = ErrorBody)
    )
)]
pub async fn withdraw_draft(
    State(state): State<AppState>,
    RequireRole(claims, _): RequireRole<Admin>,
    Path(id): Path<Uuid>,
) -> Result<Json<DraftBody>, ApiError> {
    reopen(&state, &claims.actor(), id, None).await
}

/// Reject a submitted draft with a reason; it becomes editable again.
#[utoipa::path(
    post,
    path = "/api/v1/catalog/drafts/{id}/reject",
    params(("id" = String, Path, description = "Draft id")),
    request_body = RejectDraftRequest,
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Editable again", body = DraftBody),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Missing RMM.Admin", body = ErrorBody),
        (status = 404, description = "Unknown draft", body = ErrorBody),
        (status = 409, description = "Not submitted", body = ErrorBody),
        (status = 422, description = "Reason missing or too long", body = ErrorBody)
    )
)]
pub async fn reject_draft(
    State(state): State<AppState>,
    RequireRole(claims, _): RequireRole<Admin>,
    Path(id): Path<Uuid>,
    Json(req): Json<RejectDraftRequest>,
) -> Result<Json<DraftBody>, ApiError> {
    let reason = req.reason.trim();
    if reason.is_empty() || reason.len() > MAX_REASON || reason.contains('\0') {
        return Err(ApiError::Unprocessable(
            "reason must be 1..=1000 bytes".into(),
        ));
    }
    reopen(&state, &claims.actor(), id, Some(reason)).await
}

/// The file to sign offline with `rmm-sign review`.
#[utoipa::path(
    get,
    path = "/api/v1/catalog/drafts/{id}/signing-request",
    params(("id" = String, Path, description = "Draft id")),
    security(("bearer" = [])),
    responses(
        (status = 200, description = "The signing request", body = SigningRequest),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Missing RMM.Admin", body = ErrorBody),
        (status = 404, description = "Unknown draft", body = ErrorBody),
        (status = 409, description = "Not submitted", body = ErrorBody)
    )
)]
pub async fn signing_request(
    State(state): State<AppState>,
    RequireRole(claims, _): RequireRole<Admin>,
    Path(id): Path<Uuid>,
) -> Result<Json<SigningRequest>, ApiError> {
    let mut tx = begin_scoped(&state.pool, &scope(), &claims.actor()).await?;
    let d = drafts::get(&mut tx, id, false).await?.ok_or_else(unknown)?;
    let (Some(payload), Some(version), "submitted") = (&d.payload, d.version, d.state.as_str())
    else {
        return Err(ApiError::Conflict(format!(
            "draft is {}, not submitted",
            d.state
        )));
    };
    let store = load_trust(&mut tx, &state).await?;
    let previous = drafts::definitions_of(&mut tx, &d.action_id)
        .await?
        .into_iter()
        .find(|(v, _, env)| *v < version && check_definition(&store, env).is_ok())
        .map(|(_, _, env)| hex(&env));
    let manifest = repo::latest_trust_artifacts(&mut tx)
        .await?
        .into_iter()
        .find(|(k, _, _)| k == "manifest")
        .map(|(_, _, env)| hex(&env));
    Ok(Json(SigningRequest {
        format: SIGNING_REQUEST_FORMAT.to_owned(),
        payload: hex(payload),
        previous,
        manifest,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn storable_drafts() {
        assert!(check_storable(&json!({})).is_ok());
        assert!(check_storable(&json!([])).is_err());
        assert!(check_storable(&json!({"a": ["x\0"]})).is_err());
        assert!(check_storable(&json!({"a\0": 1})).is_err());
        let big = "x".repeat(MAX_DRAFT_BYTES);
        assert!(matches!(
            check_storable(&json!({ "a": big })),
            Err(ApiError::PayloadTooLarge(_))
        ));
    }
}
