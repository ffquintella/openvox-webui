//! Node-related API endpoints
//!
//! Provides endpoints for querying and managing nodes from PuppetDB.

use axum::{
    extract::{Path, Query, State},
    http::{header::HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use tracing::{debug, warn};

use crate::{
    db::{repository::GroupRepository, InventoryRepository},
    middleware::{AuthUser, OptionalClientCert},
    models::{
        default_organization_uuid, Action, ClassificationResult, Fact, InventoryPayload,
        InventorySnapshotSummary, MergedFact, Node, NodeInventory, NodePendingUpdateJob, Report,
        Resource as RbacResource, SubmitUpdateJobResultRequest, UpdateJob,
    },
    services::{
        plugins::facts::{agent_names_of, collides},
        puppetdb::{NodeCategory, NodeStats, QueryBuilder, QueryParams, Resource},
        update_audit,
    },
    utils::error::{AppError, AppResult},
    AppState,
};

const POST_INGEST_CATALOG_REFRESH_DEBOUNCE_SECS: i64 = 120;

/// `classification.freeze_on_provider_failure` (M25).
fn freeze_on_provider_failure(state: &AppState) -> bool {
    state
        .config
        .classification
        .as_ref()
        .is_some_and(|c| c.freeze_on_provider_failure)
}

/// Create routes for node endpoints (protected, requires JWT auth)
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/", get(list_nodes))
        .route("/stats", get(get_node_stats))
        .route("/by-category", get(list_nodes_by_category))
        .route("/{certname}", get(get_node).delete(delete_node))
        .route("/{certname}/facts", get(get_node_facts))
        .route("/{certname}/reports", get(get_node_reports))
        .route("/{certname}/resources", get(get_node_resources))
        .route("/{certname}/catalog", get(get_node_catalog))
        .route("/{certname}/classification", get(get_node_classification))
        .route("/{certname}/inventory", get(get_node_inventory))
        .route(
            "/{certname}/inventory/history",
            get(get_node_inventory_history),
        )
}

/// Public routes for node endpoints (no JWT required, uses client cert auth)
/// These endpoints are used by Puppet agents to fetch their own classification
pub fn public_routes() -> Router<AppState> {
    Router::new()
        // Use /classify path to avoid conflict with protected /classification endpoint
        .route("/{certname}/classify", get(get_node_classification_public))
        .route("/{certname}/inventory", post(ingest_node_inventory))
        .route("/{certname}/update-jobs", get(get_pending_node_update_jobs))
        .route(
            "/{certname}/update-jobs/{job_id}/targets/{target_id}/results",
            post(submit_node_update_job_result),
        )
        // Environment-only endpoint (unauthenticated) - used early in Puppet agent run
        .route("/{certname}/environment", get(get_node_environment_public))
}

#[derive(Debug, Deserialize)]
pub struct InventoryHistoryQuery {
    pub limit: Option<usize>,
}

/// Query parameters for listing nodes
#[derive(Debug, Deserialize)]
pub struct NodesQuery {
    /// Filter by environment
    pub environment: Option<String>,
    /// Filter by status (changed, unchanged, failed, unreported)
    pub status: Option<String>,
    /// Search by certname pattern (regex)
    pub search: Option<String>,
    /// Maximum number of results
    pub limit: Option<u32>,
    /// Number of results to skip
    pub offset: Option<u32>,
    /// Field to order by
    pub order_by: Option<String>,
    /// Order direction (asc/desc)
    pub order_dir: Option<String>,
}

// For compatibility with existing tests, return a plain array.

/// List all nodes
///
/// GET /api/v1/nodes
///
/// Query parameters:
/// - `environment`: Filter by environment
/// - `status`: Filter by status (changed, unchanged, failed, unreported)
/// - `search`: Search by certname pattern (regex)
/// - `limit`: Maximum number of results (defaults to `pagination.default_limit`,
///   clamped to `pagination.max_limit`)
/// - `offset`: Number of results to skip
/// - `order_by`: Field to order by (default: certname)
/// - `order_dir`: Order direction (asc/desc, default: asc)
///
/// The total number of matching nodes (independent of pagination) is returned
/// in the `X-Total-Count` response header so the UI can render correct counts
/// and page controls without fetching the whole fleet.
async fn list_nodes(
    State(state): State<AppState>,
    Query(query): Query<NodesQuery>,
) -> AppResult<(HeaderMap, Json<Vec<Node>>)> {
    // If PuppetDB is not configured, return empty list (stub behavior expected by tests)
    let Some(puppetdb) = state.puppetdb.as_ref() else {
        return Ok((HeaderMap::new(), Json(vec![])));
    };

    // Build query
    let mut qb = QueryBuilder::new();

    if let Some(ref env) = query.environment {
        qb = qb.equals("catalog_environment", env);
    }

    if let Some(ref status) = query.status {
        qb = qb.equals("latest_report_status", status);
    }

    if let Some(ref search) = query.search {
        qb = qb.matches("certname", search);
    }

    // Build pagination params. The limit defaults to the configured page size
    // and is clamped to the configured maximum to keep responses bounded.
    let limit = state.config.pagination.resolve_limit(query.limit);
    let mut params = QueryParams::new().limit(limit);
    if let Some(offset) = query.offset {
        params = params.offset(offset);
    }

    // Add ordering
    let order_field = query.order_by.as_deref().unwrap_or("certname");
    let ascending = query.order_dir.as_deref() != Some("desc");
    params = params.order_by(order_field, ascending).include_total();

    // Execute query
    let result = puppetdb
        .query_nodes_paginated(&qb, params)
        .await
        .map_err(|e| AppError::Internal(format!("Failed to query nodes: {}", e)))?;

    let mut headers = HeaderMap::new();
    if let Some(total) = result.total {
        if let Ok(value) = total.to_string().parse() {
            headers.insert("X-Total-Count", value);
        }
    }

    Ok((headers, Json(result.data)))
}

/// Get aggregate node statistics
///
/// GET /api/v1/nodes/stats
///
/// Returns fleet-wide counts (total, by status, by environment) computed by
/// PuppetDB aggregate queries. This lets dashboards show accurate counts
/// without fetching every node record.
async fn get_node_stats(State(state): State<AppState>) -> AppResult<Json<NodeStats>> {
    let Some(puppetdb) = state.puppetdb.as_ref() else {
        return Ok(Json(NodeStats::default()));
    };

    let stats = puppetdb
        .get_node_stats()
        .await
        .map_err(|e| AppError::Internal(format!("Failed to query node stats: {}", e)))?;

    Ok(Json(stats))
}

/// Query parameters for the dashboard drill-down list
#[derive(Debug, Deserialize)]
pub struct NodesByCategoryQuery {
    /// One of `healthy`, `failed`, `warning`, `unreported`
    pub category: String,
    pub limit: Option<u32>,
    pub offset: Option<u32>,
}

/// A resource failure from a node's latest report
#[derive(Debug, Serialize)]
pub struct NodeFailureDetail {
    pub resource: String,
    pub property: Option<String>,
    pub message: Option<String>,
    pub file: Option<String>,
    pub line: Option<u32>,
}

/// A node in a dashboard drill-down list, with the reason for its state
#[derive(Debug, Serialize)]
pub struct CategorizedNode {
    pub certname: String,
    pub environment: Option<String>,
    pub latest_report_status: Option<String>,
    pub report_timestamp: Option<chrono::DateTime<chrono::Utc>>,
    pub health: crate::models::NodeHealth,
    /// Human-readable explanation of why the node is in this state
    pub reason: String,
    /// Failing resources from the latest report (failed/critical nodes only)
    pub failures: Vec<NodeFailureDetail>,
}

#[derive(Debug, Serialize)]
pub struct NodesByCategoryResponse {
    pub category: String,
    pub total: u64,
    pub nodes: Vec<CategorizedNode>,
}

const MAX_FAILURES_PER_NODE: usize = 5;
const FAILURE_EVENTS_FETCH_LIMIT: u32 = 5000;

/// List the nodes behind a dashboard stat card, with the reason for each
///
/// GET /api/v1/nodes/by-category?category=healthy|failed|warning|unreported
async fn list_nodes_by_category(
    State(state): State<AppState>,
    Query(query): Query<NodesByCategoryQuery>,
) -> AppResult<Json<NodesByCategoryResponse>> {
    let category = NodeCategory::parse(&query.category).ok_or_else(|| {
        AppError::BadRequest(format!(
            "Invalid category '{}': expected healthy, failed, warning or unreported",
            query.category
        ))
    })?;

    let Some(puppetdb) = state.puppetdb.as_ref() else {
        return Ok(Json(NodesByCategoryResponse {
            category: query.category,
            total: 0,
            nodes: vec![],
        }));
    };

    let limit = state.config.pagination.resolve_limit(query.limit);
    let mut params = QueryParams::new()
        .limit(limit)
        .order_by("certname", true)
        .include_total();
    if let Some(offset) = query.offset {
        params = params.offset(offset);
    }

    let result = puppetdb
        .query_nodes_by_category(category, params)
        .await
        .map_err(|e| AppError::Internal(format!("Failed to query nodes: {}", e)))?;

    let mut failures = if matches!(category, NodeCategory::Failed | NodeCategory::Warning) {
        puppetdb
            .get_latest_failure_events(FAILURE_EVENTS_FETCH_LIMIT)
            .await
            .unwrap_or_else(|e| {
                warn!("Failed to fetch failure events: {}", e);
                Default::default()
            })
    } else {
        Default::default()
    };

    let now = chrono::Utc::now();
    let nodes: Vec<CategorizedNode> = result
        .data
        .into_iter()
        .map(|node| {
            let (health, reason) = node.health_with_reason(now);
            let details = failures
                .remove(&node.certname)
                .unwrap_or_default()
                .into_iter()
                .take(MAX_FAILURES_PER_NODE)
                .map(|e| NodeFailureDetail {
                    resource: format!("{}[{}]", e.resource_type, e.resource_title),
                    property: e.property,
                    message: e.message,
                    file: e.file,
                    line: e.line,
                })
                .collect();
            CategorizedNode {
                environment: node
                    .catalog_environment
                    .clone()
                    .or_else(|| node.report_environment.clone()),
                latest_report_status: node.latest_report_status.clone(),
                report_timestamp: node.report_timestamp,
                certname: node.certname,
                health,
                reason,
                failures: details,
            }
        })
        .collect();

    Ok(Json(NodesByCategoryResponse {
        category: query.category,
        total: result.total.unwrap_or(nodes.len() as u64),
        nodes,
    }))
}

/// Get a specific node by certname
///
/// GET /api/v1/nodes/:certname
async fn get_node(
    State(state): State<AppState>,
    Path(certname): Path<String>,
) -> AppResult<Json<Node>> {
    let puppetdb = state
        .puppetdb
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable("PuppetDB is not configured".to_string()))?;

    let node = puppetdb
        .get_node(&certname)
        .await
        .map_err(|e| AppError::Internal(format!("Failed to fetch node: {}", e)))?
        .ok_or_else(|| AppError::NotFound(format!("Node '{}' not found", certname)))?;

    Ok(Json(node))
}

