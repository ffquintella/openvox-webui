//! PuppetDB client service
//!
//! Provides a comprehensive client for interacting with the PuppetDB API v4.
//! Supports SSL/TLS with client certificates, PQL queries, and all major endpoints.

use anyhow::{Context, Result};
use reqwest::{Certificate, Client, Identity};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::error::Error as StdError;
use std::fs;
use std::path::Path;
use std::time::Duration;
use tracing::{debug, error, info, warn};

use crate::config::PuppetDbConfig;
use crate::models::{Fact, Node, Report, ResourceEvent};

/// Check if an SSL file exists and is readable, logging the result
fn check_ssl_file_access(path: &Path, file_type: &str) -> Result<usize, String> {
    if !path.exists() {
        let msg = format!(
            "PuppetDB SSL ERROR: {} file does not exist: {}",
            file_type,
            path.display()
        );
        error!("{}", msg);
        return Err(msg);
    }

    // Try to read the file to check permissions
    match fs::metadata(path) {
        Ok(metadata) => {
            if metadata.is_file() {
                // Log file permissions on Unix
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    let mode = metadata.mode();
                    let uid = metadata.uid();
                    let gid = metadata.gid();
                    debug!(
                        "{} file permissions: mode={:o}, uid={}, gid={}, path={}",
                        file_type,
                        mode & 0o777,
                        uid,
                        gid,
                        path.display()
                    );
                }

                // Try to actually read the file to verify read permission
                match fs::read(path) {
                    Ok(contents) => {
                        info!(
                            "PuppetDB SSL: {} loaded successfully ({} bytes): {}",
                            file_type,
                            contents.len(),
                            path.display()
                        );
                        Ok(contents.len())
                    }
                    Err(e) => {
                        let msg = format!(
                            "PuppetDB SSL ERROR: {} file exists but cannot be read (permission denied?): {} - {}",
                            file_type,
                            path.display(),
                            e
                        );
                        error!("{}", msg);
                        warn!(
                            "Check that the openvox-webui service user has read access to: {}",
                            path.display()
                        );
                        Err(msg)
                    }
                }
            } else {
                let msg = format!(
                    "PuppetDB SSL ERROR: {} path is not a file: {}",
                    file_type,
                    path.display()
                );
                error!("{}", msg);
                Err(msg)
            }
        }
        Err(e) => {
            let msg = format!(
                "PuppetDB SSL ERROR: Cannot access {} file metadata: {} - {}",
                file_type,
                path.display(),
                e
            );
            error!("{}", msg);
            Err(msg)
        }
    }
}

/// PuppetDB API client
#[derive(Clone)]
pub struct PuppetDbClient {
    client: Client,
    base_url: String,
}

/// Query parameters for paginated requests
#[derive(Debug, Clone, Default, Serialize)]
pub struct QueryParams {
    /// Maximum number of results to return
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    /// Number of results to skip
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset: Option<u32>,
    /// Field to order by
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order_by: Option<String>,
    /// Include total count in response headers
    #[serde(skip_serializing_if = "Option::is_none")]
    pub include_total: Option<bool>,
}

impl QueryParams {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn limit(mut self, limit: u32) -> Self {
        self.limit = Some(limit);
        self
    }

    pub fn offset(mut self, offset: u32) -> Self {
        self.offset = Some(offset);
        self
    }

    pub fn order_by(mut self, field: &str, ascending: bool) -> Self {
        let direction = if ascending { "asc" } else { "desc" };
        self.order_by = Some(format!(
            "[{{\"field\":\"{}\",\"order\":\"{}\"}}]",
            field, direction
        ));
        self
    }

    pub fn include_total(mut self) -> Self {
        self.include_total = Some(true);
        self
    }

    fn to_query_string(&self) -> String {
        let mut params = vec![];
        if let Some(limit) = self.limit {
            params.push(format!("limit={}", limit));
        }
        if let Some(offset) = self.offset {
            params.push(format!("offset={}", offset));
        }
        if let Some(ref order_by) = self.order_by {
            params.push(format!("order_by={}", order_by));
        }
        if self.include_total == Some(true) {
            params.push("include_total=true".to_string());
        }
        if params.is_empty() {
            String::new()
        } else {
            format!("?{}", params.join("&"))
        }
    }

    fn append_to_query_string(&self, existing: &str) -> String {
        let mut params = vec![];
        if let Some(limit) = self.limit {
            params.push(format!("limit={}", limit));
        }
        if let Some(offset) = self.offset {
            params.push(format!("offset={}", offset));
        }
        if let Some(ref order_by) = self.order_by {
            params.push(format!("order_by={}", order_by));
        }
        if self.include_total == Some(true) {
            params.push("include_total=true".to_string());
        }
        if params.is_empty() {
            existing.to_string()
        } else if existing.is_empty() {
            format!("?{}", params.join("&"))
        } else {
            format!("{}&{}", existing, params.join("&"))
        }
    }
}

/// Paginated response with total count
#[derive(Debug, Clone)]
pub struct PaginatedResponse<T> {
    pub data: Vec<T>,
    pub total: Option<u64>,
}

/// Dashboard stat-card categories that can be drilled into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeCategory {
    /// Reported within the warning window with `changed`/`unchanged`.
    Healthy,
    /// Latest report status is `failed`.
    Failed,
    /// Stale report (over the warning threshold) or a recent failed run.
    Warning,
    /// Never reported, or recent report with a missing/unrecognised status.
    Unreported,
}

impl NodeCategory {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "healthy" => Some(Self::Healthy),
            "failed" => Some(Self::Failed),
            "warning" => Some(Self::Warning),
            "unreported" => Some(Self::Unreported),
            _ => None,
        }
    }
}

/// Build the PuppetDB AST filter for a category. `t6` is the RFC 3339 cutoff
/// for "reported recently".
fn category_ast(category: NodeCategory, t6: &str) -> String {
    let recent = format!(
        "[\"and\",[\"null?\",\"report_timestamp\",false],[\">=\",\"report_timestamp\",\"{t6}\"]]"
    );
    let status = |v: &str| format!("[\"=\",\"latest_report_status\",\"{v}\"]");
    let ok = format!("[\"or\",{},{}]", status("changed"), status("unchanged"));
    match category {
        NodeCategory::Failed => status("failed"),
        NodeCategory::Healthy => format!("[\"and\",{recent},{ok}]"),
        NodeCategory::Warning => format!(
            "[\"or\",[\"<\",\"report_timestamp\",\"{t6}\"],[\"and\",{recent},{}]]",
            status("failed")
        ),
        NodeCategory::Unreported => format!(
            "[\"or\",[\"null?\",\"report_timestamp\",true],[\"and\",{recent},[\"or\",[\"null?\",\"latest_report_status\",true],[\"not\",[\"or\",{},{},{}]]]]]",
            status("changed"),
            status("unchanged"),
            status("failed")
        ),
    }
}

