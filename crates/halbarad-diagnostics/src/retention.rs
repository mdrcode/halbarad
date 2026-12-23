use anyhow::Result;
use halbarad_protocol::SessionEndDetail;
use sea_orm::{ConnectionTrait, DatabaseConnection, Statement, Value};
use tracing::info;

use crate::config::RetentionConfig;
use crate::util::now_micros;

const PRUNE_SQL: &str = "
DELETE FROM sessions
WHERE ended_at IS NOT NULL
  AND (
    id NOT IN (
      SELECT id FROM sessions
      WHERE ended_at IS NOT NULL
      ORDER BY started_at DESC
      LIMIT ?
    )
    OR (
      ended_at < ?
      AND id NOT IN (
        SELECT id FROM sessions
        WHERE ended_at IS NOT NULL
        ORDER BY started_at DESC
        LIMIT 1
      )
    )
  )";

const REAP_OPEN_SQL: &str = "UPDATE sessions
SET ended_at = ?, end_reason = ?, end_detail = ?
WHERE ended_at IS NULL";

/// Prune completed sessions by age and count without loading them into memory.
/// The newest completed session always survives.
pub(crate) async fn prune(db: &DatabaseConnection, config: &RetentionConfig) -> Result<()> {
    let keep = i64::try_from(config.max_sessions.max(1)).unwrap_or(i64::MAX);
    let statement = Statement::from_sql_and_values(
        db.get_database_backend(),
        PRUNE_SQL,
        [
            Value::BigInt(Some(keep)),
            Value::BigInt(Some(cutoff(config))),
        ],
    );
    let deleted = db.execute(statement).await?.rows_affected();
    if deleted > 0 {
        info!(deleted, "pruned diagnostics sessions");
    }
    Ok(())
}

/// Mark sessions left open by a previous process as error-ended.
///
/// This runs before the current process starts a session, so any open row is
/// stale. It assumes a single diagnostics process per database.
pub(crate) async fn reap_open_sessions(db: &DatabaseConnection) -> Result<u64> {
    let detail = SessionEndDetail::Reaped;
    let statement = Statement::from_sql_and_values(
        db.get_database_backend(),
        REAP_OPEN_SQL,
        [
            Value::BigInt(Some(now_micros())),
            Value::from(detail.reason().as_str()),
            Value::from(detail.as_str()),
        ],
    );
    let reaped = db.execute(statement).await?.rows_affected();
    if reaped > 0 {
        info!(reaped, "reaped open diagnostics sessions");
    }
    Ok(reaped)
}

fn cutoff(config: &RetentionConfig) -> i64 {
    now_micros().saturating_sub(i64::try_from(config.max_age.as_micros()).unwrap_or(i64::MAX))
}

#[cfg(test)]
mod tests {
    use sea_orm::{ActiveModelTrait, Database, EntityTrait, Set};
    use sea_orm_migration::MigratorTrait;

    use super::*;
    use crate::entities::sessions;
    use crate::migration::Migrator;

    async fn db() -> DatabaseConnection {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        Migrator::up(&db, None).await.unwrap();
        db
    }

    fn session(uuid: &str, ended_at: Option<i64>) -> sessions::ActiveModel {
        sessions::ActiveModel {
            uuid: Set(uuid.to_owned()),
            started_at: Set(now_micros()),
            ended_at: Set(ended_at),
            end_reason: Set(ended_at.map(|_| "normal".to_owned())),
            endpoint: Set("test:4000".to_owned()),
            client_version: Set("test".to_owned()),
            journal: Set("{}".to_owned()),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn reaps_open_sessions() {
        let db = db().await;
        session("open", None).insert(&db).await.unwrap();
        session("closed", Some(now_micros()))
            .insert(&db)
            .await
            .unwrap();

        assert_eq!(reap_open_sessions(&db).await.unwrap(), 1);

        let sessions = sessions::Entity::find().all(&db).await.unwrap();
        assert_eq!(sessions.len(), 2);
        let open = sessions
            .iter()
            .find(|session| session.uuid == "open")
            .unwrap();
        assert!(open.ended_at.is_some());
        assert_eq!(open.end_reason.as_deref(), Some("error"));
        assert_eq!(open.end_detail.as_deref(), Some("reaped"));
        let closed = sessions
            .iter()
            .find(|session| session.uuid == "closed")
            .unwrap();
        assert_eq!(closed.end_reason.as_deref(), Some("normal"));
    }
}