/// Query parameters for node facts
#[derive(Debug, Deserialize)]
pub struct NodeFactsQuery {
    /// Filter by fact name
    pub name: Option<String>,
}

/// Get facts for a specific node
///
/// GET /api/v1/nodes/:certname/facts
///
/// Query parameters:
/// - `name`: Filter by fact name
///
/// The facts of enabled plugin providers the user may see are appended with
/// `source`, `computed_at` and `stale` (M25); a pull provider that fails or is
/// slow only leaves its facts out or stale. An agent fact always wins.
async fn get_node_facts(
    State(state): State<AppState>,
    user: AuthUser,
    Path(certname): Path<String>,
    Query(query): Query<NodeFactsQuery>,
) -> AppResult<Json<Vec<MergedFact>>> {
    let puppetdb = state
        .puppetdb
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable("PuppetDB is not configured".to_string()))?;

    // First verify the node exists
    let node_exists = puppetdb
        .get_node(&certname)
        .await
        .map_err(|e| AppError::Internal(format!("Failed to check node: {}", e)))?
        .is_some();

    if !node_exists {
        return Err(AppError::NotFound(format!("Node '{}' not found", certname)));
    }

    let facts = if let Some(ref name) = query.name {
        // Get specific fact
        match puppetdb.get_node_fact(&certname, name).await {
            Ok(Some(fact)) => vec![fact],
            Ok(None) => vec![],
            Err(e) => return Err(AppError::Internal(format!("Failed to fetch fact: {}", e))),
        }
    } else {
        // Get all facts
        puppetdb
            .get_node_facts(&certname)
            .await
            .map_err(|e| AppError::Internal(format!("Failed to fetch facts: {}", e)))?
    };

    let found = !facts.is_empty();
    let agent = agent_names_of(facts.iter().map(|f| f.name.as_str()));
    let mut merged: Vec<MergedFact> = facts.into_iter().map(MergedFact::from).collect();
    let wants_plugins = match query.name.as_deref() {
        Some(name) => {
            !found
                && state
                    .plugin_manager
                    .declared_plugin_facts()
                    .iter()
                    .any(|(_, n, _)| n == name)
        }
        None => true,
    };
    if wants_plugins {
        let plugin = state
            .plugin_manager
            .node_plugin_facts(&certname, true)
            .await
            .into_iter()
            .filter(|f| query.name.as_deref().is_none_or(|n| n == f.name))
            .filter(|f| !collides(&f.name, &agent))
            .collect();
        let plugin = super::facts::filter_visible(&state, &user, plugin).await?;
        merged.extend(plugin.iter().map(|f| f.to_merged()));
    }

    Ok(Json(merged))
}