/// Aggregate node counts for dashboards/analytics, computed by PuppetDB
/// without transferring full node records.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NodeStats {
    /// Total number of active nodes.
    pub total: u64,
    /// Node count grouped by `latest_report_status`
    /// (e.g. `changed`, `unchanged`, `failed`, `unknown`).
    pub by_status: std::collections::HashMap<String, u64>,
    /// Node count grouped by `catalog_environment`.
    pub by_environment: std::collections::HashMap<String, u64>,
    /// Node count grouped by health bucket (`healthy`, `warning`, `critical`,
    /// `unknown`). Health combines report recency and status the same way the
    /// dashboard's per-node health logic does, computed fleet-wide so the
    /// counts stay accurate regardless of pagination.
    #[serde(default)]
    pub by_health: std::collections::HashMap<String, u64>,
}

/// Resource from PuppetDB
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Resource {
    pub certname: String,
    pub resource: String,
    #[serde(rename = "type")]
    pub resource_type: String,
    pub title: String,
    pub tags: Vec<String>,
    pub exported: bool,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub environment: Option<String>,
    pub parameters: Option<serde_json::Value>,
}

/// Catalog from PuppetDB
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Catalog {
    pub certname: String,
    pub version: String,
    pub environment: String,
    pub transaction_uuid: Option<String>,
    pub catalog_uuid: Option<String>,
    pub code_id: Option<String>,
    pub producer_timestamp: String,
    pub hash: String,
    pub producer: Option<String>,
    pub resources: Option<Vec<CatalogResource>>,
    pub edges: Option<Vec<CatalogEdge>>,
}

/// Resource within a catalog
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogResource {
    #[serde(rename = "type")]
    pub resource_type: String,
    pub title: String,
    pub exported: bool,
    pub tags: Vec<String>,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub parameters: Option<serde_json::Value>,
}

/// Edge in a catalog (dependency relationship)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogEdge {
    pub source: ResourceRef,
    pub target: ResourceRef,
    pub relationship: String,
}

/// Reference to a resource
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResourceRef {
    #[serde(rename = "type")]
    pub resource_type: String,
    pub title: String,
}

/// Event from PuppetDB
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    pub certname: String,
    pub report: String,
    pub configuration_version: Option<String>,
    pub run_start_time: Option<String>,
    pub run_end_time: Option<String>,
    pub report_receive_time: Option<String>,
    pub status: String,
    pub timestamp: String,
    pub resource_type: String,
    pub resource_title: String,
    pub property: Option<String>,
    pub new_value: Option<String>,
    pub old_value: Option<String>,
    pub message: Option<String>,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub containment_path: Option<Vec<String>>,
    pub containing_class: Option<String>,
    pub environment: Option<String>,
}

/// Builder for AST queries
#[derive(Debug, Clone)]
pub struct QueryBuilder {
    conditions: Vec<String>,
}

impl QueryBuilder {
    pub fn new() -> Self {
        Self { conditions: vec![] }
    }

    /// Add an equality condition: ["=", field, value]
    pub fn equals(mut self, field: &str, value: &str) -> Self {
        self.conditions
            .push(format!("[\"=\",\"{}\",\"{}\"]", field, value));
        self
    }

    /// Add a regex match condition: ["~", field, pattern]
    pub fn matches(mut self, field: &str, pattern: &str) -> Self {
        self.conditions
            .push(format!("[\"~\",\"{}\",\"{}\"]", field, pattern));
        self
    }

    /// Add a greater-than condition: [">", field, value]
    pub fn greater_than(mut self, field: &str, value: &str) -> Self {
        self.conditions
            .push(format!("[\">\",\"{}\",\"{}\"]", field, value));
        self
    }

    /// Add a less-than condition: ["<", field, value]
    pub fn less_than(mut self, field: &str, value: &str) -> Self {
        self.conditions
            .push(format!("[\"<\",\"{}\",\"{}\"]", field, value));
        self
    }

    /// Add a greater-than-or-equal condition: [">=", field, value]
    pub fn gte(mut self, field: &str, value: &str) -> Self {
        self.conditions
            .push(format!("[\">=\",\"{}\",\"{}\"]", field, value));
        self
    }

    /// Add a less-than-or-equal condition: ["<=", field, value]
    pub fn lte(mut self, field: &str, value: &str) -> Self {
        self.conditions
            .push(format!("[\"<=\",\"{}\",\"{}\"]", field, value));
        self
    }

    /// Add a null check: ["null?", field, true/false]
    pub fn is_null(mut self, field: &str, is_null: bool) -> Self {
        self.conditions
            .push(format!("[\"null?\",\"{}\",{}]", field, is_null));
        self
    }

    /// Add an IN condition: ["in", field, ["array", values...]]
    pub fn in_array(mut self, field: &str, values: &[&str]) -> Self {
        let values_str = values
            .iter()
            .map(|v| format!("\"{}\"", v))
            .collect::<Vec<_>>()
            .join(",");
        self.conditions.push(format!(
            "[\"in\",\"{}\", [\"array\",{}]]",
            field, values_str
        ));
        self
    }

    /// Negate the entire query: ["not", query]
    pub fn not(mut self, subquery: QueryBuilder) -> Self {
        if let Some(q) = subquery.build_inner() {
            self.conditions.push(format!("[\"not\",{}]", q));
        }
        self
    }

    /// Add a raw condition string
    pub fn raw(mut self, condition: &str) -> Self {
        self.conditions.push(condition.to_string());
        self
    }

    fn build_inner(&self) -> Option<String> {
        match self.conditions.len() {
            0 => None,
            1 => Some(self.conditions[0].clone()),
            _ => Some(format!("[\"and\",{}]", self.conditions.join(","))),
        }
    }

    /// Build the query string
    pub fn build(&self) -> Option<String> {
        self.build_inner().map(|q| format!("query={}", q))
    }
}

