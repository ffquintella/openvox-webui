//! Node data model

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Represents a node in the infrastructure
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Node {
    /// Certificate name (unique identifier)
    pub certname: String,

    /// Whether the node is deactivated
    pub deactivated: Option<DateTime<Utc>>,

    /// Whether the node catalog has expired
    pub expired: Option<DateTime<Utc>>,

    /// Timestamp of the most recent catalog
    pub catalog_timestamp: Option<DateTime<Utc>>,

    /// Timestamp of the most recent facts
    pub facts_timestamp: Option<DateTime<Utc>>,

    /// Timestamp of the most recent report
    pub report_timestamp: Option<DateTime<Utc>>,

    /// Environment the node belongs to
    pub catalog_environment: Option<String>,

    /// Environment from facts
    pub facts_environment: Option<String>,

    /// Environment from report
    pub report_environment: Option<String>,

    /// Latest report status
    pub latest_report_status: Option<String>,

    /// Whether the latest report has corrective changes
    pub latest_report_corrective_change: Option<bool>,

    /// Whether the node is cached
    pub cached_catalog_status: Option<String>,
}

/// Node summary for listing
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeSummary {
    pub certname: String,
    pub status: NodeStatus,
    pub last_report: Option<DateTime<Utc>>,
    pub environment: Option<String>,
}

/// Status of a node
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NodeStatus {
    Changed,
    Unchanged,
    Failed,
    Unreported,
    Unknown,
}

impl From<Option<&str>> for NodeStatus {
    fn from(s: Option<&str>) -> Self {
        match s {
            Some("changed") => NodeStatus::Changed,
            Some("unchanged") => NodeStatus::Unchanged,
            Some("failed") => NodeStatus::Failed,
            Some("unreported") => NodeStatus::Unreported,
            _ => NodeStatus::Unknown,
        }
    }
}

/// Hours without a report after which a node is flagged `warning`.
pub const HEALTH_WARNING_HOURS: i64 = 6;
/// Hours without a report after which a node is flagged `critical`.
pub const HEALTH_CRITICAL_HOURS: i64 = 24;

/// Health bucket of a node. Mirrors the dashboard's per-node health logic and
/// the aggregate counts in `NodeStats::by_health`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NodeHealth {
    Healthy,
    Warning,
    Critical,
    Unknown,
}

impl Node {
    /// Classify the node's health and explain why, relative to `now`.
    ///
    /// Precedence: no report -> unknown; report older than 24h -> critical;
    /// 6-24h -> warning; otherwise by `latest_report_status`.
    pub fn health_with_reason(&self, now: DateTime<Utc>) -> (NodeHealth, String) {
        let Some(ts) = self.report_timestamp else {
            return (
                NodeHealth::Unknown,
                "No report has ever been received from this node".to_string(),
            );
        };

        let age = now.signed_duration_since(ts);
        let age_text = format_age(age);
        let failed = self.latest_report_status.as_deref() == Some("failed");
        let failed_note = if failed {
            "; the last run also failed"
        } else {
            ""
        };

        if age > chrono::Duration::hours(HEALTH_CRITICAL_HOURS) {
            return (
                NodeHealth::Critical,
                format!(
                    "Last report was {age_text} ago (over the {HEALTH_CRITICAL_HOURS}h threshold){failed_note}"
                ),
            );
        }
        if age > chrono::Duration::hours(HEALTH_WARNING_HOURS) {
            return (
                NodeHealth::Warning,
                format!(
                    "Last report was {age_text} ago (over the {HEALTH_WARNING_HOURS}h threshold){failed_note}"
                ),
            );
        }

        match self.latest_report_status.as_deref() {
            Some("failed") => (
                NodeHealth::Critical,
                "The last Puppet run failed".to_string(),
            ),
            Some("changed") => (
                NodeHealth::Healthy,
                "Last run applied changes successfully".to_string(),
            ),
            Some("unchanged") => (
                NodeHealth::Healthy,
                "Last run completed with no changes".to_string(),
            ),
            Some(other) => (
                NodeHealth::Unknown,
                format!("Latest report status is '{other}', which is not a known run result"),
            ),
            None => (
                NodeHealth::Unknown,
                "A report was received but it has no status".to_string(),
            ),
        }
    }
}

fn format_age(age: chrono::Duration) -> String {
    let hours = age.num_hours().max(0);
    if hours >= 48 {
        format!("{}d {}h", hours / 24, hours % 24)
    } else if hours >= 1 {
        format!("{}h {}m", hours, age.num_minutes() % 60)
    } else {
        format!("{}m", age.num_minutes().max(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_node_status_from_string() {
        assert_eq!(NodeStatus::from(Some("changed")), NodeStatus::Changed);
        assert_eq!(NodeStatus::from(Some("failed")), NodeStatus::Failed);
        assert_eq!(NodeStatus::from(None), NodeStatus::Unknown);
    }

    #[test]
    fn test_node_default() {
        let node = Node::default();
        assert!(node.certname.is_empty());
        assert!(node.deactivated.is_none());
    }

    fn node_at(hours_ago: i64, status: Option<&str>) -> (Node, DateTime<Utc>) {
        let now = Utc::now();
        let node = Node {
            certname: "n1".into(),
            report_timestamp: Some(now - chrono::Duration::hours(hours_ago)),
            latest_report_status: status.map(String::from),
            ..Default::default()
        };
        (node, now)
    }

    #[test]
    fn test_health_no_report_is_unknown() {
        let (h, why) = Node::default().health_with_reason(Utc::now());
        assert_eq!(h, NodeHealth::Unknown);
        assert!(why.contains("No report"));
    }

    #[test]
    fn test_health_recent_statuses() {
        let (n, now) = node_at(1, Some("unchanged"));
        assert_eq!(n.health_with_reason(now).0, NodeHealth::Healthy);
        let (n, now) = node_at(1, Some("changed"));
        assert_eq!(n.health_with_reason(now).0, NodeHealth::Healthy);
        let (n, now) = node_at(1, Some("failed"));
        assert_eq!(n.health_with_reason(now).0, NodeHealth::Critical);
        let (n, now) = node_at(1, None);
        assert_eq!(n.health_with_reason(now).0, NodeHealth::Unknown);
    }

    #[test]
    fn test_health_stale_reports() {
        let (n, now) = node_at(8, Some("unchanged"));
        let (h, why) = n.health_with_reason(now);
        assert_eq!(h, NodeHealth::Warning);
        assert!(why.contains("6h threshold"));
        let (n, now) = node_at(30, Some("failed"));
        let (h, why) = n.health_with_reason(now);
        assert_eq!(h, NodeHealth::Critical);
        assert!(why.contains("also failed"));
    }
}