/// Query parameters for node reports
#[derive(Debug, Deserialize)]
pub struct NodeReportsQuery {
    /// Filter by status
    pub status: Option<String>,
    /// Maximum number of results
    pub limit: Option<u32>,
}

/// Get reports for a specific node
///
/// GET /api/v1/nodes/:certname/reports
///
/// Query parameters:
/// - `status`: Filter by status (changed, unchanged, failed)
/// - `limit`: Maximum number of results (default: 10)
async fn get_node_reports(
    State(state): State<AppState>,
    Path(certname): Path<String>,
    Query(query): Query<NodeReportsQuery>,
) -> AppResult<Json<Vec<Report>>> {
    let puppetdb = state
        .puppetdb
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable("PuppetDB is not configured".to_string()))?;

    // First verify the node exists
    let node_exists = puppetdb
        .get_node(&certname)
        .await
        .map_err(|e| AppError::Internal(format!("Failed to check node: {}", e)))?
        .is_some();

    if !node_exists {
        return Err(AppError::NotFound(format!("Node '{}' not found", certname)));
    }

    let limit = query.limit.unwrap_or(10);

    let reports = if let Some(ref status) = query.status {
        // Query with status filter
        puppetdb
            .query_reports(Some(&certname), Some(status), Some(limit))
            .await
            .map_err(|e| AppError::Internal(format!("Failed to fetch reports: {}", e)))?
    } else {
        // Query without status filter
        puppetdb
            .get_node_reports(&certname, Some(limit))
            .await
            .map_err(|e| AppError::Internal(format!("Failed to fetch reports: {}", e)))?
    };

    Ok(Json(reports))
}

