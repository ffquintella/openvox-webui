//! Plugin admin API and UI registry endpoints (T69 to T72).
//!
//! `plugins:admin` is `Resource::Plugins` + `Action::Admin`; `plugins:trust`
//! is `Resource::PluginTrust` + `Action::Admin`, kept separate so installing
//! plugins never implies the power to widen the set of trusted signers.

use std::collections::HashMap;

use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde_json::json;

use crate::{
    middleware::AuthUser,
    models::*,
    services::{
        auth_pipeline::AuthPipeline,
        plugins::{
            slots, ui_assets, InstallOptions, PluginError, TrustRequest, AUDIT_PLUGINS, AUDIT_TRUST,
        },
        AuthService,
    },
    utils::{error::ErrorResponse, AppError},
    AppState,
};

const MAX_UPLOAD_BYTES: usize = 40 * 1024 * 1024;

/// Emits a platform event with the acting user as actor; never fails the request.
async fn emit(state: &AppState, user: &AuthUser, event_type: &str, payload: serde_json::Value) {
    state
        .plugin_runtime
        .events
        .emit(event_type, payload, EventActor::user(user.username.clone()))
        .await;
}

pub fn public_routes() -> Router<AppState> {
    super::plugin_events::public_routes()
        .merge(super::plugin_modules::public_routes())
        .route("/ui-assets/{token}/{*path}", get(ui_asset))
}

pub fn routes() -> Router<AppState> {
    let upload = Router::new()
        .route("/", post(install))
        .route("/preflight", post(preflight))
        .layer(DefaultBodyLimit::max(MAX_UPLOAD_BYTES));
    Router::new()
        .route("/", get(list_plugins))
        .merge(upload)
        .merge(super::plugin_events::routes())
        .merge(super::plugin_governance::routes())
        .merge(super::plugin_updates::routes())
        .merge(super::plugin_facts::routes())
        .merge(super::plugin_classification::routes())
        .merge(super::plugin_interceptors::routes())
        .merge(super::plugin_modules::routes())
        .route("/ui/slots", get(ui_slots))
        .route("/ui/catalog", get(ui_catalog))
        .route("/ui/sessions", post(ui_session))
        .route(
            "/ui/contributions/{plugin_id}/{contribution_id}",
            get(ui_contribution),
        )
        .route("/trust/keys", get(list_keys).post(add_key))
        .route(
            "/trust/keys/{key_id}",
            get(get_key).patch(update_key).delete(delete_key),
        )
        .route("/trust/keys/{key_id}/revoke", post(revoke_key))
        .route("/{id}", get(get_plugin).delete(uninstall))
        .route("/{id}/enable", post(enable))
        .route("/{id}/disable", post(disable))
        .route("/{id}/verify", post(verify))
        .route(
            "/{id}/capabilities",
            get(get_capabilities).put(approve_capabilities),
        )
        .route("/{id}/config", get(get_config).put(put_config))
        .route("/{id}/config/status", get(get_config_status))
        .route("/{id}/storage", get(get_storage))
        // Plugin API routes (H-7): any other path under /{id}/; the static
        // core routes above always take precedence.
        .merge(super::plugin_routes::routes())
}

/// Error type of this module: service errors keep their machine-readable code.
pub(super) enum ApiError {
    Plugin(PluginError),
    App(AppError),
}

impl From<PluginError> for ApiError {
    fn from(e: PluginError) -> Self {
        ApiError::Plugin(e)
    }
}

impl From<AppError> for ApiError {
    fn from(e: AppError) -> Self {
        ApiError::App(e)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let e = match self {
            ApiError::App(e) => return e.into_response(),
            ApiError::Plugin(e) => e,
        };
        let (status, kind, code, details) = match &e {
            PluginError::BadRequest(_) => (StatusCode::BAD_REQUEST, "bad_request", None, None),
            PluginError::NotFound(_) => (StatusCode::NOT_FOUND, "not_found", None, None),
            PluginError::Forbidden(_) => (StatusCode::FORBIDDEN, "forbidden", None, None),
            PluginError::Conflict { code, .. } => {
                (StatusCode::CONFLICT, "conflict", Some(*code), None)
            }
            PluginError::Unprocessable { code, details, .. } => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "validation_error",
                Some(*code),
                details.clone(),
            ),
            PluginError::Internal(inner) => {
                tracing::error!("plugin error: {:#}", inner);
                return AppError::internal("Plugin operation failed").into_response();
            }
        };
        let mut body = ErrorResponse::new(kind, e.to_string());
        if let Some(c) = code {
            body = body.with_code(c);
        }
        if let Some(d) = details {
            body = body.with_details(d);
        }
        (status, Json(body)).into_response()
    }
}