impl Default for QueryBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl PuppetDbClient {
    /// Create a new PuppetDB client with optional SSL/TLS configuration
    pub fn new(config: &PuppetDbConfig) -> Result<Self> {
        info!("Initializing PuppetDB client for {}", config.url);

        let mut builder = Client::builder()
            .timeout(Duration::from_secs(config.timeout_secs))
            .use_rustls_tls();

        // Use effective methods to support both flat and nested SSL config formats
        let effective_ca = config.effective_ssl_ca();
        let effective_cert = config.effective_ssl_cert();
        let effective_key = config.effective_ssl_key();
        let effective_verify = config.effective_ssl_verify();

        // Log which SSL configuration format is being used
        if config.ssl.is_some() {
            info!("PuppetDB SSL: Using nested ssl configuration block");
        } else if effective_ca.is_some() || effective_cert.is_some() {
            info!("PuppetDB SSL: Using flat ssl_* configuration");
        } else {
            info!("PuppetDB SSL: No SSL client configuration provided");
        }

        // Check and load CA certificate if provided (must be done before identity for rustls)
        if let Some(ca_path) = effective_ca {
            let ca_path_ref = Path::new(ca_path);

            // Check file access - this logs success/failure
            if let Err(e) = check_ssl_file_access(ca_path_ref, "CA certificate") {
                return Err(anyhow::anyhow!("{}", e));
            }

            let ca_cert = fs::read(ca_path)
                .with_context(|| format!("Failed to read CA certificate: {:?}", ca_path))?;

            // Parse all certificates from the CA file (may contain a chain)
            let certs = Certificate::from_pem_bundle(&ca_cert)
                .context("Failed to parse CA certificate(s) as PEM")?;

            info!(
                "PuppetDB SSL: Parsed {} certificate(s) from CA bundle",
                certs.len()
            );

            // Use tls_certs_only() to disable the platform verifier and use only our CA
            // This avoids issues with platform-specific certificate compliance checks
            builder = builder.tls_certs_only(certs);
        }

        // Check and load client certificate and key if provided
        if let (Some(cert_path), Some(key_path)) = (effective_cert, effective_key) {
            let cert_path_ref = Path::new(cert_path);
            let key_path_ref = Path::new(key_path);

            // Check file access for both files - these log success/failure
            if let Err(e) = check_ssl_file_access(cert_path_ref, "Client certificate") {
                return Err(anyhow::anyhow!("{}", e));
            }

            if let Err(e) = check_ssl_file_access(key_path_ref, "Client private key") {
                return Err(anyhow::anyhow!("{}", e));
            }

            let cert = fs::read(cert_path)
                .with_context(|| format!("Failed to read client certificate: {:?}", cert_path))?;
            let key = fs::read(key_path)
                .with_context(|| format!("Failed to read client key: {:?}", key_path))?;

            // Combine cert and key into a single PEM bundle for rustls
            let mut pem_bundle = cert.clone();
            pem_bundle.push(b'\n');
            pem_bundle.extend_from_slice(&key);

            let identity = Identity::from_pem(&pem_bundle)
                .context("Failed to create identity from certificate and key")?;
            builder = builder.identity(identity);
        } else if effective_cert.is_some() || effective_key.is_some() {
            warn!(
                "Partial SSL configuration: cert={:?}, key={:?}. Both must be provided for client authentication.",
                effective_cert.is_some(),
                effective_key.is_some()
            );
        }

        // Configure SSL verification (must be after identity for rustls compatibility)
        if !effective_verify {
            warn!("SSL certificate verification is DISABLED - this is insecure!");
            builder = builder.danger_accept_invalid_certs(true);
        }

        let client = builder.build().context("Failed to create HTTP client")?;

        info!(
            "PuppetDB client initialized successfully for {}",
            config.url
        );

        Ok(Self {
            client,
            base_url: config.url.trim_end_matches('/').to_string(),
        })
    }

    /// Execute a raw PQL query
    pub async fn query<T: DeserializeOwned>(&self, query: &str) -> Result<Vec<T>> {
        let url = format!("{}/pdb/query/v4", self.base_url);

        let response = self
            .client
            .post(&url)
            .json(&PqlQuery {
                query: query.to_string(),
            })
            .send()
            .await
            .context("Failed to send PQL query")?;

        self.handle_response(response).await
    }

    /// Execute a PQL query with pagination
    pub async fn query_paginated<T: DeserializeOwned>(
        &self,
        query: &str,
        params: QueryParams,
    ) -> Result<PaginatedResponse<T>> {
        let url = format!("{}/pdb/query/v4{}", self.base_url, params.to_query_string());

        let response = self
            .client
            .post(&url)
            .json(&PqlQuery {
                query: query.to_string(),
            })
            .send()
            .await
            .context("Failed to send PQL query")?;

        let total = response
            .headers()
            .get("X-Records")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse().ok());