/// GET /api/v1/nodes/:certname/inventory
async fn get_node_inventory(
    State(state): State<AppState>,
    Path(certname): Path<String>,
) -> AppResult<Json<NodeInventory>> {
    let inventory_repo = state.inventory_repository();
    let inventory = inventory_repo
        .get_current_inventory(&certname)
        .await
        .map_err(|e| AppError::Internal(format!("Failed to fetch node inventory: {}", e)))?
        .ok_or_else(|| {
            AppError::NotFound(format!("Inventory for node '{}' not found", certname))
        })?;

    Ok(Json(inventory))
}

/// GET /api/v1/nodes/:certname/inventory/history
async fn get_node_inventory_history(
    State(state): State<AppState>,
    Path(certname): Path<String>,
    Query(query): Query<InventoryHistoryQuery>,
) -> AppResult<Json<Vec<InventorySnapshotSummary>>> {
    let inventory_repo = state.inventory_repository();
    let history = inventory_repo
        .get_inventory_history(&certname, query.limit.unwrap_or(20).min(100))
        .await
        .map_err(|e| AppError::Internal(format!("Failed to fetch inventory history: {}", e)))?;

    Ok(Json(history))
}

/// Query parameters for node resources
#[derive(Debug, Deserialize)]
pub struct NodeResourcesQuery {
    /// Filter by resource type (e.g., "File", "Package", "Service")
    #[serde(rename = "type")]
    pub resource_type: Option<String>,
}

/// Get resources for a specific node
///
/// GET /api/v1/nodes/:certname/resources
///
/// Query parameters:
/// - `type`: Filter by resource type (e.g., "File", "Package", "Service")
async fn get_node_resources(
    State(state): State<AppState>,
    Path(certname): Path<String>,
    Query(query): Query<NodeResourcesQuery>,
) -> AppResult<Json<Vec<Resource>>> {
    let puppetdb = state
        .puppetdb
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable("PuppetDB is not configured".to_string()))?;

    // First verify the node exists
    let node_exists = puppetdb
        .get_node(&certname)
        .await
        .map_err(|e| AppError::Internal(format!("Failed to check node: {}", e)))?
        .is_some();

    if !node_exists {
        return Err(AppError::NotFound(format!("Node '{}' not found", certname)));
    }

    let resources = if let Some(ref rtype) = query.resource_type {
        puppetdb
            .get_node_resources_by_type(&certname, rtype)
            .await
            .map_err(|e| AppError::Internal(format!("Failed to fetch resources: {}", e)))?
    } else {
        puppetdb
            .get_node_resources(&certname)
            .await
            .map_err(|e| AppError::Internal(format!("Failed to fetch resources: {}", e)))?
    };

    Ok(Json(resources))
}

/// Catalog response
#[derive(Debug, Serialize)]
pub struct CatalogResponse {
    pub certname: String,
    pub version: String,
    pub environment: String,
    pub transaction_uuid: Option<String>,
    pub producer_timestamp: String,
    pub hash: String,
    pub resource_count: usize,
    pub edge_count: usize,
}

/// Get catalog for a specific node
///
/// GET /api/v1/nodes/:certname/catalog
async fn get_node_catalog(
    State(state): State<AppState>,
    Path(certname): Path<String>,
) -> AppResult<(StatusCode, Json<CatalogResponse>)> {
    let puppetdb = state
        .puppetdb
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable("PuppetDB is not configured".to_string()))?;

    let catalog = puppetdb
        .get_node_catalog(&certname)
        .await
        .map_err(|e| AppError::Internal(format!("Failed to fetch catalog: {}", e)))?
        .ok_or_else(|| AppError::NotFound(format!("Catalog for node '{}' not found", certname)))?;

    let response = CatalogResponse {
        certname: catalog.certname,
        version: catalog.version,
        environment: catalog.environment,
        transaction_uuid: catalog.transaction_uuid,
        producer_timestamp: catalog.producer_timestamp,
        hash: catalog.hash,
        resource_count: catalog.resources.as_ref().map(|r| r.len()).unwrap_or(0),
        edge_count: catalog.edges.as_ref().map(|e| e.len()).unwrap_or(0),
    };

    Ok((StatusCode::OK, Json(response)))
}

/// Query parameters for classification endpoint
#[derive(Debug, Deserialize)]
pub struct ClassificationQuery {
    /// Organization ID (super_admin only)
    pub organization_id: Option<uuid::Uuid>,
    /// Add why each group did or did not match and where each value came
    /// from (M26). Not available to agents using a client certificate.
    pub explain: Option<bool>,
}