pub(super) type ApiResult<T> = Result<T, ApiError>;

pub(super) async fn allowed(
    state: &AppState,
    user: &AuthUser,
    resource: Resource,
    action: Action,
) -> Result<bool, AppError> {
    state
        .rbac_db
        .check_permission(&user.id, resource, action, None, None)
        .await
        .map(|c| c.allowed)
        .map_err(|e| AppError::internal(format!("Permission check failed: {}", e)))
}

pub(super) async fn require(
    state: &AppState,
    user: &AuthUser,
    resource: Resource,
    action: Action,
) -> Result<(), AppError> {
    if allowed(state, user, resource, action).await? {
        Ok(())
    } else {
        Err(AppError::forbidden(format!(
            "Requires {}:{}",
            resource.as_str(),
            action.as_str()
        )))
    }
}

/// Step-up: the acting user proves they are still present by their password.
/// Accounts without a usable local password (SSO) cannot change trust until
/// the authentication pipeline offers another factor.
pub(super) async fn reauthenticate(
    state: &AppState,
    user: &AuthUser,
    password: &str,
) -> Result<(), AppError> {
    let hash: Option<String> = sqlx::query_scalar("SELECT password_hash FROM users WHERE id = ?")
        .bind(user.id.to_string())
        .fetch_optional(&state.db)
        .await
        .map_err(|e| AppError::database(e.to_string()))?;
    let ok = hash
        .map(|h| AuthService::verify_password(password, &h).unwrap_or(false))
        .unwrap_or(false);
    if ok {
        Ok(())
    } else {
        Err(AppError::forbidden(
            "Re-authentication failed: the password is incorrect or this account has no local password",
        ))
    }
}

// ============================================================================
// Plugins
// ============================================================================

async fn list_plugins(
    State(state): State<AppState>,
    user: AuthUser,
) -> ApiResult<Json<Vec<PluginSummary>>> {
    require(&state, &user, Resource::Plugins, Action::Read).await?;
    Ok(Json(state.plugin_manager.list().await?))
}

async fn get_plugin(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<PluginDetail>> {
    require(&state, &user, Resource::Plugins, Action::Read).await?;
    Ok(Json(state.plugin_manager.get(&id).await?))
}

async fn preflight(
    State(state): State<AppState>,
    user: AuthUser,
    body: Bytes,
) -> ApiResult<Json<PreflightResult>> {
    require(&state, &user, Resource::Plugins, Action::Admin).await?;
    Ok(Json(state.plugin_manager.preflight(&body).await?))
}

fn header(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string())
}

#[derive(serde::Deserialize, Default)]
struct InstallQuery {
    /// For a newer version of an installed plugin: store it without
    /// activating it (applied later by hand, in a batch or in the window).
    #[serde(default)]
    stage: bool,
}