        let data = self.handle_response(response).await?;
        Ok(PaginatedResponse { data, total })
    }

    // ==================== Node Endpoints ====================

    /// Get all nodes
    pub async fn get_nodes(&self) -> Result<Vec<Node>> {
        self.get_nodes_with_params(QueryParams::default()).await
    }

    /// Get nodes with query parameters
    pub async fn get_nodes_with_params(&self, params: QueryParams) -> Result<Vec<Node>> {
        let url = format!(
            "{}/pdb/query/v4/nodes{}",
            self.base_url,
            params.to_query_string()
        );
        self.get(&url).await
    }

    /// Get nodes matching a query
    pub async fn query_nodes(&self, query: &QueryBuilder) -> Result<Vec<Node>> {
        self.query_nodes_with_params(query, QueryParams::default())
            .await
    }

    /// Get nodes matching a query with pagination
    pub async fn query_nodes_with_params(
        &self,
        query: &QueryBuilder,
        params: QueryParams,
    ) -> Result<Vec<Node>> {
        Ok(self.query_nodes_paginated(query, params).await?.data)
    }

    /// Get nodes matching a query with pagination, including the total record
    /// count reported by PuppetDB via the `X-Records` header.
    ///
    /// The total is only populated when the query was issued with
    /// `QueryParams::include_total()`. This lets callers paginate without
    /// fetching every node just to know how many exist.
    pub async fn query_nodes_paginated(
        &self,
        query: &QueryBuilder,
        params: QueryParams,
    ) -> Result<PaginatedResponse<Node>> {
        let mut url = format!("{}/pdb/query/v4/nodes", self.base_url);
        if let Some(q) = query.build() {
            url = format!("{}?{}", url, params.append_to_query_string(&q));
        } else {
            url = format!("{}{}", url, params.to_query_string());
        }
        self.get_paginated(&url).await
    }

    /// Aggregate node counts without transferring full node records.
    ///
    /// Uses PuppetDB PQL aggregate (`count()` + `group by`) queries so the
    /// dashboard/analytics views can show fleet-wide totals and breakdowns
    /// regardless of fleet size — instead of pulling every node into memory.
    pub async fn get_node_stats(&self) -> Result<NodeStats> {
        let by_status = self
            .grouped_node_counts("latest_report_status")
            .await
            .unwrap_or_default();
        let by_environment = self
            .grouped_node_counts("catalog_environment")
            .await
            .unwrap_or_default();

        let by_health = self.get_node_health_counts().await;

        // Total is the sum of the status breakdown (every active node has a
        // row, including those with a null/"unreported" status).
        let total = by_status.values().sum();

        Ok(NodeStats {
            total,
            by_status,
            by_environment,
            by_health,
        })
    }

    /// Compute fleet-wide node health counts (`healthy`, `warning`, `critical`,
    /// `unknown`) using the same precedence as the dashboard's per-node health
    /// logic: no report timestamp -> `unknown`; report older than 24h ->
    /// `critical`; report 6-24h old -> `warning`; otherwise classified by
    /// `latest_report_status` (`failed` -> `critical`, `changed`/`unchanged`
    /// -> `healthy`, anything else -> `unknown`).
    ///
    /// Implemented with PuppetDB aggregate count queries so it scales to any
    /// fleet size. On error the affected bucket simply stays at zero rather
    /// than failing the whole stats request.
    async fn get_node_health_counts(&self) -> std::collections::HashMap<String, u64> {
        let now = chrono::Utc::now();
        let t6 = (now - chrono::Duration::hours(6)).to_rfc3339();
        let t24 = (now - chrono::Duration::hours(24)).to_rfc3339();

        // Stale buckets are purely time-based and override status.
        let no_report = self
            .count_nodes_where("report_timestamp is null")
            .await
            .unwrap_or(0);
        let critical_old = self
            .count_nodes_where(&format!("report_timestamp < \"{t24}\""))
            .await
            .unwrap_or(0);
        let warning = self
            .count_nodes_where(&format!(
                "report_timestamp >= \"{t24}\" and report_timestamp < \"{t6}\""
            ))
            .await
            .unwrap_or(0);

        // Recently-reporting nodes are classified by their latest status.
        let recent_by_status = self
            .grouped_node_counts_filtered(
                "latest_report_status",
                Some(&format!("report_timestamp >= \"{t6}\"")),
            )
            .await
            .unwrap_or_default();

        let recent_total: u64 = recent_by_status.values().sum();
        let recent_healthy = recent_by_status.get("changed").copied().unwrap_or(0)
            + recent_by_status.get("unchanged").copied().unwrap_or(0);
        let recent_failed = recent_by_status.get("failed").copied().unwrap_or(0);
        let recent_unknown = recent_total
            .saturating_sub(recent_healthy)
            .saturating_sub(recent_failed);

        let mut counts = std::collections::HashMap::new();
        counts.insert("healthy".to_string(), recent_healthy);
        counts.insert("warning".to_string(), warning);
        counts.insert("critical".to_string(), critical_old + recent_failed);
        counts.insert("unknown".to_string(), no_report + recent_unknown);
        counts
    }

    /// List the nodes behind one of the dashboard stat cards, using the same
    /// bucketing rules as [`Self::get_node_stats`] so list and card agree.
    pub async fn query_nodes_by_category(
        &self,
        category: NodeCategory,
        params: QueryParams,
    ) -> Result<PaginatedResponse<Node>> {
        let now = chrono::Utc::now();
        let t6 = (now - chrono::Duration::hours(crate::models::HEALTH_WARNING_HOURS)).to_rfc3339();
        let qb = QueryBuilder::new().raw(&category_ast(category, &t6));
        self.query_nodes_paginated(&qb, params).await
    }

    /// Failed resource events of each node's latest report, grouped by
    /// certname. Used to explain why a node is failing.
    pub async fn get_latest_failure_events(
        &self,
        limit: u32,
    ) -> Result<std::collections::HashMap<String, Vec<ResourceEvent>>> {
        let qb = QueryBuilder::new()
            .raw("[\"=\",\"latest_report?\",true]")
            .equals("status", "failure");
        let events = self
            .query_events_with_params(&qb, QueryParams::new().limit(limit))
            .await?;
        let mut map: std::collections::HashMap<String, Vec<ResourceEvent>> =
            std::collections::HashMap::new();
        for e in events {
            if let Some(c) = e.certname.clone() {
                map.entry(c).or_default().push(e);
            }
        }
        Ok(map)
    }

    /// Count the number of nodes matching a raw PQL filter expression.
    async fn count_nodes_where(&self, filter: &str) -> Result<u64> {
        let pql = format!("nodes[count()] {{ {filter} }}");
        let rows: Vec<serde_json::Value> = self.query(&pql).await?;
        Ok(rows
            .first()
            .and_then(|r| r.get("count"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0))
    }

    /// Run a `nodes[count(), <field>] { group by <field> }` PQL aggregate and
    /// return a map of field-value -> count. A null group key is reported as
    /// the literal string `"unknown"`.
    async fn grouped_node_counts(
        &self,
        field: &str,
    ) -> Result<std::collections::HashMap<String, u64>> {
        self.grouped_node_counts_filtered(field, None).await
    }

    /// Same as [`Self::grouped_node_counts`] but restricted to nodes matching
    /// the given raw PQL filter expression.
    async fn grouped_node_counts_filtered(
        &self,
        field: &str,
        filter: Option<&str>,
    ) -> Result<std::collections::HashMap<String, u64>> {
        let pql = match filter {
            Some(f) => format!("nodes[count(), {field}] {{ {f} group by {field} }}"),
            None => format!("nodes[count(), {field}] {{ group by {field} }}"),
        };
        let rows: Vec<serde_json::Value> = self.query(&pql).await?;

        let mut counts = std::collections::HashMap::new();
        for row in rows {
            let key = row
                .get(field)
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .unwrap_or_else(|| "unknown".to_string());
            let count = row.get("count").and_then(|v| v.as_u64()).unwrap_or(0);
            counts.insert(key, count);
        }
        Ok(counts)
    }

    /// Get the set of currently active certnames (excludes deactivated and
    /// expired nodes). The default `/pdb/query/v4/nodes` endpoint already
    /// filters those out, so this is just a projection to certname.
    pub async fn get_active_certnames(&self) -> Result<std::collections::HashSet<String>> {
        let nodes = self.get_nodes().await?;
        Ok(nodes.into_iter().map(|n| n.certname).collect())
    }

    /// Get a specific node by certname
    pub async fn get_node(&self, certname: &str) -> Result<Option<Node>> {
        let url = format!(
            "{}/pdb/query/v4/nodes/{}",
            self.base_url,
            urlencoding::encode(certname)
        );

        let response = self
            .client
            .get(&url)
            .send()
            .await
            .context("Failed to fetch node")?;

        if response.status().is_success() {
            let node = response
                .json::<Node>()
                .await
                .context("Failed to parse node response")?;
            Ok(Some(node))
        } else if response.status() == reqwest::StatusCode::NOT_FOUND {
            Ok(None)
        } else {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            anyhow::bail!("Failed to fetch node: {} - {}", status, body);
        }
    }

    // ==================== Fact Endpoints ====================

    /// Get facts for a specific node
    ///
    /// This function queries both the /facts and /fact-contents endpoints to ensure
    /// all facts are returned, including external facts that may only appear in fact-contents.
    pub async fn get_node_facts(&self, certname: &str) -> Result<Vec<Fact>> {
        // Use the facts endpoint with a certname query filter
        // The /nodes/{certname}/facts endpoint is not supported by all PuppetDB versions
        let query = QueryBuilder::new().equals("certname", certname);
        let mut facts = self
            .query_facts_advanced(&query, QueryParams::default())
            .await?;

        // Also query fact-contents to get external facts that may not appear in /facts
        // Only include top-level facts (path length == 1) to avoid duplicating nested facts
        if let Ok(fact_contents) = self.get_node_fact_contents(certname).await {
            // Create a set of existing fact names for deduplication
            let existing_names: std::collections::HashSet<String> =
                facts.iter().map(|f| f.name.clone()).collect();

            // Collect new facts first, then extend (to avoid borrow issues)
            let new_facts: Vec<Fact> = fact_contents
                .into_iter()
                .filter(|fc| fc.path.len() == 1) // Only top-level facts
                .filter(|fc| !existing_names.contains(&fc.path[0])) // Not already in facts
                .map(|fc| Fact {
                    certname: fc.certname,
                    name: fc.path.into_iter().next().unwrap_or_default(),
                    value: fc.value,
                    environment: fc.environment,
                })
                .collect();

            facts.extend(new_facts);
        }

        Ok(facts)
    }

    /// Get a specific fact for a node
    pub async fn get_node_fact(&self, certname: &str, fact_name: &str) -> Result<Option<Fact>> {
        // Use the facts endpoint with certname and name query filters
        // The /nodes/{certname}/facts/{name} endpoint is not supported by all PuppetDB versions
        let query = QueryBuilder::new()
            .equals("certname", certname)
            .equals("name", fact_name);
        let facts: Vec<Fact> = self
            .query_facts_advanced(&query, QueryParams::default())
            .await?;
        Ok(facts.into_iter().next())
    }

    /// Query facts across all nodes
    pub async fn query_facts(&self, fact_name: Option<&str>) -> Result<Vec<Fact>> {
        self.query_facts_with_params(fact_name, QueryParams::default())
            .await
    }

    /// Query facts with pagination
    pub async fn query_facts_with_params(
        &self,
        fact_name: Option<&str>,
        params: QueryParams,
    ) -> Result<Vec<Fact>> {
        let mut url = format!("{}/pdb/query/v4/facts", self.base_url);

        if let Some(name) = fact_name {
            let query = format!("query=[\"=\",\"name\",\"{}\"]", name);
            url = format!("{}?{}", url, params.append_to_query_string(&query));
        } else {
            url = format!("{}{}", url, params.to_query_string());
        }

        self.get(&url).await
    }

    /// Query facts with a custom query builder
    pub async fn query_facts_advanced(
        &self,
        query: &QueryBuilder,
        params: QueryParams,
    ) -> Result<Vec<Fact>> {
        let mut url = format!("{}/pdb/query/v4/facts", self.base_url);
        if let Some(q) = query.build() {
            url = format!("{}?{}", url, params.append_to_query_string(&q));
        } else {
            url = format!("{}{}", url, params.to_query_string());
        }
        self.get(&url).await
    }

    /// Get all unique fact names
    pub async fn get_fact_names(&self) -> Result<Vec<String>> {
        let url = format!("{}/pdb/query/v4/fact-names", self.base_url);
        self.get(&url).await
    }

    /// Get all unique fact paths (for structured facts)
    pub async fn get_fact_paths(&self) -> Result<Vec<FactPath>> {
        let url = format!("{}/pdb/query/v4/fact-paths", self.base_url);
        self.get(&url).await
    }

    /// Get fact contents (for structured facts)
    pub async fn get_fact_contents(&self, fact_path: Option<&str>) -> Result<Vec<FactContent>> {
        let mut url = format!("{}/pdb/query/v4/fact-contents", self.base_url);

        if let Some(path) = fact_path {
            url = format!("{}?query=[\"=\",\"path\",[{}]]", url, path);
        }

        self.get(&url).await
    }

    /// Get all fact contents for a specific node
    ///
    /// This queries the fact-contents endpoint filtered by certname, which returns
    /// all facts including external facts that may not appear in the standard /facts endpoint.
    pub async fn get_node_fact_contents(&self, certname: &str) -> Result<Vec<FactContent>> {
        let query = format!("[\"=\",\"certname\",\"{}\"]", certname);
        let url = format!(
            "{}/pdb/query/v4/fact-contents?query={}",
            self.base_url,
            urlencoding::encode(&query)
        );
        self.get(&url).await
    }

    /// Query fact contents by dot-notation path (e.g., "os.family", "networking.ip")
    ///
    /// This uses the fact-contents endpoint which supports querying nested structured facts.
    /// The path is split by dots and converted to a PuppetDB path array query.
    pub async fn query_fact_contents_by_path(
        &self,
        path: &str,
        certname: Option<&str>,
        limit: Option<u32>,
    ) -> Result<Vec<FactContent>> {
        let mut url = format!("{}/pdb/query/v4/fact-contents", self.base_url);

        // Split the path by dots and format as JSON array elements
        let path_parts: Vec<&str> = path.split('.').collect();
        let path_json: String = path_parts
            .iter()
            .map(|p| format!("\"{}\"", p))
            .collect::<Vec<_>>()
            .join(",");

        // Build the query - path must match exactly
        let mut query_parts = vec![format!("[\"=\",\"path\",[{}]]", path_json)];

        // Add certname filter if provided
        if let Some(cn) = certname {
            query_parts.push(format!("[\"=\",\"certname\",\"{}\"]", cn));
        }

        // Combine query parts with AND if multiple conditions
        let query = if query_parts.len() > 1 {
            format!("[\"and\",{}]", query_parts.join(","))
        } else {
            query_parts.remove(0)
        };

        url = format!("{}?query={}", url, urlencoding::encode(&query));

        // Add limit if specified
        if let Some(l) = limit {
            url = format!("{}&limit={}", url, l);
        }

        self.get(&url).await
    }

    /// Query fact contents by fact name
    ///
    /// This queries the fact-contents endpoint filtered by the "name" field,
    /// which is the top-level fact name. This is useful for finding all values
    /// of a specific external fact across nodes.
    pub async fn query_fact_contents_by_name(
        &self,
        name: &str,
        certname: Option<&str>,
        limit: Option<u32>,
    ) -> Result<Vec<FactContent>> {
        let mut url = format!("{}/pdb/query/v4/fact-contents", self.base_url);

        // Build the query - filter by name field
        let mut query_parts = vec![format!("[\"=\",\"name\",\"{}\"]", name)];

        // Add certname filter if provided
        if let Some(cn) = certname {
            query_parts.push(format!("[\"=\",\"certname\",\"{}\"]", cn));
        }

        // Combine query parts with AND if multiple conditions
        let query = if query_parts.len() > 1 {
            format!("[\"and\",{}]", query_parts.join(","))
        } else {
            query_parts.remove(0)
        };

        url = format!("{}?query={}", url, urlencoding::encode(&query));

        // Add limit if specified
        if let Some(l) = limit {
            url = format!("{}&limit={}", url, l);
        }

        self.get(&url).await
    }

    // ==================== Report Endpoints ====================

    /// Get reports for a specific node
    pub async fn get_node_reports(
        &self,
        certname: &str,
        limit: Option<u32>,
    ) -> Result<Vec<Report>> {
        // Use the reports endpoint with a certname query filter
        // The /nodes/{certname}/reports endpoint is not supported by all PuppetDB versions
        self.query_reports(Some(certname), None, limit).await
    }

    /// Query reports
    pub async fn query_reports(
        &self,
        certname: Option<&str>,
        status: Option<&str>,
        limit: Option<u32>,
    ) -> Result<Vec<Report>> {
        let mut query = QueryBuilder::new();

        if let Some(cn) = certname {
            query = query.equals("certname", cn);
        }
        if let Some(st) = status {
            query = query.equals("status", st);
        }

        // Order by producer_timestamp descending (newest first)
        let mut params = QueryParams::new().order_by("producer_timestamp", false);
        if let Some(l) = limit {
            params = params.limit(l);
        }

        self.query_reports_advanced(&query, params).await
    }

    /// Query reports with custom query and pagination
    pub async fn query_reports_advanced(
        &self,
        query: &QueryBuilder,
        params: QueryParams,
    ) -> Result<Vec<Report>> {
        let mut url = format!("{}/pdb/query/v4/reports", self.base_url);
        if let Some(q) = query.build() {
            url = format!("{}?{}", url, params.append_to_query_string(&q));
        } else {
            url = format!("{}{}", url, params.to_query_string());
        }
        self.get(&url).await
    }

    /// Get a specific report by hash
    pub async fn get_report(&self, hash: &str) -> Result<Option<Report>> {
        let url = format!(
            "{}/pdb/query/v4/reports/{}",
            self.base_url,
            urlencoding::encode(hash)
        );

        let response = self
            .client
            .get(&url)
            .send()
            .await
            .context("Failed to fetch report")?;

        if response.status().is_success() {
            let report = response
                .json::<Report>()
                .await
                .context("Failed to parse report response")?;
            Ok(Some(report))
        } else if response.status() == reqwest::StatusCode::NOT_FOUND {
            Ok(None)
        } else {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            anyhow::bail!("Failed to fetch report: {} - {}", status, body);
        }
    }

    // ==================== Resource Endpoints ====================

    /// Get resources for a specific node
    pub async fn get_node_resources(&self, certname: &str) -> Result<Vec<Resource>> {
        let url = format!(
            "{}/pdb/query/v4/nodes/{}/resources",
            self.base_url,
            urlencoding::encode(certname)
        );
        self.get(&url).await
    }

    /// Get resources of a specific type for a node
    pub async fn get_node_resources_by_type(
        &self,
        certname: &str,
        resource_type: &str,
    ) -> Result<Vec<Resource>> {
        let url = format!(
            "{}/pdb/query/v4/nodes/{}/resources/{}",
            self.base_url,
            urlencoding::encode(certname),
            urlencoding::encode(resource_type)
        );
        self.get(&url).await
    }

    /// Get a specific resource by type and title for a node
    pub async fn get_node_resource(
        &self,
        certname: &str,
        resource_type: &str,
        title: &str,
    ) -> Result<Option<Resource>> {
        let url = format!(
            "{}/pdb/query/v4/nodes/{}/resources/{}/{}",
            self.base_url,
            urlencoding::encode(certname),
            urlencoding::encode(resource_type),
            urlencoding::encode(title)
        );

        let response = self
            .client
            .get(&url)
            .send()
            .await
            .context("Failed to fetch resource")?;

        if response.status().is_success() {
            let resource = response
                .json::<Resource>()
                .await
                .context("Failed to parse resource response")?;
            Ok(Some(resource))
        } else if response.status() == reqwest::StatusCode::NOT_FOUND {
            Ok(None)
        } else {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            anyhow::bail!("Failed to fetch resource: {} - {}", status, body);
        }
    }

    /// Query resources across all nodes
    pub async fn query_resources(&self, query: &QueryBuilder) -> Result<Vec<Resource>> {
        self.query_resources_with_params(query, QueryParams::default())
            .await
    }

    /// Query resources with pagination
    pub async fn query_resources_with_params(
        &self,
        query: &QueryBuilder,
        params: QueryParams,
    ) -> Result<Vec<Resource>> {
        let mut url = format!("{}/pdb/query/v4/resources", self.base_url);
        if let Some(q) = query.build() {
            url = format!("{}?{}", url, params.append_to_query_string(&q));
        } else {
            url = format!("{}{}", url, params.to_query_string());
        }
        self.get(&url).await
    }

    /// Get all resources of a specific type
    pub async fn get_resources_by_type(&self, resource_type: &str) -> Result<Vec<Resource>> {
        let url = format!(
            "{}/pdb/query/v4/resources/{}",
            self.base_url,
            urlencoding::encode(resource_type)
        );
        self.get(&url).await
    }

    // ==================== Event Endpoints ====================

    /// Get events for a report
    pub async fn get_report_events(&self, report_hash: &str) -> Result<Vec<ResourceEvent>> {
        let query = QueryBuilder::new().equals("report", report_hash);
        self.query_events(&query).await
    }

    /// Query events
    pub async fn query_events(&self, query: &QueryBuilder) -> Result<Vec<ResourceEvent>> {
        self.query_events_with_params(query, QueryParams::default())
            .await
    }

    /// Query events with pagination
    pub async fn query_events_with_params(
        &self,
        query: &QueryBuilder,
        params: QueryParams,
    ) -> Result<Vec<ResourceEvent>> {
        let mut url = format!("{}/pdb/query/v4/events", self.base_url);
        if let Some(q) = query.build() {
            url = format!("{}?{}", url, params.append_to_query_string(&q));
        } else {
            url = format!("{}{}", url, params.to_query_string());
        }
        self.get(&url).await
    }

    /// Get events for a specific node
    pub async fn get_node_events(
        &self,
        certname: &str,
        params: QueryParams,
    ) -> Result<Vec<ResourceEvent>> {
        let query = QueryBuilder::new().equals("certname", certname);
        self.query_events_with_params(&query, params).await
    }

    // ==================== Catalog Endpoints ====================

    /// Get the catalog for a specific node
    pub async fn get_node_catalog(&self, certname: &str) -> Result<Option<Catalog>> {
        let url = format!(
            "{}/pdb/query/v4/catalogs/{}",
            self.base_url,
            urlencoding::encode(certname)
        );

        let response = self
            .client
            .get(&url)
            .send()
            .await
            .context("Failed to fetch catalog")?;

        if response.status().is_success() {
            let catalog = response
                .json::<Catalog>()
                .await
                .context("Failed to parse catalog response")?;
            Ok(Some(catalog))
        } else if response.status() == reqwest::StatusCode::NOT_FOUND {
            Ok(None)
        } else {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            anyhow::bail!("Failed to fetch catalog: {} - {}", status, body);
        }
    }

    /// Query catalogs
    pub async fn query_catalogs(&self, query: &QueryBuilder) -> Result<Vec<Catalog>> {
        self.query_catalogs_with_params(query, QueryParams::default())
            .await
    }

    /// Query catalogs with pagination
    pub async fn query_catalogs_with_params(
        &self,
        query: &QueryBuilder,
        params: QueryParams,
    ) -> Result<Vec<Catalog>> {
        let mut url = format!("{}/pdb/query/v4/catalogs", self.base_url);
        if let Some(q) = query.build() {
            url = format!("{}?{}", url, params.append_to_query_string(&q));
        } else {
            url = format!("{}{}", url, params.to_query_string());
        }
        self.get(&url).await
    }

    // ==================== Environment Endpoints ====================

    /// Get all environments
    pub async fn get_environments(&self) -> Result<Vec<Environment>> {
        let url = format!("{}/pdb/query/v4/environments", self.base_url);
        self.get(&url).await
    }

    /// Get a specific environment
    pub async fn get_environment(&self, name: &str) -> Result<Option<Environment>> {
        let url = format!(
            "{}/pdb/query/v4/environments/{}",
            self.base_url,
            urlencoding::encode(name)
        );

        let response = self
            .client
            .get(&url)
            .send()
            .await
            .context("Failed to fetch environment")?;

        if response.status().is_success() {
            let env = response
                .json::<Environment>()
                .await
                .context("Failed to parse environment response")?;
            Ok(Some(env))
        } else if response.status() == reqwest::StatusCode::NOT_FOUND {
            Ok(None)
        } else {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            anyhow::bail!("Failed to fetch environment: {} - {}", status, body);
        }
    }

    // ==================== Server Status Endpoints ====================

    /// Get PuppetDB server version
    pub async fn get_version(&self) -> Result<ServerVersion> {
        let url = format!("{}/pdb/meta/v1/version", self.base_url);
        self.get(&url).await
    }

    /// Get PuppetDB server status
    pub async fn get_status(&self) -> Result<serde_json::Value> {
        let url = format!("{}/status/v1/services", self.base_url);
        self.get(&url).await
    }

    /// Deactivate a node in PuppetDB
    ///
    /// This marks the node as deactivated, which means:
    /// - The node will no longer appear in queries by default
    /// - Facts, catalogs, and reports are retained for historical purposes
    /// - The node can be reactivated if it sends new data
    ///
    /// Uses the PuppetDB command API to submit a deactivate node command.
    pub async fn deactivate_node(&self, certname: &str) -> Result<()> {
        let url = format!("{}/pdb/cmd/v1", self.base_url);

        #[derive(serde::Serialize)]
        struct DeactivateCommand {
            command: &'static str,
            version: u8,
            payload: DeactivatePayload,
        }

        #[derive(serde::Serialize)]
        struct DeactivatePayload {
            certname: String,
            producer_timestamp: String,
        }

        let command = DeactivateCommand {
            command: "deactivate node",
            version: 3,
            payload: DeactivatePayload {
                certname: certname.to_string(),
                producer_timestamp: chrono::Utc::now().to_rfc3339(),
            },
        };

        debug!("PuppetDB: Deactivating node '{}' via command API", certname);

        let response = self
            .client
            .post(&url)
            .json(&command)
            .send()
            .await
            .map_err(|e| {
                error!(
                    "PuppetDB ERROR: Failed to deactivate node '{}': {}",
                    certname, e
                );
                anyhow::anyhow!("Failed to send deactivate command: {}", e)
            })?;

        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_else(|_| String::new());
            error!(
                "PuppetDB ERROR: Deactivate node failed with status {}: {}",
                status, body
            );
            anyhow::bail!("Failed to deactivate node: {} - {}", status, body);
        }

        info!("PuppetDB: Successfully deactivated node '{}'", certname);
        Ok(())
    }

    // ==================== Helper Methods ====================

    /// Internal GET request handler
    async fn get<T: DeserializeOwned>(&self, url: &str) -> Result<T> {
        debug!("PuppetDB: Sending GET request to {}", url);
        let response = self.client.get(url).send().await.map_err(|e| {
            // Log detailed error information
            error!("PuppetDB ERROR: HTTP request failed to {}: {}", url, e);
            error!(
                "PuppetDB ERROR: Error flags - is_connect: {}, is_timeout: {}, is_request: {}",
                e.is_connect(),
                e.is_timeout(),
                e.is_request()
            );

            // Provide helpful messages based on error type
            if e.is_connect() {
                error!("PuppetDB ERROR: Connection failed. Check:");
                error!("  - PuppetDB URL is correct and reachable");
                error!("  - Network/firewall allows connection to PuppetDB port");
                error!("  - SSL certificates are valid and trusted");
            }
            if e.is_timeout() {
                error!("PuppetDB ERROR: Request timed out. Check:");
                error!("  - PuppetDB server is responsive");
                error!("  - Network latency is acceptable");
                error!("  - Consider increasing puppetdb.timeout setting");
            }

            // Walk through error chain for root cause
            if let Some(source) = e.source() {
                error!("PuppetDB ERROR: Underlying cause: {}", source);
                let mut current: &dyn StdError = source;
                while let Some(next) = current.source() {
                    error!("PuppetDB ERROR: Caused by: {}", next);
                    current = next;
                }

                // Check for common SSL errors
                let error_str = format!("{}", source);
                if error_str.contains("UnknownIssuer") {
                    error!("PuppetDB SSL ERROR: Server certificate not trusted!");
                    error!("  - Verify puppetdb.ssl.ca_path points to correct CA certificate");
                    error!("  - Ensure CA certificate matches the one that signed PuppetDB's cert");
                } else if error_str.contains("certificate") || error_str.contains("Certificate") {
                    error!("PuppetDB SSL ERROR: Certificate validation failed");
                    error!("  - Check SSL certificate paths in configuration");
                    error!("  - Verify certificates are in PEM format");
                    error!("  - Ensure certificates are not expired");
                }
            }
            anyhow::anyhow!("Failed to send request to {}: {}", url, e)
        })?;

        self.handle_response(response).await
    }

    /// Like [`get`], but also captures the `X-Records` total-count header that
    /// PuppetDB returns when a query is issued with `include_total=true`.
    async fn get_paginated<T: DeserializeOwned>(&self, url: &str) -> Result<PaginatedResponse<T>> {
        debug!("PuppetDB: Sending paginated GET request to {}", url);
        let response = self
            .client
            .get(url)
            .send()
            .await
            .map_err(|e| anyhow::anyhow!("Failed to send request to {}: {}", url, e))?;

        let total = response
            .headers()
            .get("X-Records")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse().ok());

        let data = self.handle_response(response).await?;
        Ok(PaginatedResponse { data, total })
    }

    /// Handle HTTP response and parse JSON
    async fn handle_response<T: DeserializeOwned>(&self, response: reqwest::Response) -> Result<T> {
        let status = response.status();

        if status.is_success() {
            let body = response
                .text()
                .await
                .context("Failed to read response body")?;
            serde_json::from_str::<T>(&body).with_context(|| {
                // Truncate body for logging if too long
                let truncated = if body.len() > 500 {
                    format!("{}... (truncated)", &body[..500])
                } else {
                    body
                };
                format!("Failed to parse response JSON: {}", truncated)
            })
        } else {
            let body = response.text().await.unwrap_or_default();
            anyhow::bail!("Request failed with status {}: {}", status, body);
        }
    }
}