/// Get classification for a specific node
///
/// GET /api/v1/nodes/:certname/classification
///
/// Returns the classification result for a node including:
/// - Groups the node belongs to
/// - Classes assigned via classification
/// - Variables from matched groups
/// - Parameters from matched groups
/// - Environment assignment
///
/// ## Authentication
///
/// This endpoint supports two authentication methods:
///
/// 1. **Client Certificate (mTLS)**: When a client certificate is provided via
///    headers (X-SSL-Client-CN, X-SSL-Client-DN, or X-SSL-Client-Cert), the
///    certificate's CN must match the requested certname. This ensures nodes
///    can only fetch their own classification.
///
/// 2. **API Token/Key**: Standard JWT or API key authentication allows fetching
///    classification for any node (for administrative use).
///
/// When using client certificates, the reverse proxy must be configured to pass
/// the certificate information via headers. See the client_cert module for details.
async fn get_node_classification(
    State(state): State<AppState>,
    Path(certname): Path<String>,
    Query(query): Query<ClassificationQuery>,
    auth_user: AuthUser,
    client_cert: OptionalClientCert,
) -> AppResult<Json<serde_json::Value>> {
    let explain = query.explain.unwrap_or(false);
    if explain && client_cert.0.is_some() {
        return Err(AppError::Forbidden(
            "Explain is not available with a client certificate".to_string(),
        ));
    }
    // If a client certificate is provided, verify it matches the requested certname
    // This prevents nodes from fetching classification data for other nodes
    if let Some(ref cert) = client_cert.0 {
        if !cert.matches_certname(&certname) {
            tracing::warn!(
                "Client certificate CN '{}' does not match requested certname '{}'",
                cert.cn,
                certname
            );
            return Err(AppError::Forbidden(format!(
                "Certificate CN '{}' does not match requested node '{}'",
                cert.cn, certname
            )));
        }
        tracing::debug!(
            "Client certificate authentication successful for node '{}'",
            certname
        );
    }

    let puppetdb = state
        .puppetdb
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable("PuppetDB is not configured".to_string()))?;

    // Get facts for the node from PuppetDB
    let facts = puppetdb
        .get_node_facts(&certname)
        .await
        .map_err(|e| AppError::Internal(format!("Failed to fetch node facts: {}", e)))?;

    let node = puppetdb
        .get_node(&certname)
        .await
        .map_err(|e| AppError::Internal(format!("Failed to fetch node: {}", e)))?;
    let catalog_environment = node.and_then(|n| n.catalog_environment);

    // Get organization ID from authenticated user, or allow override for super_admin
    let org_id = query.organization_id.unwrap_or(auth_user.organization_id);

    // Get all groups for classification
    let group_repo = GroupRepository::new(&state.db);
    let all_groups = group_repo
        .get_all(org_id)
        .await
        .map_err(|e| AppError::Internal(format!("Failed to get groups: {}", e)))?;

    // Classify the node (with the plugin facts enabled for rules, if any)
    let classification_service = state
        .plugin_manager
        .classification_service(all_groups.clone())
        .await;
    let explanation = std::sync::Mutex::new(None);
    let classification = state
        .plugin_manager
        .classify_with_plugin_facts(
            &certname,
            &org_id.to_string(),
            facts,
            catalog_environment.as_deref(),
            &all_groups,
            freeze_on_provider_failure(&state),
            |facts_json| {
                if explain {
                    let (result, why) =
                        classification_service.classify_explained(&certname, facts_json);
                    *explanation.lock().unwrap_or_else(|e| e.into_inner()) = Some(why);
                    result
                } else {
                    classification_service.classify(&certname, facts_json)
                }
            },
        )
        .await
        .map_err(|refusal| refusal.to_app_error())?;

    let mut body = serde_json::to_value(&classification)
        .map_err(|e| AppError::Internal(format!("Failed to serialize classification: {}", e)))?;
    // A frozen result (provider failure) is served without a fresh explanation
    let why = explanation.into_inner().unwrap_or_else(|e| e.into_inner());
    if let (Some(why), Some(obj)) = (why, body.as_object_mut()) {
        obj.insert(
            "explain".to_string(),
            serde_json::to_value(why)
                .map_err(|e| AppError::Internal(format!("Failed to serialize explain: {}", e)))?,
        );
    }

    Ok(Json(body))
}

/// Cross-organization classification served to agents (`/classify` and
/// `/environment`), with the plugin facts enabled for rules (scope `all`).
/// A `before.node.classify` veto answers 409 (M31).
async fn classify_for_agent(
    state: &AppState,
    certname: &str,
    facts: Vec<Fact>,
    catalog_environment: Option<&str>,
    all_groups: Vec<crate::models::NodeGroup>,
) -> AppResult<ClassificationResult> {
    let classification_service = state
        .plugin_manager
        .classification_service(all_groups.clone())
        .await;
    state
        .plugin_manager
        .classify_with_plugin_facts(
            certname,
            "all",
            facts,
            catalog_environment,
            &all_groups,
            freeze_on_provider_failure(state),
            |facts_json| {
                classification_service.classify_across_organizations(
                    certname,
                    facts_json,
                    default_organization_uuid(),
                )
            },
        )
        .await
        .map_err(|refusal| refusal.to_app_error())
}