async fn install(
    State(state): State<AppState>,
    user: AuthUser,
    headers: HeaderMap,
    Query(q): Query<InstallQuery>,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<PluginDetail>)> {
    require(&state, &user, Resource::Plugins, Action::Admin).await?;

    // Trusting a signer while installing needs the separate trust permission
    // and a fresh proof of presence.
    let trust = match header(&headers, "x-trust-key-confirm") {
        Some(prefix) => {
            require(&state, &user, Resource::PluginTrust, Action::Admin).await?;
            let password = header(&headers, "x-reauth-password").ok_or_else(|| {
                AppError::forbidden("Re-authentication is required to trust a key")
            })?;
            reauthenticate(&state, &user, &password).await?;
            Some(TrustRequest {
                confirm_prefix: prefix,
                label: header(&headers, "x-trust-key-label"),
            })
        }
        None => None,
    };

    let out = state
        .plugin_manager
        .install_with(
            &body,
            &user.username,
            trust,
            InstallOptions { stage: q.stage },
        )
        .await?;
    let id = out.detail.summary.id.clone();
    let active = out.detail.summary.active_version.clone();
    // A staged or pending upgrade leaves the previous version running.
    let version = out.version.clone();
    if let Some(key_id) = &out.trusted_key_id {
        emit(
            &state,
            &user,
            "plugin.trust.key_added",
            json!({"key_id": key_id, "during_install_of": id}),
        )
        .await;
        state
            .plugin_manager
            .audit(
                user.organization_id,
                Some(user.id),
                AUDIT_TRUST,
                "plugin.trust.key_added",
                key_id,
                json!({"actor": user.username, "during_install_of": id}),
            )
            .await;
    }
    let action = match (&out.upgraded_from, out.staged, out.pending_approval) {
        (None, _, _) => "plugin.installed",
        (Some(_), true, _) => "plugin.update_staged",
        (Some(_), false, true) => "plugin.update_pending",
        (Some(_), false, false) => "plugin.upgraded",
    };
    state
        .plugin_manager
        .audit(
            user.organization_id,
            Some(user.id),
            AUDIT_PLUGINS,
            action,
            &id,
            json!({
                "actor": user.username,
                "version": version,
                "active_version": active,
                "upgraded_from": out.upgraded_from,
                "signer_key_id": out.detail.summary.signer_key_id,
                "trigger": "install",
            }),
        )
        .await;
    emit(
        &state,
        &user,
        action,
        json!({"plugin_id": id, "version": version, "active_version": active,
               "upgraded_from": out.upgraded_from, "trigger": "install"}),
    )
    .await;
    Ok((StatusCode::CREATED, Json(out.detail)))
}

async fn lifecycle(
    state: &AppState,
    user: &AuthUser,
    id: &str,
    action: &str,
    detail: Result<PluginDetail, PluginError>,
) -> ApiResult<Json<PluginDetail>> {
    let outcome = detail.as_ref().map(|_| "ok").unwrap_or("rejected");
    state
        .plugin_manager
        .audit(
            user.organization_id,
            Some(user.id),
            AUDIT_PLUGINS,
            action,
            id,
            json!({"actor": user.username, "outcome": outcome, "error": detail.as_ref().err().map(|e| e.to_string())}),
        )
        .await;
    let detail = detail?;
    if matches!(action, "plugin.enabled" | "plugin.disabled") {
        emit(
            state,
            user,
            action,
            json!({"plugin_id": id, "version": detail.summary.active_version}),
        )
        .await;
    }
    Ok(Json(detail))
}

async fn enable(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<PluginDetail>> {
    require(&state, &user, Resource::Plugins, Action::Admin).await?;
    let r = state.plugin_manager.enable(&id).await;
    lifecycle(&state, &user, &id, "plugin.enabled", r).await
}

/// OQ-23: after a plugin is disabled or uninstalled, its factors no longer
/// count. The users it left without a usable second factor are audited and
/// returned as a warning; the action is never blocked.
async fn factor_warnings(state: &AppState, user: &AuthUser, id: &str) -> Vec<serde_json::Value> {
    const NAMES: usize = 20;
    const AUDITED_IDS: usize = 100;
    let stranded = match AuthPipeline::new(&state.db, &state.config)
        .users_without_usable_factor(id)
        .await
    {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!(
                "could not check the users of plugin '{}' factors: {}",
                id,
                e
            );
            return Vec::new();
        }
    };
    if stranded.is_empty() {
        return Vec::new();
    }
    let n = stranded.len();
    let names: Vec<&str> = stranded
        .iter()
        .take(NAMES)
        .map(|u| u.username.as_str())
        .collect();
    state
        .plugin_manager
        .audit(
            user.organization_id,
            Some(user.id),
            AUDIT_PLUGINS,
            "plugin.users_without_usable_factor",
            id,
            json!({
                "actor": user.username,
                "count": n,
                "user_ids": stranded.iter().take(AUDITED_IDS).map(|u| u.id).collect::<Vec<_>>(),
                "alert": true,
            }),
        )
        .await;
    let more = if n > NAMES { ", ..." } else { "" };
    let message = if n == 1 {
        format!(
            "1 user has no usable second factor left: {}",
            names.join(", ")
        )
    } else {
        format!(
            "{n} users have no usable second factor left: {}{more}",
            names.join(", ")
        )
    };
    vec![json!({
        "code": "users_without_usable_factor",
        "message": message,
        "count": n,
        "users": names,
    })]
}