/// PQL query request body
#[derive(Serialize)]
struct PqlQuery {
    query: String,
}

/// Fact path for structured facts
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FactPath {
    pub path: Vec<String>,
    #[serde(rename = "type")]
    pub fact_type: String,
}

/// Fact content for structured facts
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FactContent {
    pub certname: String,
    pub path: Vec<String>,
    pub value: serde_json::Value,
    pub environment: Option<String>,
}

/// Environment from PuppetDB
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Environment {
    pub name: String,
}

/// Server version information
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerVersion {
    pub version: String,
}

#[cfg(test)]
mod tests {
    #[test]
    fn category_parse_and_ast() {
        use super::{category_ast, NodeCategory};
        assert_eq!(NodeCategory::parse("healthy"), Some(NodeCategory::Healthy));
        assert_eq!(NodeCategory::parse("bogus"), None);
        let t = "2026-01-01T00:00:00+00:00";
        assert_eq!(
            category_ast(NodeCategory::Failed, t),
            "[\"=\",\"latest_report_status\",\"failed\"]"
        );
        for c in [
            NodeCategory::Healthy,
            NodeCategory::Warning,
            NodeCategory::Unreported,
        ] {
            let ast = category_ast(c, t);
            assert!(ast.contains(t));
            assert!(
                serde_json::from_str::<serde_json::Value>(&ast).is_ok(),
                "{ast}"
            );
        }
    }

