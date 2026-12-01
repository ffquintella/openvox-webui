//! Bootstrap API endpoints for node enrollment
//!
//! Provides PUBLIC endpoints for downloading bootstrap scripts
//! that configure new Puppet agents to connect to the infrastructure.
//!
//! These endpoints are intentionally public (no authentication required)
//! so that new nodes can easily download and run the bootstrap script.

use axum::{
    extract::{Query, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde::{Deserialize, Serialize};

use crate::config::{
    normalize_openvox_version, NodeBootstrapConfig, DEFAULT_OPENVOX_VERSION,
    SUPPORTED_OPENVOX_VERSIONS,
};
use crate::AppState;

/// Query parameters accepted by the bootstrap script endpoints
#[derive(Debug, Deserialize, Default)]
pub struct ScriptQuery {
    /// OpenVox major release to install (`8` or `9`); overrides the configured default
    pub version: Option<String>,
}

/// Pick the OpenVox major release for a script download: the `?version=`
/// query parameter, else the configured value, else the default (9).
fn resolve_openvox_version(
    query: &ScriptQuery,
    config: Option<&NodeBootstrapConfig>,
) -> Result<String, (StatusCode, String)> {
    if let Some(requested) = query.version.as_deref() {
        return normalize_openvox_version(requested).ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                format!(
                    "Unsupported OpenVox version '{}'. Supported versions: {}",
                    requested,
                    SUPPORTED_OPENVOX_VERSIONS.join(", ")
                ),
            )
        });
    }
    Ok(config
        .and_then(|c| normalize_openvox_version(&c.openvox_version))
        .unwrap_or_else(|| DEFAULT_OPENVOX_VERSION.to_string()))
}

/// Public routes (no authentication required)
pub fn public_routes() -> Router<AppState> {
    Router::new()
        .route("/config", get(get_bootstrap_config))
        .route("/script", get(get_bootstrap_script))
        .route("/windows-script", get(get_windows_bootstrap_script))
}

/// Response containing bootstrap configuration
#[derive(Debug, Serialize)]
pub struct BootstrapConfigResponse {
    /// OpenVox Server URL that agents will connect to
    pub openvox_server_url: Option<String>,
    /// Custom repository base URL for packages
    pub repository_base_url: Option<String>,
    /// Package name to install
    pub agent_package_name: String,
    /// Default OpenVox major release installed by the scripts ("8" or "9")
    pub openvox_version: String,
    /// OpenVox major releases a script download can select with `?version=`
    pub supported_openvox_versions: Vec<String>,
    /// WebUI URL (for display in instructions)
    pub webui_url: String,
}

/// GET /api/v1/bootstrap/config
///
/// Returns bootstrap configuration as JSON.
/// This is useful for the frontend to display configuration details.
pub async fn get_bootstrap_config(State(state): State<AppState>) -> Json<BootstrapConfigResponse> {
    let config = state.config.node_bootstrap.as_ref();

    // Build webui_url from server config
    let protocol = if state.config.server.tls.is_some() {
        "https"
    } else {
        "http"
    };
    let webui_url = format!(
        "{}://{}:{}",
        protocol, state.config.server.host, state.config.server.port
    );

    Json(BootstrapConfigResponse {
        openvox_server_url: config.and_then(|c| c.openvox_server_url.clone()),
        repository_base_url: config.and_then(|c| c.repository_base_url.clone()),
        agent_package_name: config
            .map(|c| c.agent_package_name.clone())
            .unwrap_or_else(|| "openvox-agent".to_string()),
        openvox_version: config
            .and_then(|c| normalize_openvox_version(&c.openvox_version))
            .unwrap_or_else(|| DEFAULT_OPENVOX_VERSION.to_string()),
        supported_openvox_versions: SUPPORTED_OPENVOX_VERSIONS
            .iter()
            .map(|v| v.to_string())
            .collect(),
        webui_url,
    })
}