async fn disable(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    require(&state, &user, Resource::Plugins, Action::Admin).await?;
    let r = state.plugin_manager.disable(&id).await;
    let Json(detail) = lifecycle(&state, &user, &id, "plugin.disabled", r).await?;
    let warnings = factor_warnings(&state, &user, &id).await;
    let mut body = serde_json::to_value(detail)
        .map_err(|e| AppError::internal(format!("Failed to encode the plugin: {e}")))?;
    if !warnings.is_empty() {
        body["warnings"] = json!(warnings);
    }
    Ok(Json(body))
}

async fn verify(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<PluginDetail>> {
    require(&state, &user, Resource::Plugins, Action::Admin).await?;
    let r = state.plugin_manager.verify(&id).await;
    lifecycle(&state, &user, &id, "plugin.verified", r).await
}

async fn uninstall(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    Query(q): Query<UninstallQuery>,
) -> ApiResult<Response> {
    require(&state, &user, Resource::Plugins, Action::Admin).await?;
    state.plugin_manager.uninstall(&id, q.purge).await?;
    state
        .plugin_manager
        .audit(
            user.organization_id,
            Some(user.id),
            AUDIT_PLUGINS,
            "plugin.uninstalled",
            &id,
            json!({"actor": user.username, "purge": q.purge}),
        )
        .await;
    // OQ-23: 204 as before, or 200 with the warning when users were left
    // without a usable second factor.
    let warnings = factor_warnings(&state, &user, &id).await;
    if warnings.is_empty() {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    Ok(Json(json!({"uninstalled": id, "warnings": warnings})).into_response())
}

// ============================================================================
// Trusted keys
// ============================================================================

async fn list_keys(
    State(state): State<AppState>,
    user: AuthUser,
) -> ApiResult<Json<Vec<TrustedKeyView>>> {
    require(&state, &user, Resource::Plugins, Action::Read).await?;
    Ok(Json(state.plugin_manager.list_keys().await?))
}

async fn get_key(
    State(state): State<AppState>,
    user: AuthUser,
    Path(key_id): Path<String>,
) -> ApiResult<Json<TrustedKeyView>> {
    require(&state, &user, Resource::Plugins, Action::Read).await?;
    Ok(Json(state.plugin_manager.get_key(&key_id).await?))
}

async fn add_key(
    State(state): State<AppState>,
    user: AuthUser,
    Json(req): Json<AddTrustedKeyRequest>,
) -> ApiResult<(StatusCode, Json<TrustedKeyView>)> {
    require(&state, &user, Resource::PluginTrust, Action::Admin).await?;
    reauthenticate(&state, &user, &req.password).await?;
    let key = state.plugin_manager.add_key(&req, &user.username).await?;
    state
        .plugin_manager
        .audit(
            user.organization_id,
            Some(user.id),
            AUDIT_TRUST,
            "plugin.trust.key_added",
            &key.key_id,
            json!({"actor": user.username, "label": key.label, "expires_at": key.expires_at,
                   "allowed_plugin_ids": key.allowed_plugin_ids}),
        )
        .await;
    emit(
        &state,
        &user,
        "plugin.trust.key_added",
        json!({"key_id": key.key_id, "label": key.label}),
    )
    .await;
    Ok((StatusCode::CREATED, Json(key)))
}

async fn update_key(
    State(state): State<AppState>,
    user: AuthUser,
    Path(key_id): Path<String>,
    Json(req): Json<UpdateTrustedKeyRequest>,
) -> ApiResult<Json<TrustedKeyView>> {
    require(&state, &user, Resource::PluginTrust, Action::Admin).await?;
    let key = state.plugin_manager.update_key(&key_id, &req).await?;
    state
        .plugin_manager
        .audit(
            user.organization_id,
            Some(user.id),
            AUDIT_TRUST,
            "plugin.trust.key_updated",
            &key_id,
            json!({"actor": user.username, "label": key.label, "expires_at": key.expires_at,
                   "allowed_plugin_ids": key.allowed_plugin_ids}),
        )
        .await;
    Ok(Json(key))
}

async fn revoke_key(
    State(state): State<AppState>,
    user: AuthUser,
    Path(key_id): Path<String>,
    Json(req): Json<RevokeTrustedKeyRequest>,
) -> ApiResult<Json<TrustedKeyView>> {
    require(&state, &user, Resource::PluginTrust, Action::Admin).await?;
    reauthenticate(&state, &user, &req.password).await?;
    let (key, affected) = state
        .plugin_manager
        .revoke_key(&key_id, &req.reason)
        .await?;
    state
        .plugin_manager
        .audit(
            user.organization_id,
            Some(user.id),
            AUDIT_TRUST,
            "plugin.trust.key_revoked",
            &key_id,
            json!({"actor": user.username, "reason": req.reason, "affected_plugins": affected}),
        )
        .await;
    emit(
        &state,
        &user,
        "plugin.trust.key_revoked",
        json!({"key_id": key_id, "affected_plugins": affected}),
    )
    .await;
    Ok(Json(key))
}

async fn delete_key(
    State(state): State<AppState>,
    user: AuthUser,
    Path(key_id): Path<String>,
) -> ApiResult<StatusCode> {
    require(&state, &user, Resource::PluginTrust, Action::Admin).await?;
    state.plugin_manager.delete_key(&key_id).await?;
    state
        .plugin_manager
        .audit(
            user.organization_id,
            Some(user.id),
            AUDIT_TRUST,
            "plugin.trust.key_removed",
            &key_id,
            json!({"actor": user.username}),
        )
        .await;
    Ok(StatusCode::NO_CONTENT)
}

// ============================================================================
// UI registry
// ============================================================================

/// Evaluates every permission the registry is gated on, once per request.
/// A contribution without `requires` is visible to any signed-in user. One
/// that names a plugin-owned permission is visible to plugin administrators
/// only, until plugin permissions can be assigned to roles (M20).
pub(super) async fn visibility(
    state: &AppState,
    user: &AuthUser,
    needed: Vec<Requires>,
) -> Result<HashMap<(String, String), bool>, AppError> {
    let plugin_admin = allowed(state, user, Resource::Plugins, Action::Admin).await?;
    let mut out = HashMap::new();
    for r in needed {
        let ok = match (
            Resource::from_name(&r.resource),
            Action::from_name(&r.action),
        ) {
            (Some(res), Some(act)) => allowed(state, user, res, act).await?,
            _ => plugin_admin,
        };
        out.insert((r.resource, r.action), ok);
    }
    Ok(out)
}

pub(super) fn check<'a>(
    map: &'a HashMap<(String, String), bool>,
) -> impl Fn(&Option<Requires>) -> bool + 'a {
    move |r| match r {
        None => true,
        Some(r) => map
            .get(&(r.resource.clone(), r.action.clone()))
            .copied()
            .unwrap_or(false),
    }
}