/// Public classification endpoint for Puppet agents
///
/// GET /api/v1/nodes/:certname/classify (public route)
///
/// This endpoint requires client certificate authentication (mTLS).
/// It does NOT require JWT authentication, but the client must present a valid
/// certificate whose CN matches the requested certname.
///
/// When deployed behind a reverse proxy with mTLS enabled, the proxy should pass
/// client certificate headers (X-SSL-Client-CN, X-SSL-Client-DN, X-SSL-Client-Verify).
///
/// The endpoint verifies that the certificate CN matches the requested certname,
/// preventing nodes from fetching classification data for other nodes.
///
/// This endpoint classifies the node against ALL organizations and:
/// - Returns the classification from the matching organization
/// - Returns an error if the node matches groups from multiple organizations
/// - Uses the default organization if no groups match
///
/// This is the endpoint Puppet agents should use via the openvox_classification fact.
async fn get_node_classification_public(
    State(state): State<AppState>,
    Path(certname): Path<String>,
    headers: HeaderMap,
    client_cert: OptionalClientCert,
) -> AppResult<Json<ClassificationResult>> {
    // Check for shared key authentication first
    let shared_key_header = headers
        .get("X-Classification-Key")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());

    let configured_shared_key = state
        .config
        .classification
        .as_ref()
        .and_then(|c| c.shared_key.as_ref());

    let authenticated = if is_classification_authentication_disabled(&state) {
        true
    } else if let (Some(header_key), Some(config_key)) = (&shared_key_header, configured_shared_key)
    {
        // Shared key authentication
        if header_key == config_key {
            tracing::debug!(
                "Classification: Shared key authentication successful for node '{}' (debug mode)",
                certname
            );
            true
        } else {
            tracing::warn!(
                "Classification: Invalid shared key provided for node '{}'",
                certname
            );
            false
        }
    } else if let Some(ref cert) = client_cert.0 {
        // Client certificate authentication
        if cert.matches_certname(&certname) {
            tracing::debug!(
                "Classification: Client certificate authentication successful for node '{}'",
                certname
            );
            true
        } else {
            tracing::warn!(
                "Classification: Certificate CN '{}' does not match requested certname '{}'",
                cert.cn,
                certname
            );
            return Err(AppError::Forbidden(format!(
                "Certificate CN '{}' does not match requested node '{}'",
                cert.cn, certname
            )));
        }
    } else {
        false
    };

    if !authenticated {
        return Err(AppError::Unauthorized(
            "Client certificate or shared key required. Provide X-SSL-Client-CN header or X-Classification-Key header.".to_string()
        ));
    }

    let puppetdb = state
        .puppetdb
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable("PuppetDB is not configured".to_string()))?;

    // Get facts for the node from PuppetDB
    let facts = puppetdb
        .get_node_facts(&certname)
        .await
        .map_err(|e| AppError::Internal(format!("Failed to fetch node facts: {}", e)))?;

    let node = puppetdb
        .get_node(&certname)
        .await
        .map_err(|e| AppError::Internal(format!("Failed to fetch node: {}", e)))?;
    let catalog_environment = node.and_then(|n| n.catalog_environment);

    // Get ALL groups from ALL organizations for cross-org classification
    let group_repo = GroupRepository::new(&state.db);
    let all_groups = group_repo
        .get_all_across_organizations()
        .await
        .map_err(|e| AppError::Internal(format!("Failed to get groups: {}", e)))?;

    // Classify the node against all organizations
    // This will detect if the node matches groups from multiple orgs (conflict)
    // and use the default org if no matches are found
    let classification = classify_for_agent(
        &state,
        &certname,
        facts,
        catalog_environment.as_deref(),
        all_groups,
    )
    .await?;

    Ok(Json(classification))
}

/// POST /api/v1/nodes/:certname/inventory
async fn ingest_node_inventory(
    State(state): State<AppState>,
    Path(certname): Path<String>,
    headers: HeaderMap,
    client_cert: OptionalClientCert,
    Json(payload): Json<InventoryPayload>,
) -> AppResult<(StatusCode, Json<NodeInventory>)> {
    authenticate_node_request(&state, &certname, &headers, &client_cert)?;

    let inventory_repo = state.inventory_repository();
    let inventory = inventory_repo
        .ingest_inventory(&certname, &payload)
        .await
        .map_err(|e| AppError::Internal(format!("Failed to ingest node inventory: {}", e)))?;

    // Trigger background catalog and status refresh after ingestion.
    // Use the inventory DB pool (not the main DB) — these tables now live
    // in the dedicated inventory database.
    let inv_db = state.inventory_db.clone();
    let keep_raw = state.inventory_config.keep_raw_payload;
    let stale_hours = state
        .config
        .inventory
        .as_ref()
        .map(|i| i.stale_after_hours)
        .unwrap_or(48);
    tokio::spawn(async move {
        let repo = InventoryRepository::new(inv_db).with_keep_raw_payload(keep_raw);
        match repo
            .refresh_version_catalog_debounced_from_ingest(
                POST_INGEST_CATALOG_REFRESH_DEBOUNCE_SECS,
            )
            .await
        {
            Ok(Some(entries)) => {
                debug!(
                    "Post-ingestion catalog refresh completed: {} entries",
                    entries
                );
            }
            Ok(None) => {
                debug!(
                    "Post-ingestion catalog refresh skipped (in progress or within debounce window)"
                );
            }
            Err(e) => {
                warn!("Post-ingestion catalog refresh failed: {}", e);
            }
        }
        if let Err(e) = repo.refresh_host_update_statuses(stale_hours).await {
            warn!("Post-ingestion status refresh failed: {}", e);
        }
    });

    Ok((StatusCode::CREATED, Json(inventory)))
}

