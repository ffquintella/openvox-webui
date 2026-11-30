//! Per-user enrollment requirement: while pending, every sign-in of the user
//! ends in an enrollment-only session. No expiry, no login cap, independent
//! of policies; the first factor of the requested kind clears it.

use anyhow::Result;
use chrono::{SecondsFormat, Utc};
use sqlx::SqlitePool;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct EnrollmentRequirement {
    pub user_id: String,
    pub kind: String,
    pub requested_by: Option<String>,
    pub created_at: String,
}

pub struct RequiredStore<'a> {
    pool: &'a SqlitePool,
}

impl<'a> RequiredStore<'a> {
    pub fn new(pool: &'a SqlitePool) -> Self {
        Self { pool }
    }

    pub async fn get(&self, user: Uuid) -> Result<Option<EnrollmentRequirement>> {
        Ok(sqlx::query_as(
            "SELECT user_id, kind, requested_by, created_at \
             FROM auth_enrollment_required WHERE user_id = ?",
        )
        .bind(user.to_string())
        .fetch_optional(self.pool)
        .await?)
    }

    /// Sets or replaces the user's requirement.
    pub async fn set(&self, user: Uuid, kind: &str, actor: Uuid) -> Result<()> {
        sqlx::query(
            "INSERT INTO auth_enrollment_required (user_id, kind, requested_by, created_at) \
             VALUES (?, ?, ?, ?) \
             ON CONFLICT(user_id) DO UPDATE SET \
               kind = excluded.kind, requested_by = excluded.requested_by, \
               created_at = excluded.created_at",
        )
        .bind(user.to_string())
        .bind(kind)
        .bind(actor.to_string())
        .bind(Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true))
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Removes the requirement; `true` when there was one.
    pub async fn clear(&self, user: Uuid) -> Result<bool> {
        let r = sqlx::query("DELETE FROM auth_enrollment_required WHERE user_id = ?")
            .bind(user.to_string())
            .execute(self.pool)
            .await?;
        Ok(r.rows_affected() > 0)
    }

    /// Removes the requirement when `kind` is the one it asks for.
    pub async fn clear_if_kind(&self, user: Uuid, kind: &str) -> Result<bool> {
        let r = sqlx::query("DELETE FROM auth_enrollment_required WHERE user_id = ? AND kind = ?")
            .bind(user.to_string())
            .bind(kind)
            .execute(self.pool)
            .await?;
        Ok(r.rows_affected() > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::sqlite::SqlitePoolOptions;

    async fn pool_with_user() -> (SqlitePool, Uuid) {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        let id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO users (id, username, email, password_hash, role) VALUES (?, 'u', 'u@x', 'x', 'viewer')",
        )
        .bind(id.to_string())
        .execute(&pool)
        .await
        .unwrap();
        (pool, id)
    }

    #[tokio::test]
    async fn a_requirement_is_set_replaced_and_cleared() {
        let (pool, user) = pool_with_user().await;
        let s = RequiredStore::new(&pool);
        assert!(s.get(user).await.unwrap().is_none());
        s.set(user, "totp", Uuid::new_v4()).await.unwrap();
        assert_eq!(s.get(user).await.unwrap().unwrap().kind, "totp");
        s.set(user, "webauthn", Uuid::new_v4()).await.unwrap();
        assert_eq!(s.get(user).await.unwrap().unwrap().kind, "webauthn");
        assert!(s.clear(user).await.unwrap());
        assert!(!s.clear(user).await.unwrap());
    }

    #[tokio::test]
    async fn only_the_requested_kind_clears_it() {
        let (pool, user) = pool_with_user().await;
        let s = RequiredStore::new(&pool);
        s.set(user, "webauthn", Uuid::new_v4()).await.unwrap();
        assert!(!s.clear_if_kind(user, "totp").await.unwrap());
        assert!(s.get(user).await.unwrap().is_some());
        assert!(s.clear_if_kind(user, "webauthn").await.unwrap());
        assert!(s.get(user).await.unwrap().is_none());
    }
}