async fn ui_slots(State(state): State<AppState>, user: AuthUser) -> ApiResult<Json<UiSlots>> {
    let registry = state.plugin_manager.registry();
    let vis = visibility(&state, &user, registry.required_permissions()).await?;
    let allow = check(&vis);
    let ui = registry.to_ui(&allow);
    Ok(Json(ui))
}

async fn ui_contribution(
    State(state): State<AppState>,
    user: AuthUser,
    Path((plugin_id, contribution_id)): Path<(String, String)>,
) -> ApiResult<Json<UiContributionDetail>> {
    let registry = state.plugin_manager.registry();
    let vis = visibility(&state, &user, registry.required_permissions()).await?;
    let allow = check(&vis);
    let mut found = registry
        .find(&plugin_id, &contribution_id, &allow)
        .ok_or_else(|| AppError::not_found("Contribution not found"))?;
    // The same check the route itself applies, so the UI offers only what
    // the caller may do (H-6).
    for r in &mut found.routes {
        r.allowed =
            super::plugin_routes::route_permitted(&state, &user, &plugin_id, r.requires.as_ref())
                .await;
    }
    Ok(Json(found))
}

async fn ui_catalog() -> Json<slots::SlotCatalog> {
    Json(slots::catalog())
}

#[derive(serde::Deserialize)]
struct UiSessionRequest {
    plugin_id: String,
    contribution_id: String,
}

