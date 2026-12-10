use anyhow::Result;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, QueryFilter, QueryOrder,
    TransactionTrait,
};
use tracing::info;

use crate::config::RetentionConfig;
use crate::entities::{protocol_logical, sessions};
use crate::util::now_micros;

/// Prune whole completed sessions by age and count. The newest completed
/// session always survives.
pub(crate) async fn prune(db: &DatabaseConnection, config: &RetentionConfig) -> Result<()> {
    let completed = sessions::Entity::find()
        .filter(sessions::Column::EndedAt.is_not_null())
        .order_by_desc(sessions::Column::StartedAt)
        .all(db)
        .await?;
    if completed.is_empty() {
        return Ok(());
    }

    let cutoff = cutoff(config);
    let max_sessions = config.max_sessions.max(1);
    let mut delete = Vec::new();

    for (index, session) in completed.iter().enumerate() {
        let is_newest = index == 0;
        let within_count = index < max_sessions;
        let too_old = session.ended_at.is_some_and(|ended| ended < cutoff);
        if is_newest || (within_count && !too_old) {
            continue;
        }
        delete.push(session.id);
    }

    if delete.is_empty() {
        return Ok(());
    }

    let count = delete.len();
    delete_sessions(db, delete, config.vacuum).await?;

    info!(
        deleted = count,
        kept = completed.len().saturating_sub(count),
        "pruned diagnostics sessions"
    );
    Ok(())
}

/// Remove open sessions older than the retention age. This is a startup
/// backstop for crashes and dropped handles; it must run before the current
/// process starts a session.
pub(crate) async fn prune_stale_open(
    db: &DatabaseConnection,
    config: &RetentionConfig,
) -> Result<()> {
    let stale = sessions::Entity::find()
        .filter(sessions::Column::EndedAt.is_null())
        .filter(sessions::Column::StartedAt.lt(cutoff(config)))
        .all(db)
        .await?;
    if stale.is_empty() {
        return Ok(());
    }

    let count = stale.len();
    delete_sessions(
        db,
        stale.into_iter().map(|session| session.id).collect(),
        config.vacuum,
    )
    .await?;
    info!(deleted = count, "pruned stale diagnostics sessions");
    Ok(())
}

fn cutoff(config: &RetentionConfig) -> i64 {
    now_micros().saturating_sub(i64::try_from(config.max_age.as_micros()).unwrap_or(i64::MAX))
}

async fn delete_sessions(
    db: &DatabaseConnection,
    ids: Vec<i64>,
    vacuum: bool,
) -> Result<(), sea_orm::DbErr> {
    let transaction = db.transaction::<_, (), sea_orm::DbErr>(|txn| {
        Box::pin(async move {
            for id in ids {
                protocol_logical::Entity::delete_many()
                    .filter(protocol_logical::Column::SessionId.eq(id))
                    .exec(txn)
                    .await?;
                sessions::Entity::delete_by_id(id).exec(txn).await?;
            }
            Ok(())
        })
    });
    transaction
        .await
        .map_err(|error| sea_orm::DbErr::Custom(error.to_string()))?;

    if vacuum {
        db.execute_unprepared("PRAGMA incremental_vacuum").await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use sea_orm::{ActiveModelTrait, Database, EntityTrait, Set};
    use sea_orm_migration::MigratorTrait;

    use super::*;
    use crate::migration::Migrator;

    async fn db() -> DatabaseConnection {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        Migrator::up(&db, None).await.unwrap();
        db
    }

    fn session(uuid: &str, started_at: i64) -> sessions::ActiveModel {
        sessions::ActiveModel {
            uuid: Set(uuid.to_owned()),
            started_at: Set(started_at),
            ended_at: Set(None),
            end_reason: Set(None),
            endpoint: Set("test:4000".to_owned()),
            client_version: Set("test".to_owned()),
            journal: Set("{}".to_owned()),
            ..Default::default()
        }
    }

    fn config() -> RetentionConfig {
        RetentionConfig {
            max_age: Duration::from_secs(60),
            vacuum: false,
            ..RetentionConfig::default()
        }
    }

    #[tokio::test]
    async fn prunes_old_open_sessions() {
        let db = db().await;
        session("old", 0).insert(&db).await.unwrap();

        prune_stale_open(&db, &config()).await.unwrap();

        assert!(sessions::Entity::find().all(&db).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn keeps_recent_open_sessions() {
        let db = db().await;
        session("recent", now_micros()).insert(&db).await.unwrap();

        prune_stale_open(&db, &config()).await.unwrap();

        let sessions = sessions::Entity::find().all(&db).await.unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].uuid, "recent");
    }
}