/// GET /api/v1/bootstrap/script
///
/// Returns a dynamically generated bootstrap shell script.
/// The script will detect the OS and install/configure the OpenVox agent.
/// Installs OpenVox 9 unless configured otherwise; `?version=8` selects OpenVox 8.
pub async fn get_bootstrap_script(
    State(state): State<AppState>,
    Query(query): Query<ScriptQuery>,
) -> Response {
    let config = state.config.node_bootstrap.as_ref();
    let version = match resolve_openvox_version(&query, config) {
        Ok(v) => v,
        Err(err) => return err.into_response(),
    };

    // Keep the placeholder if not configured - the script will show an error
    let openvox_server = config
        .and_then(|c| c.openvox_server_url.clone())
        .unwrap_or_default();

    let repo_url = config
        .and_then(|c| c.repository_base_url.clone())
        .unwrap_or_default();

    let package_name = config
        .map(|c| c.agent_package_name.clone())
        .unwrap_or_else(|| "openvox-agent".to_string());

    let script = generate_bootstrap_script(&openvox_server, &repo_url, &package_name, &version);

    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/x-shellscript; charset=utf-8"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"bootstrap-openvox-agent.sh\"",
            ),
        ],
        script,
    )
        .into_response()
}

/// GET /api/v1/bootstrap/windows-script
///
/// Returns a dynamically generated PowerShell bootstrap script for Windows.
/// The script downloads and installs the OpenVox agent MSI package.
/// Installs OpenVox 9 unless configured otherwise; `?version=8` selects OpenVox 8.
pub async fn get_windows_bootstrap_script(
    State(state): State<AppState>,
    Query(query): Query<ScriptQuery>,
) -> Response {
    let config = state.config.node_bootstrap.as_ref();
    let version = match resolve_openvox_version(&query, config) {
        Ok(v) => v,
        Err(err) => return err.into_response(),
    };

    let openvox_server = config
        .and_then(|c| c.openvox_server_url.clone())
        .unwrap_or_default();

    let package_name = config
        .map(|c| c.agent_package_name.clone())
        .unwrap_or_else(|| "openvox-agent".to_string());

    let script = generate_windows_bootstrap_script(&openvox_server, &package_name, &version);

    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"bootstrap-openvox-agent.ps1\"",
            ),
        ],
        script,
    )
        .into_response()
}

/// Generate the bootstrap script with configuration values injected
fn generate_bootstrap_script(
    openvox_server: &str,
    repo_url: &str,
    package_name: &str,
    openvox_version: &str,
) -> String {
    let script_template = include_str!("../../scripts/bootstrap-agent.sh");

    script_template
        .replace("{{OPENVOX_SERVER}}", openvox_server)
        .replace("{{REPO_BASE_URL}}", repo_url)
        .replace("{{PACKAGE_NAME}}", package_name)
        .replace("{{OPENVOX_VERSION}}", openvox_version)
}