#[derive(serde::Serialize)]
struct UiSessionResponse {
    /// Where the sandboxed iframe loads from; relative to the host origin.
    url: String,
    expires_in_secs: u64,
    /// Host API areas the page may read through the SDK proxy (approved
    /// capabilities only; the user's own RBAC still applies to every call).
    api_scopes: Vec<String>,
}

/// Capabilities that open a read-only area of the host API to a plugin page.
const API_SCOPE_CAPABILITIES: &[&str] = &[
    "nodes:read",
    "facts:read",
    "reports:read",
    "groups:read",
    "users:read",
];

fn egress_hosts(caps: &[Capability]) -> Vec<String> {
    caps.iter()
        .filter(|c| c.name == "http:egress")
        .filter_map(|c| c.scope.as_ref()?.get("hosts")?.as_array().cloned())
        .flatten()
        .filter_map(|h| h.as_str().map(str::to_string))
        .collect()
}

async fn ui_session(
    State(state): State<AppState>,
    user: AuthUser,
    Json(req): Json<UiSessionRequest>,
) -> ApiResult<Json<UiSessionResponse>> {
    let registry = state.plugin_manager.registry();
    let vis = visibility(&state, &user, registry.required_permissions()).await?;
    let allow = check(&vis);
    let target = registry
        .find_iframe(&req.plugin_id, &req.contribution_id, &allow)
        .ok_or_else(|| AppError::not_found("Contribution not found"))?;
    let caps = state
        .plugin_manager
        .effective_capabilities(&req.plugin_id)
        .await;
    let api_scopes = API_SCOPE_CAPABILITIES
        .iter()
        .filter(|n| caps.iter().any(|c| c.name == **n))
        .map(|n| n.to_string())
        .collect();
    let token = state.plugin_manager.ui_sessions().issue(
        &target.plugin_id,
        &target.version,
        &req.contribution_id,
        &user.username,
    );
    Ok(Json(UiSessionResponse {
        url: format!("/api/v1/plugins/ui-assets/{}/{}", token, target.src),
        expires_in_secs: ui_assets::SESSION_TTL.as_secs(),
        api_scopes,
    }))
}

/// Serves one file of a plugin's web bundle. Authorised by the path token
/// alone (a frame cannot send an Authorization header), so it answers 404 for
/// anything unknown and never leaks why.
async fn ui_asset(
    State(state): State<AppState>,
    Path((token, path)): Path<(String, String)>,
) -> Response {
    let not_found = || StatusCode::NOT_FOUND.into_response();
    let Some(session) = state
        .plugin_manager
        .ui_sessions()
        .lookup(&token)
        .filter(|s| s.kind == ui_assets::UiSessionKind::Frame)
    else {
        return not_found();
    };
    let Some(path) = ui_assets::clean_path(&path) else {
        return not_found();
    };
    let Some(ctype) = ui_assets::content_type(&path) else {
        return not_found();
    };
    let registry = state.plugin_manager.registry();
    let Some(bytes) = registry.bundle_file(&session.plugin_id, &session.version, &path) else {
        return not_found();
    };
    let caps = state
        .plugin_manager
        .effective_capabilities(&session.plugin_id)
        .await;
    let csp = ui_assets::content_security_policy(&egress_hosts(&caps));
    let mut headers = HeaderMap::new();
    let mut put = |k: &'static str, v: &str| {
        if let Ok(v) = v.parse() {
            headers.insert(k, v);
        }
    };
    put("content-type", ctype);
    put("content-security-policy", &csp);
    put("x-content-type-options", "nosniff");
    put("referrer-policy", "no-referrer");
    put("cache-control", "private, no-store");
    // The frame has an opaque origin: module scripts and fonts need CORS.
    put("access-control-allow-origin", "*");
    put("cross-origin-resource-policy", "cross-origin");
    (StatusCode::OK, headers, bytes.as_ref().clone()).into_response()
}

