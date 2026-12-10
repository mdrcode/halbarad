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