/// Generate the Windows PowerShell bootstrap script with configuration values injected
fn generate_windows_bootstrap_script(
    openvox_server: &str,
    package_name: &str,
    openvox_version: &str,
) -> String {
    let script_template = include_str!("../../scripts/bootstrap-agent.ps1");

    script_template
        .replace("{{OPENVOX_SERVER}}", openvox_server)
        .replace("{{PACKAGE_NAME}}", package_name)
        .replace("{{OPENVOX_VERSION}}", openvox_version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_generate_bootstrap_script_replaces_placeholders() {
        let script = generate_bootstrap_script(
            "openvox.example.com",
            "https://yum.example.com/openvox",
            "openvox-agent",
            "9",
        );

        assert!(script.contains("openvox.example.com"));
        assert!(script.contains("https://yum.example.com/openvox"));
        assert!(script.contains("openvox-agent"));
        assert!(!script.contains("{{OPENVOX_SERVER}}"));
        assert!(!script.contains("{{REPO_BASE_URL}}"));
        assert!(!script.contains("{{PACKAGE_NAME}}"));
        assert!(!script.contains("{{OPENVOX_VERSION}}"));
        assert!(script.contains("OPENVOX_VERSION=\"9\""));
    }

    #[test]
    fn test_shell_script_version_is_selectable_and_not_hardcoded() {
        let script = generate_bootstrap_script("openvox.example.com", "", "openvox-agent", "8");

        assert!(script.contains("OPENVOX_VERSION=\"8\""));
        // Repository paths and release packages follow the chosen release
        assert!(script.contains("https://yum.voxpupuli.org/openvox${OPENVOX_VERSION}"));
        assert!(script.contains("openvox${OPENVOX_VERSION}-release-${dist_id}.deb"));
        assert!(script.contains("Components: openvox${OPENVOX_VERSION}"));
        assert!(!script.contains("voxpupuli.org/openvox8\""));
        assert!(script.contains("--openvox-version"));
        // The unconfigured-placeholder guard survives substitution
        assert!(script.contains(r#"local placeholder="{{OPENVOX_VERSION""#));
    }

    #[test]
    fn test_generate_windows_bootstrap_script_replaces_placeholders() {
        let script = generate_windows_bootstrap_script("openvox.example.com", "openvox-agent", "9");

        assert!(script.contains("openvox.example.com"));
        assert!(script.contains("openvox-agent"));
        assert!(!script.contains("{{OPENVOX_SERVER}}"));
        assert!(!script.contains("{{PACKAGE_NAME}}"));
        assert!(!script.contains("{{OPENVOX_VERSION}}"));
        assert!(script.contains(r#"$OPENVOX_VERSION = "9""#));
    }

    #[test]
    fn test_windows_script_version_is_selectable() {
        let script = generate_windows_bootstrap_script("openvox.example.com", "openvox-agent", "8");

        assert!(script.contains(r#"$OPENVOX_VERSION = "8""#));
        assert!(script.contains("[string]$OpenVoxVersion"));
        assert!(script.contains(r#"windows/openvox$requested"#));
        assert!(!script.contains("windows/openvox8\""));
    }

    #[test]
    fn test_resolve_openvox_version() {
        let none = ScriptQuery::default();
        assert_eq!(resolve_openvox_version(&none, None).unwrap(), "9");

        let cfg = NodeBootstrapConfig {
            openvox_version: "8".to_string(),
            ..Default::default()
        };
        assert_eq!(resolve_openvox_version(&none, Some(&cfg)).unwrap(), "8");

        let q = ScriptQuery {
            version: Some("v9".to_string()),
        };
        assert_eq!(resolve_openvox_version(&q, Some(&cfg)).unwrap(), "9");

        let bad = ScriptQuery {
            version: Some("7".to_string()),
        };
        assert!(resolve_openvox_version(&bad, None).is_err());
    }

    #[test]
    fn test_windows_script_config_guard_survives_substitution() {
        // Regression: the "not configured" guard must use a sentinel that is NOT
        // itself rewritten by placeholder substitution. Otherwise a configured
        // server turns the guard into `$OPENVOX_SERVER -eq "<server>"`, which is
        // always true and falsely reports the server as unconfigured.
        let script = generate_windows_bootstrap_script("openvox.example.com", "openvox-agent", "9");

        // The split sentinel must survive substitution intact.
        assert!(script.contains(r#""{{OPENVOX_SERVER" + "}}""#));
        // The guard must not compare against the injected server value.
        assert!(!script.contains(r#"-eq "openvox.example.com""#));
    }

    #[test]
    fn test_windows_script_registers_agent_as_automatic_service() {
        // Regression: the Windows bootstrap must leave the node checking in
        // unattended. That requires the service to be registered, set to start
        // automatically, actually started, and verified as Running.
        let script = generate_windows_bootstrap_script("openvox.example.com", "openvox-agent", "9");

        assert!(script.contains("PUPPET_AGENT_STARTUP_MODE=Automatic"));
        // Startup type is re-asserted after install, since an upgrade over an
        // existing install does not reset a Manual/Disabled service.
        assert!(script.contains("sc.exe config $ServiceName start= auto"));
        assert!(script.contains("Start-PuppetServiceAndWait"));
        // A missing service must be repaired rather than silently skipped.
        assert!(script.contains("Repair-PuppetServiceRegistration"));
        // Reboot-pending exit codes are successes, not aborts.
        assert!(script.contains("3010"));
        assert!(script.contains("1641"));
    }

    #[test]
    fn test_windows_script_writes_conf_to_programdata_confdir() {
        // Regression: on Windows the confdir is %PROGRAMDATA%\PuppetLabs\puppet\etc.
        // Writing under the install directory produced a puppet.conf the agent
        // never read, so the server and runinterval had no effect.
        let script = generate_windows_bootstrap_script("openvox.example.com", "openvox-agent", "9");

        assert!(script.contains(r#"Join-Path $env:ProgramData "PuppetLabs\puppet\etc""#));
        // The unattended run interval must be configured, like the Linux script.
        assert!(script.contains("runinterval = $PUPPET_RUNINTERVAL"));
    }
}
