//! Version history repository for node groups

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::models::{diff_groups, FieldChange, GroupVersion, NodeGroup};

#[derive(Debug, sqlx::FromRow)]
struct VersionRow {
    id: String,
    group_id: String,
    version: i64,
    action: String,
    snapshot: String,
    changes: String,
    user_id: Option<String>,
    username: Option<String>,
    restored_from: Option<i64>,
    created_at: String,
}

/// Who made a change.
pub struct Actor<'a> {
    pub user_id: Option<Uuid>,
    pub username: Option<&'a str>,
}

pub struct GroupVersionRepository<'a> {
    pool: &'a SqlitePool,
}

impl<'a> GroupVersionRepository<'a> {
    pub fn new(pool: &'a SqlitePool) -> Self {
        Self { pool }
    }

    /// Record the result of a change.
    ///
    /// `before` is the group as it was before the change (None for create) and
    /// `after` the group afterwards (None for delete). When the group has no
    /// history yet, `before` is stored first as a baseline version so the first
    /// change can be diffed and undone. A change that alters nothing is skipped.
    /// Returns the new version number, if one was written.
    #[allow(clippy::too_many_arguments)]
    pub async fn record(
        &self,
        organization_id: Uuid,
        group_id: Uuid,
        action: &str,
        actor: &Actor<'_>,
        before: Option<&NodeGroup>,
        after: Option<&NodeGroup>,
        restored_from: Option<i64>,
    ) -> Result<Option<i64>> {
        let latest = self.latest_snapshot(group_id).await?;
        let previous = latest.as_ref().or(before);

        if latest.is_none() {
            if let Some(b) = before {
                self.insert(
                    organization_id,
                    group_id,
                    "baseline",
                    &Actor {
                        user_id: None,
                        username: None,
                    },
                    b,
                    &[],
                    None,
                )
                .await?;
            }
        }

        // A deletion keeps the last state as its snapshot.
        let snapshot = match (after, before.or(previous)) {
            (Some(a), _) => a,
            (None, Some(b)) => b,
            (None, None) => return Ok(None),
        };
        let changes = if after.is_some() {
            diff_groups(previous, after)
        } else {
            Vec::new()
        };
        if after.is_some() && changes.is_empty() && action != "restore" {
            return Ok(None);
        }
        let v = self
            .insert(
                organization_id,
                group_id,
                action,
                actor,
                snapshot,
                &changes,
                restored_from,
            )
            .await?;
        Ok(Some(v))
    }

    #[allow(clippy::too_many_arguments)]
    async fn insert(
        &self,
        organization_id: Uuid,
        group_id: Uuid,
        action: &str,
        actor: &Actor<'_>,
        snapshot: &NodeGroup,
        changes: &[FieldChange],
        restored_from: Option<i64>,
    ) -> Result<i64> {
        let row: (i64,) = sqlx::query_as(
            r#"
            INSERT INTO group_versions
                (id, organization_id, group_id, version, action, snapshot, changes,
                 user_id, username, restored_from, created_at)
            VALUES (?, ?, ?,
                    (SELECT COALESCE(MAX(version), 0) + 1 FROM group_versions WHERE group_id = ?),
                    ?, ?, ?, ?, ?, ?, ?)
            RETURNING version
            "#,
        )
        .bind(Uuid::new_v4().to_string())
        .bind(organization_id.to_string())
        .bind(group_id.to_string())
        .bind(group_id.to_string())
        .bind(action)
        .bind(serde_json::to_string(snapshot)?)
        .bind(serde_json::to_string(changes)?)
        .bind(actor.user_id.map(|u| u.to_string()))
        .bind(actor.username)
        .bind(restored_from)
        .bind(Utc::now().to_rfc3339())
        .fetch_one(self.pool)
        .await
        .context("Failed to record group version")?;
        Ok(row.0)
    }

    async fn latest_snapshot(&self, group_id: Uuid) -> Result<Option<NodeGroup>> {
        let row: Option<(String,)> = sqlx::query_as(
            "SELECT snapshot FROM group_versions WHERE group_id = ? ORDER BY version DESC LIMIT 1",
        )
        .bind(group_id.to_string())
        .fetch_optional(self.pool)
        .await
        .context("Failed to read latest group version")?;
        Ok(match row {
            Some((s,)) => Some(serde_json::from_str(&s).context("Corrupt group snapshot")?),
            None => None,
        })
    }

    /// Versions of a group, newest first, without snapshots.
    pub async fn list(&self, organization_id: Uuid, group_id: Uuid) -> Result<Vec<GroupVersion>> {
        let rows = sqlx::query_as::<_, VersionRow>(
            r#"
            SELECT id, group_id, version, action, '' AS snapshot, changes, user_id, username,
                   restored_from, created_at
            FROM group_versions
            WHERE organization_id = ? AND group_id = ?
            ORDER BY version DESC
            "#,
        )
        .bind(organization_id.to_string())
        .bind(group_id.to_string())
        .fetch_all(self.pool)
        .await
        .context("Failed to list group versions")?;
        Ok(rows.into_iter().map(|r| to_version(r, false)).collect())
    }

