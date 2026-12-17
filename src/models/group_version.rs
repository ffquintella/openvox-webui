//! Version history of node groups

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::NodeGroup;

/// One field that differs between two versions of a group.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FieldChange {
    pub field: String,
    pub before: serde_json::Value,
    pub after: serde_json::Value,
}

/// A recorded version of a node group.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroupVersion {
    pub id: Uuid,
    pub group_id: Uuid,
    /// 1-based, increasing per group
    pub version: i64,
    /// create, update, delete, add_rule, delete_rule, pin, unpin, restore, baseline
    pub action: String,
    /// What changed relative to the previous version
    pub changes: Vec<FieldChange>,
    pub user_id: Option<Uuid>,
    pub username: Option<String>,
    /// For a restore: the version whose content was re-applied
    pub restored_from: Option<i64>,
    pub created_at: DateTime<Utc>,
    /// Full state of the group right after this change (omitted in lists)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<NodeGroup>,
}

/// Comparable view of a group: no ids, rules as sorted text, pinned nodes sorted.
fn view(group: &NodeGroup) -> serde_json::Map<String, serde_json::Value> {
    let mut map = match serde_json::to_value(group) {
        Ok(serde_json::Value::Object(m)) => m,
        _ => serde_json::Map::new(),
    };
    map.remove("id");
    map.remove("organization_id");
    let mut rules: Vec<String> = group
        .rules
        .iter()
        .map(|r| {
            let op = serde_json::to_value(r.operator)
                .ok()
                .and_then(|v| v.as_str().map(String::from))
                .unwrap_or_default();
            format!("{} {} {}", r.fact_path, op, r.value)
        })
        .collect();
    rules.sort();
    map.insert("rules".into(), serde_json::json!(rules));
    let mut pinned = group.pinned_nodes.clone();
    pinned.sort();
    map.insert("pinned_nodes".into(), serde_json::json!(pinned));
    map
}

/// Field-level differences between two group states. `None` means "absent".
pub fn diff_groups(before: Option<&NodeGroup>, after: Option<&NodeGroup>) -> Vec<FieldChange> {
    let b = before.map(view).unwrap_or_default();
    let a = after.map(view).unwrap_or_default();
    let mut keys: Vec<&String> = b.keys().chain(a.keys()).collect();
    keys.sort();
    keys.dedup();
    keys.into_iter()
        .filter_map(|k| {
            let bv = b.get(k).cloned().unwrap_or(serde_json::Value::Null);
            let av = a.get(k).cloned().unwrap_or(serde_json::Value::Null);
            (bv != av).then(|| FieldChange {
                field: k.clone(),
                before: bv,
                after: av,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ClassificationRule, RuleOperator};

    fn group() -> NodeGroup {
        serde_json::from_value(serde_json::json!({
            "id": Uuid::new_v4(), "name": "g", "description": null, "parent_id": null,
            "environment": null, "rule_match_type": "all", "classes": {}, "variables": {},
            "rules": [], "pinned_nodes": []
        }))
        .unwrap()
    }

    #[test]
    fn identical_groups_have_no_changes() {
        let g = group();
        assert!(diff_groups(Some(&g), Some(&g.clone())).is_empty());
    }

    #[test]
    fn reports_changed_fields_rules_and_pins() {
        let before = group();
        let mut after = before.clone();
        after.name = "renamed".into();
        after.pinned_nodes.push("a.example".into());
        after.rules.push(ClassificationRule {
            id: Uuid::new_v4(),
            fact_path: "os.family".into(),
            operator: RuleOperator::Equals,
            value: serde_json::json!("RedHat"),
        });
        let fields: Vec<String> = diff_groups(Some(&before), Some(&after))
            .into_iter()
            .map(|c| c.field)
            .collect();
        assert_eq!(fields, vec!["name", "pinned_nodes", "rules"]);
    }

    #[test]
    fn rule_ids_are_ignored() {
        let mut a = group();
        let rule = |id| ClassificationRule {
            id,
            fact_path: "x".into(),
            operator: RuleOperator::Equals,
            value: serde_json::json!(1),
        };
        a.rules.push(rule(Uuid::new_v4()));
        let mut b = a.clone();
        b.rules = vec![rule(Uuid::new_v4())];
        assert!(diff_groups(Some(&a), Some(&b)).is_empty());
    }
}