/// GET /api/v1/nodes/:certname/update-jobs
async fn get_pending_node_update_jobs(
    State(state): State<AppState>,
    Path(certname): Path<String>,
    headers: HeaderMap,
    client_cert: OptionalClientCert,
) -> AppResult<Json<Vec<NodePendingUpdateJob>>> {
    authenticate_node_request(&state, &certname, &headers, &client_cert)?;

    let limits = crate::db::SettingsRepository::new(state.db.clone())
        .get_update_job_settings()
        .await
        .map_err(|e| AppError::Internal(format!("Failed to load update job settings: {}", e)))?;

    let inventory_repo = state.inventory_repository();
    let jobs = inventory_repo
        .claim_pending_updates_for_node_with_limits(
            &certname,
            limits.max_concurrent_targets,
            limits.max_concurrent_targets_per_job,
        )
        .await
        .map_err(|e| AppError::Internal(format!("Failed to fetch pending update jobs: {}", e)))?;

    for job in &jobs {
        update_audit::record(
            &state.db,
            default_organization_uuid(),
            None,
            update_audit::ACTION_DISPATCHED,
            &job.job_id,
            serde_json::json!({
                "certname": certname,
                "target_id": job.target_id,
                "operation_type": job.operation_type,
            }),
        )
        .await;
    }

    Ok(Json(jobs))
}

/// POST /api/v1/nodes/:certname/update-jobs/:job_id/targets/:target_id/results
async fn submit_node_update_job_result(
    State(state): State<AppState>,
    Path((certname, job_id, target_id)): Path<(String, String, String)>,
    headers: HeaderMap,
    client_cert: OptionalClientCert,
    Json(payload): Json<SubmitUpdateJobResultRequest>,
) -> AppResult<Json<UpdateJob>> {
    authenticate_node_request(&state, &certname, &headers, &client_cert)?;

    let inventory_repo = state.inventory_repository();
    let job = inventory_repo
        .submit_update_job_result(&job_id, &target_id, &certname, &payload)
        .await
        .map_err(|e| AppError::Internal(format!("Failed to submit update job result: {}", e)))?
        .ok_or_else(|| {
            AppError::NotFound(format!(
                "Update job target '{}' for node '{}' was not found",
                target_id, certname
            ))
        })?;

    update_audit::record(
        &state.db,
        default_organization_uuid(),
        None,
        update_audit::ACTION_TARGET_RESULT,
        &job_id,
        serde_json::json!({
            "certname": certname,
            "target_id": target_id,
            "result_status": payload.status,
            "summary": payload.summary,
            "job_status": job.status.as_str(),
        }),
    )
    .await;
    if update_audit::is_terminal(job.status) {
        update_audit::record(
            &state.db,
            default_organization_uuid(),
            None,
            update_audit::ACTION_FINISHED,
            &job_id,
            serde_json::json!({
                "status": job.status.as_str(),
                "requested_by": job.requested_by,
                "approved_by": job.approved_by,
                "target_count": job.targets.len(),
            }),
        )
        .await;
    }

    Ok(Json(job))
}

/// Response for environment-only endpoint
#[derive(Debug, Serialize)]
pub struct EnvironmentResponse {
    /// The node's certname
    pub certname: String,
    /// The assigned environment (if any)
    pub environment: Option<String>,
}

/// GET /api/v1/nodes/:certname/environment - Get node environment (UNAUTHENTICATED)
///
/// This endpoint is intentionally unauthenticated to allow Puppet agents to determine
/// their environment early in the agent run, before certificates are available.
///
/// Only returns the environment assignment - no sensitive classification data.
/// This is safe because:
/// - Environment names are not sensitive
/// - The node must already exist in PuppetDB (has run at least once)
/// - No classes, variables, or other sensitive data is exposed
async fn get_node_environment_public(
    State(state): State<AppState>,
    Path(certname): Path<String>,
) -> AppResult<Json<EnvironmentResponse>> {
    tracing::debug!(
        "Environment lookup (unauthenticated) for node '{}'",
        certname
    );

    let puppetdb = state
        .puppetdb
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable("PuppetDB is not configured".to_string()))?;

    // Get facts for the node from PuppetDB
    let facts = puppetdb
        .get_node_facts(&certname)
        .await
        .map_err(|e| AppError::Internal(format!("Failed to fetch node facts: {}", e)))?;

    let node = puppetdb
        .get_node(&certname)
        .await
        .map_err(|e| AppError::Internal(format!("Failed to fetch node: {}", e)))?;
    let catalog_environment = node.and_then(|n| n.catalog_environment);

    // Get ALL groups from ALL organizations for cross-org classification
    let group_repo = GroupRepository::new(&state.db);
    let all_groups = group_repo
        .get_all_across_organizations()
        .await
        .map_err(|e| AppError::Internal(format!("Failed to get groups: {}", e)))?;

    // Classify the node to determine environment
    let classification = classify_for_agent(
        &state,
        &certname,
        facts,
        catalog_environment.as_deref(),
        all_groups,
    )
    .await?;

    Ok(Json(EnvironmentResponse {
        certname,
        environment: classification.environment,
    }))
}

