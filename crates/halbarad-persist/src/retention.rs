use std::collections::HashSet;

use anyhow::Result;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, QueryFilter, QueryOrder,
    TransactionTrait,
};
use tracing::{info, warn};

use crate::config::RetentionConfig;
use crate::entities::{protocol_events, sessions};
use crate::util::now_micros;

/// Prune whole completed sessions. The newest completed session always survives.
pub(crate) async fn prune(db: &DatabaseConnection, config: &RetentionConfig) -> Result<()> {
    let completed = sessions::Entity::find()
        .filter(sessions::Column::EndedAt.is_not_null())
        .order_by_desc(sessions::Column::StartedAt)
        .all(db)
        .await?;
    let Some(newest) = completed.first() else {
        return Ok(());
    };

    let sizes = session_sizes(db, &completed).await?;
    let cutoff =
        now_micros().saturating_sub(i64::try_from(config.max_age.as_micros()).unwrap_or(i64::MAX));
    let mut kept_bytes = 0u64;
    let mut keep = HashSet::new();
    let mut delete = Vec::new();
    let mut deleting = false;

    for (index, session) in completed.iter().enumerate() {
        let size = sizes.get(&session.id).copied().unwrap_or(512);
        let is_newest = index == 0;
        let too_old = session.ended_at.is_some_and(|ended| ended < cutoff);
        let fits = kept_bytes.saturating_add(size) <= config.max_bytes;
        if is_newest || (!deleting && !too_old && fits) {
            keep.insert(session.id.clone());
            kept_bytes = kept_bytes.saturating_add(size);
        } else {
            deleting = true;
            delete.push(session.id.clone());
        }
    }

    if delete.is_empty() {
        return Ok(());
    }

    let count = delete.len();
    let transaction = db.transaction::<_, (), sea_orm::DbErr>(|txn| {
        Box::pin(async move {
            for id in &delete {
                protocol_events::Entity::delete_many()
                    .filter(protocol_events::Column::SessionId.eq(id))
                    .exec(txn)
                    .await?;
                sessions::Entity::delete_by_id(id.clone()).exec(txn).await?;
            }
            Ok(())
        })
    });
    transaction.await?;

    if config.vacuum {
        db.execute_unprepared("PRAGMA incremental_vacuum").await?;
    }

    if !keep.contains(&newest.id) {
        warn!(session_id = %newest.id, "retention kept no session; newest was not protected");
    }
    info!(deleted = count, kept_bytes, "pruned persistence sessions");
    Ok(())
}

async fn session_sizes(
    db: &DatabaseConnection,
    sessions: &[sessions::Model],
) -> Result<std::collections::HashMap<String, u64>> {
    let mut sizes = std::collections::HashMap::new();
    for session in sessions {
        let events = protocol_events::Entity::find()
            .filter(protocol_events::Column::SessionId.eq(&session.id))
            .all(db)
            .await?;
        let bytes = events.iter().fold(0u64, |total, event| {
            total
                .saturating_add(
                    event
                        .payload
                        .as_ref()
                        .map_or(0, |payload| payload.len() as u64),
                )
                .saturating_add(
                    event
                        .detail
                        .as_ref()
                        .map_or(0, |detail| detail.len() as u64),
                )
        });
        let overhead = 512u64.saturating_add((events.len() as u64).saturating_mul(128));
        sizes.insert(session.id.clone(), bytes.saturating_add(overhead));
    }
    Ok(sizes)
}