#[derive(serde::Deserialize, Default)]
struct UninstallQuery {
    /// Also delete the plugin's kv entries and private database.
    #[serde(default)]
    purge: bool,
}

async fn get_capabilities(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Vec<CapabilityApproval>>> {
    require(&state, &user, Resource::Plugins, Action::Read).await?;
    Ok(Json(state.plugin_manager.get(&id).await?.approvals))
}

async fn approve_capabilities(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    Json(req): Json<ApproveCapabilitiesRequest>,
) -> ApiResult<Json<PluginDetail>> {
    require(&state, &user, Resource::Plugins, Action::Admin).await?;
    let r = state
        .plugin_manager
        .approve_capabilities(&id, &req, &user.username)
        .await;
    if r.is_ok() {
        emit(
            &state,
            &user,
            "plugin.capabilities_approved",
            json!({"plugin": id, "capabilities": req.capabilities}),
        )
        .await;
    }
    Ok(Json(r?))
}

const MAX_CONFIG_BYTES: usize = 64 * 1024;

async fn get_config(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    require(&state, &user, Resource::Plugins, Action::Admin).await?;
    state.plugin_manager.get(&id).await?;
    let cfg = crate::db::PluginRepository::new(state.plugin_manager.pool())
        .get_config(&id)
        .await
        .map_err(PluginError::Internal)?;
    Ok(Json(serde_json::Value::Object(cfg)))
}

async fn get_config_status(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    require(&state, &user, Resource::Plugins, Action::Admin).await?;
    Ok(Json(state.plugin_manager.config_status(&id).await?))
}

async fn put_config(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    Json(values): Json<serde_json::Map<String, serde_json::Value>>,
) -> ApiResult<Json<serde_json::Value>> {
    require(&state, &user, Resource::Plugins, Action::Admin).await?;
    state.plugin_manager.get(&id).await?;
    let size = serde_json::to_vec(&values)
        .map(|v| v.len())
        .unwrap_or(usize::MAX);
    if size > MAX_CONFIG_BYTES || values.keys().any(|k| k.is_empty() || k.len() > 128) {
        return Err(PluginError::BadRequest(
            "Settings are limited to 64 KB and keys of 1 to 128 characters".into(),
        )
        .into());
    }
    let schema = state.plugin_manager.config_schema_of(&id).await;
    if let Some(schema) = schema {
        let errors = crate::services::plugins::config_schema::validate_config(&schema, &values);
        if !errors.is_empty() {
            return Err(PluginError::Unprocessable {
                code: "config_invalid",
                message: format!("The settings are not valid: {}", errors.join("; ")),
                details: Some(json!(errors)),
            }
            .into());
        }
    }
    crate::db::PluginRepository::new(state.plugin_manager.pool())
        .replace_config(&id, &values, &user.username)
        .await
        .map_err(PluginError::Internal)?;
    if let Err(e) = state.plugin_runtime.jobs.refresh_schedules(&id).await {
        tracing::warn!("job schedules of {} could not be refreshed: {}", id, e);
    }
    state
        .plugin_manager
        .audit(
            user.organization_id,
            Some(user.id),
            AUDIT_PLUGINS,
            "plugin.config_changed",
            &id,
            json!({"actor": user.username, "keys": values.keys().collect::<Vec<_>>()}),
        )
        .await;
    Ok(Json(serde_json::Value::Object(values)))
}

async fn get_storage(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    require(&state, &user, Resource::Plugins, Action::Read).await?;
    let detail = state.plugin_manager.get(&id).await?;
    let Some(storage) = state.plugin_manager.storage() else {
        return Ok(Json(json!({"available": false})));
    };
    let (keys, bytes) = storage
        .kv_usage(&id)
        .await
        .map_err(|e| PluginError::Internal(anyhow::anyhow!(e.to_string())))?;
    let schema = storage
        .schema_version(&id)
        .await
        .map_err(|e| PluginError::Internal(anyhow::anyhow!(e.to_string())))?;
    let _ = detail;
    Ok(Json(json!({
        "available": true,
        "kv_keys": keys,
        "kv_bytes": bytes,
        "schema_version": schema,
    })))
}