fn authenticate_node_request(
    state: &AppState,
    certname: &str,
    headers: &HeaderMap,
    client_cert: &OptionalClientCert,
) -> AppResult<()> {
    let shared_key_header = headers
        .get("X-Classification-Key")
        .and_then(|v| v.to_str().ok());
    let configured_shared_key = state
        .config
        .classification
        .as_ref()
        .and_then(|c| c.shared_key.as_deref());

    if let (Some(header_key), Some(config_key)) = (shared_key_header, configured_shared_key) {
        if header_key == config_key {
            return Ok(());
        }

        tracing::warn!(
            "Node public auth: invalid shared key provided for node '{}'",
            certname
        );
        return Err(AppError::Unauthorized(
            "Invalid X-Classification-Key header".to_string(),
        ));
    }

    if let Some(ref cert) = client_cert.0 {
        if cert.matches_certname(certname) {
            return Ok(());
        }

        return Err(AppError::Forbidden(format!(
            "Certificate CN '{}' does not match requested node '{}'",
            cert.cn, certname
        )));
    }

    Err(AppError::Unauthorized(
        "Client certificate or shared key required. Provide X-SSL-Client-CN header or X-Classification-Key header.".to_string(),
    ))
}

fn is_classification_authentication_disabled(state: &AppState) -> bool {
    state
        .config
        .classification
        .as_ref()
        .map(|c| c.disable_authentication)
        .unwrap_or(false)
}

/// Response for node deletion
#[derive(Debug, Serialize)]
pub struct DeleteNodeResponse {
    /// Whether the deletion was successful
    pub success: bool,
    /// Human-readable message
    pub message: String,
    /// Number of pinned node associations removed
    pub pinned_associations_removed: u64,
    /// Whether the certificate was revoked (if it existed)
    pub certificate_revoked: bool,
    /// Whether the node was deactivated in PuppetDB
    pub puppetdb_deactivated: bool,
}

/// DELETE /api/v1/nodes/:certname - Delete a node
///
/// This operation:
/// 1. Removes all pinned node associations from groups
/// 2. Attempts to revoke the node's certificate (if Puppet CA is configured and cert exists)
/// 3. Attempts to deactivate the node in PuppetDB (if configured)
///
/// Requires the `nodes:delete` permission.
async fn delete_node(
    State(state): State<AppState>,
    auth_user: AuthUser,
    Path(certname): Path<String>,
) -> Result<Json<DeleteNodeResponse>, AppError> {
    let permission_check = state
        .rbac_db
        .check_permission(
            &auth_user.user_id(),
            RbacResource::Nodes,
            Action::Delete,
            None,
            None,
        )
        .await
        .map_err(|e| {
            AppError::internal(format!(
                "Failed to check nodes:delete permission for user '{}': {}",
                auth_user.username, e
            ))
        })?;

    if !permission_check.allowed {
        return Err(AppError::forbidden(
            permission_check
                .reason
                .unwrap_or_else(|| "No matching permission found".to_string()),
        ));
    }

    tracing::info!(
        "User '{}' is deleting node '{}'",
        auth_user.username,
        certname
    );

    // Step 1: Remove all pinned node associations
    let group_repo = GroupRepository::new(&state.db);
    let pinned_removed = group_repo
        .remove_all_pinned_for_certname(&certname)
        .await
        .map_err(|e| {
            tracing::error!(
                "Failed to remove pinned associations for '{}': {}",
                certname,
                e
            );
            AppError::Internal(format!("Failed to remove pinned associations: {}", e))
        })?;

    if pinned_removed > 0 {
        tracing::info!(
            "Removed {} pinned node associations for '{}'",
            pinned_removed,
            certname
        );
    }

    // Step 2: Attempt to revoke certificate if CA is configured
    let mut certificate_revoked = false;
    if let Some(ca) = state.puppet_ca.as_ref() {
        match ca.revoke_certificate(&certname).await {
            Ok(_) => {
                tracing::info!("Revoked certificate for '{}'", certname);
                certificate_revoked = true;
            }
            Err(e) => {
                // Certificate might not exist or already be revoked - this is not a fatal error
                tracing::debug!(
                    "Could not revoke certificate for '{}': {} (may not exist)",
                    certname,
                    e
                );
            }
        }
    }

    // Step 3: Attempt to deactivate node in PuppetDB if configured
    let mut puppetdb_deactivated = false;
    if let Some(puppetdb) = state.puppetdb.as_ref() {
        match puppetdb.deactivate_node(&certname).await {
            Ok(_) => {
                tracing::info!("Deactivated node '{}' in PuppetDB", certname);
                puppetdb_deactivated = true;
            }
            Err(e) => {
                // Node might not exist in PuppetDB - this is not a fatal error
                tracing::debug!(
                    "Could not deactivate node '{}' in PuppetDB: {} (may not exist)",
                    certname,
                    e
                );
            }
        }
    }

    Ok(Json(DeleteNodeResponse {
        success: true,
        message: format!("Node '{}' has been deleted", certname),
        pinned_associations_removed: pinned_removed,
        certificate_revoked,
        puppetdb_deactivated,
    }))
}