    /// One version with its full snapshot.
    pub async fn get(
        &self,
        organization_id: Uuid,
        group_id: Uuid,
        version: i64,
    ) -> Result<Option<GroupVersion>> {
        let row = sqlx::query_as::<_, VersionRow>(
            r#"
            SELECT id, group_id, version, action, snapshot, changes, user_id, username,
                   restored_from, created_at
            FROM group_versions
            WHERE organization_id = ? AND group_id = ? AND version = ?
            "#,
        )
        .bind(organization_id.to_string())
        .bind(group_id.to_string())
        .bind(version)
        .fetch_optional(self.pool)
        .await
        .context("Failed to read group version")?;
        Ok(row.map(|r| to_version(r, true)))
    }
}

fn to_version(row: VersionRow, with_snapshot: bool) -> GroupVersion {
    GroupVersion {
        id: Uuid::parse_str(&row.id).unwrap_or_else(|_| Uuid::nil()),
        group_id: Uuid::parse_str(&row.group_id).unwrap_or_else(|_| Uuid::nil()),
        version: row.version,
        action: row.action,
        changes: serde_json::from_str(&row.changes).unwrap_or_default(),
        user_id: row.user_id.as_deref().and_then(|s| Uuid::parse_str(s).ok()),
        username: row.username,
        restored_from: row.restored_from,
        created_at: DateTime::parse_from_rfc3339(&row.created_at)
            .map(|d| d.with_timezone(&Utc))
            .unwrap_or_else(|_| Utc::now()),
        snapshot: if with_snapshot {
            serde_json::from_str(&row.snapshot).ok()
        } else {
            None
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::repository::GroupRepository;
    use crate::models::{CreateGroupRequest, CreateRuleRequest, RuleOperator, UpdateGroupRequest};
    use sqlx::sqlite::SqlitePoolOptions;

    async fn pool() -> (SqlitePool, Uuid) {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        let org: (String,) = sqlx::query_as("SELECT id FROM organizations LIMIT 1")
            .fetch_one(&pool)
            .await
            .unwrap();
        (pool, Uuid::parse_str(&org.0).unwrap())
    }

    #[tokio::test]
    async fn records_history_and_restores_an_earlier_version() {
        let (pool, org) = pool().await;
        let groups = GroupRepository::new(&pool);
        let versions = GroupVersionRepository::new(&pool);
        let actor = Actor {
            user_id: None,
            username: Some("ana"),
        };

        let created = groups
            .create(
                org,
                &CreateGroupRequest {
                    name: "web".into(),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        versions
            .record(
                org,
                created.id,
                "create",
                &actor,
                None,
                Some(&created),
                None,
            )
            .await
            .unwrap();

        // rule added
        groups
            .add_rule(
                created.id,
                &CreateRuleRequest {
                    fact_path: "os.family".into(),
                    operator: RuleOperator::Equals,
                    value: serde_json::json!("RedHat"),
                },
            )
            .await
            .unwrap();
        let with_rule = groups.get_by_id(org, created.id).await.unwrap().unwrap();
        let v2 = versions
            .record(
                org,
                created.id,
                "add_rule",
                &actor,
                Some(&created),
                Some(&with_rule),
                None,
            )
            .await
            .unwrap();
        assert_eq!(v2, Some(2));

        // rename, and a no-op write that must not create a version
        groups
            .update(
                org,
                created.id,
                &UpdateGroupRequest {
                    name: Some("web2".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let renamed = groups.get_by_id(org, created.id).await.unwrap().unwrap();
        assert_eq!(
            versions
                .record(
                    org,
                    created.id,
                    "update",
                    &actor,
                    Some(&with_rule),
                    Some(&renamed),
                    None
                )
                .await
                .unwrap(),
            Some(3)
        );
        assert_eq!(
            versions
                .record(
                    org,
                    created.id,
                    "update",
                    &actor,
                    Some(&renamed),
                    Some(&renamed),
                    None
                )
                .await
                .unwrap(),
            None
        );

        let list = versions.list(org, created.id).await.unwrap();
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].username.as_deref(), Some("ana"));
        assert_eq!(list[0].changes[0].field, "name");

        // restore version 2: name back to "web", rule kept
        let target = versions
            .get(org, created.id, 2)
            .await
            .unwrap()
            .unwrap()
            .snapshot
            .unwrap();
        assert!(groups.restore_snapshot(org, &target).await.unwrap());
        let now = groups.get_by_id(org, created.id).await.unwrap().unwrap();
        assert_eq!(now.name, "web");
        assert_eq!(now.rules.len(), 1);
        assert_eq!(now.rules[0].fact_path, "os.family");
    }
}