    use super::*;

    #[test]
    fn test_client_url_construction() {
        let config = PuppetDbConfig {
            url: "http://localhost:8081/".to_string(),
            timeout_secs: 30,
            ssl_verify: true,
            ssl_cert: None,
            ssl_key: None,
            ssl_ca: None,
            ssl: None,
        };

        let client = PuppetDbClient::new(&config).unwrap();
        assert_eq!(client.base_url, "http://localhost:8081");
    }

    #[test]
    fn test_query_builder_single_condition() {
        let query = QueryBuilder::new().equals("certname", "node1.example.com");
        assert_eq!(
            query.build(),
            Some("query=[\"=\",\"certname\",\"node1.example.com\"]".to_string())
        );
    }

    #[test]
    fn test_query_builder_multiple_conditions() {
        let query = QueryBuilder::new()
            .equals("certname", "node1.example.com")
            .equals("status", "changed");
        assert_eq!(
            query.build(),
            Some("query=[\"and\",[\"=\",\"certname\",\"node1.example.com\"],[\"=\",\"status\",\"changed\"]]".to_string())
        );
    }

    #[test]
    fn test_query_builder_regex() {
        let query = QueryBuilder::new().matches("certname", ".*\\.example\\.com");
        assert_eq!(
            query.build(),
            Some("query=[\"~\",\"certname\",\".*\\.example\\.com\"]".to_string())
        );
    }

    #[test]
    fn test_query_builder_in_array() {
        let query = QueryBuilder::new().in_array("status", &["changed", "failed"]);
        assert_eq!(
            query.build(),
            Some("query=[\"in\",\"status\", [\"array\",\"changed\",\"failed\"]]".to_string())
        );
    }

    #[test]
    fn test_query_builder_empty() {
        let query = QueryBuilder::new();
        assert_eq!(query.build(), None);
    }

    #[test]
    fn test_query_params_construction() {
        let params = QueryParams::new()
            .limit(10)
            .offset(20)
            .order_by("timestamp", false);

        let qs = params.to_query_string();
        assert!(qs.contains("limit=10"));
        assert!(qs.contains("offset=20"));
        assert!(qs.contains("order_by="));
    }

    #[test]
    fn test_query_params_empty() {
        let params = QueryParams::new();
        assert_eq!(params.to_query_string(), "");
    }

    #[test]
    fn test_query_params_append() {
        let params = QueryParams::new().limit(10);
        let result = params.append_to_query_string("query=[\"=\",\"certname\",\"node1\"]");
        assert!(result.contains("query="));
        assert!(result.contains("limit=10"));
    }
}
