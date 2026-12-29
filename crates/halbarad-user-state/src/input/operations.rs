use anyhow::{Context, Result, bail};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, DbErr, EntityTrait, QueryFilter, QueryOrder,
    QuerySelect, Set, TransactionTrait,
};

use crate::model::context::UserContext;
use crate::model::input::{input_expansions, input_fragments, input_history};

use super::{HistoryEntry, SubmittedLineFragment};
#[cfg(any(test, feature = "test-support"))]
use super::{StoredSubmittedLine, SubmittedLineExpansion};

const MAX_EXPANSIONS_PER_SUBMISSION: usize = 128;
const MAX_LINE_BYTES: usize = 64 * 1024;

pub(crate) async fn record_submitted_line(
    db: &DatabaseConnection,
    context: &UserContext,
    raw_input: &str,
    recalled_history: bool,
    repeat_count: u32,
    fragments: &[SubmittedLineFragment],
) -> Result<()> {
    let max_line_bytes = MAX_LINE_BYTES;
    let input_repeat_count = repeat_count_value(repeat_count, "input")?;
    if raw_input.trim().is_empty() {
        return Ok(());
    }
    for fragment in fragments {
        repeat_count_value(fragment.repeat_count, "fragment")?;
    }

    let oversize = raw_input.len() > max_line_bytes
        || fragments.iter().any(|fragment| {
            fragment.fragment.len() > max_line_bytes
                || fragment
                    .expansions
                    .iter()
                    .any(|expansion| expansion.expanded_input.len() > max_line_bytes)
        });
    if oversize {
        tracing::warn!(
            limit = max_line_bytes,
            "input submission exceeds line-size limit; skipping persistence"
        );
        return Ok(());
    }

    let expansion_count = fragments
        .iter()
        .map(|fragment| fragment.expansions.len())
        .fold(0usize, usize::saturating_add);
    let store_expansions = expansion_count <= MAX_EXPANSIONS_PER_SUBMISSION;
    if !store_expansions {
        tracing::warn!(
            expansions = expansion_count,
            limit = MAX_EXPANSIONS_PER_SUBMISSION,
            "input submission exceeds expansion-row limit; persisting without expansions"
        );
    }

    let (endpoint, character) = context.storage_key();
    let endpoint = endpoint.to_owned();
    let character = character.to_owned();
    let raw_input = raw_input.to_owned();
    let fragments = fragments.to_vec();
    let recorded_at = crate::now_micros();

    db.transaction::<_, (), DbErr>(move |txn| {
        Box::pin(async move {
            let input = input_history::ActiveModel {
                endpoint: Set(endpoint),
                character: Set(character),
                raw_input: Set(raw_input),
                recalled_history: Set(recalled_history),
                repeat_count: Set(input_repeat_count),
                recorded_at: Set(recorded_at),
                ..Default::default()
            }
            .insert(txn)
            .await?;

            for (ordinal, fragment) in fragments.into_iter().enumerate() {
                let fragment_row = input_fragments::ActiveModel {
                    input_id: Set(input.id),
                    ordinal: Set(ordinal as i64),
                    fragment: Set(fragment.fragment),
                    repeat_count: Set(i64::from(fragment.repeat_count)),
                    ..Default::default()
                }
                .insert(txn)
                .await?;
                if store_expansions {
                    for (expansion_ordinal, expansion) in
                        fragment.expansions.into_iter().enumerate()
                    {
                        input_expansions::ActiveModel {
                            fragment_id: Set(fragment_row.id),
                            ordinal: Set(expansion_ordinal as i64),
                            expanded_input: Set(expansion.expanded_input),
                            ..Default::default()
                        }
                        .insert(txn)
                        .await?;
                    }
                }
            }

            Ok(())
        })
    })
    .await?;
    Ok(())
}

pub(crate) async fn recent_raw_history(
    db: &DatabaseConnection,
    context: &UserContext,
    limit: usize,
) -> Result<Vec<HistoryEntry>> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let limit = u64::try_from(limit).unwrap_or(u64::MAX);
    let (endpoint, character) = context.storage_key();
    let rows = input_history::Entity::find()
        .filter(input_history::Column::Endpoint.eq(endpoint))
        .filter(input_history::Column::Character.eq(character))
        .order_by_desc(input_history::Column::Id)
        .limit(limit)
        .all(db)
        .await?;
    rows.into_iter()
        .map(|row| {
            Ok(HistoryEntry {
                id: row.id,
                raw_input: row.raw_input,
                recalled_history: row.recalled_history,
                repeat_count: u32::try_from(row.repeat_count)
                    .context("stored input repeat_count is out of range")?,
                recorded_at: row.recorded_at,
            })
        })
        .collect()
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) async fn stored_submitted_lines(
    db: &DatabaseConnection,
    context: &UserContext,
    limit: usize,
) -> Result<Vec<StoredSubmittedLine>> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let limit = u64::try_from(limit).unwrap_or(u64::MAX);
    let (endpoint, character) = context.storage_key();
    let rows = input_history::Entity::find()
        .filter(input_history::Column::Endpoint.eq(endpoint))
        .filter(input_history::Column::Character.eq(character))
        .order_by_desc(input_history::Column::Id)
        .limit(limit)
        .all(db)
        .await?;

    let mut submissions = Vec::with_capacity(rows.len());
    for row in rows {
        let fragment_rows = input_fragments::Entity::find()
            .filter(input_fragments::Column::InputId.eq(row.id))
            .order_by_asc(input_fragments::Column::Ordinal)
            .all(db)
            .await?;

        let mut fragments = Vec::with_capacity(fragment_rows.len());
        for fragment_row in fragment_rows {
            let expansion_rows = input_expansions::Entity::find()
                .filter(input_expansions::Column::FragmentId.eq(fragment_row.id))
                .order_by_asc(input_expansions::Column::Ordinal)
                .all(db)
                .await?;
            fragments.push(SubmittedLineFragment {
                fragment: fragment_row.fragment,
                repeat_count: u32::try_from(fragment_row.repeat_count)
                    .context("stored fragment repeat_count is out of range")?,
                expansions: expansion_rows
                    .into_iter()
                    .map(|expansion| SubmittedLineExpansion {
                        expanded_input: expansion.expanded_input,
                    })
                    .collect(),
            });
        }

        submissions.push(StoredSubmittedLine {
            id: row.id,
            raw_input: row.raw_input,
            recalled_history: row.recalled_history,
            repeat_count: u32::try_from(row.repeat_count)
                .context("stored input repeat_count is out of range")?,
            recorded_at: row.recorded_at,
            fragments,
        });
    }
    Ok(submissions)
}

fn repeat_count_value(value: u32, label: &str) -> Result<i64> {
    if value == 0 {
        bail!("{label} repeat_count must be at least 1");
    }
    Ok(i64::from(value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{UserState, UserStateOptions};

    fn expansion(text: &str) -> SubmittedLineExpansion {
        SubmittedLineExpansion {
            expanded_input: text.to_owned(),
        }
    }

    fn fragment(text: &str, repeat_count: u32, expansions: &[&str]) -> SubmittedLineFragment {
        SubmittedLineFragment {
            fragment: text.to_owned(),
            repeat_count,
            expansions: expansions.iter().copied().map(expansion).collect(),
        }
    }

    async fn store() -> UserState {
        UserState::open(UserStateOptions::in_memory())
            .await
            .expect("open in-memory user state")
    }

    fn raw_inputs(entries: Vec<HistoryEntry>) -> Vec<String> {
        entries.into_iter().map(|entry| entry.raw_input).collect()
    }

    #[tokio::test]
    async fn input_history_is_isolated_by_context() {
        let store = store().await;
        let endpoint = UserContext::endpoint_only("telnet://mume.org:4242");
        let caster = endpoint.clone().with_character("Helfric");
        let fighter = endpoint.clone().with_character("Grom");

        store
            .record_submitted_line(
                &endpoint,
                "look",
                false,
                1,
                &[fragment("look", 1, &["look"])],
            )
            .await
            .unwrap();
        store
            .record_submitted_line(
                &caster,
                "cast fireball",
                false,
                1,
                &[fragment("cast fireball", 1, &["cast fireball"])],
            )
            .await
            .unwrap();
        store
            .record_submitted_line(&caster, "look", true, 1, &[fragment("look", 1, &["look"])])
            .await
            .unwrap();
        store
            .record_submitted_line(
                &fighter,
                "stab orc",
                false,
                1,
                &[fragment("stab orc", 1, &["stab orc"])],
            )
            .await
            .unwrap();
        store
            .record_submitted_line(&caster, "   ", false, 1, &[])
            .await
            .unwrap();

        assert_eq!(
            raw_inputs(store.recent_raw_history(&endpoint, 10).await.unwrap()),
            ["look"]
        );
        assert_eq!(
            raw_inputs(store.recent_raw_history(&caster, 10).await.unwrap()),
            ["look", "cast fireball"]
        );
        assert_eq!(
            raw_inputs(store.recent_raw_history(&caster, 1).await.unwrap()),
            ["look"]
        );
        assert_eq!(
            raw_inputs(store.recent_raw_history(&fighter, 10).await.unwrap()),
            ["stab orc"]
        );
        assert_eq!(
            store.recent_raw_history(&caster, 0).await.unwrap(),
            Vec::<HistoryEntry>::new()
        );
    }

    #[tokio::test]
    async fn disconnected_history_round_trips_and_stays_isolated() {
        let store = store().await;
        let disconnected = UserContext::Disconnected;
        let endpoint = UserContext::endpoint_only("mume.org:4242");

        store
            .record_submitted_line(
                &disconnected,
                "/scripts load mume/scripts/context.luau",
                false,
                1,
                &[fragment("/scripts load mume/scripts/context.luau", 1, &[])],
            )
            .await
            .unwrap();
        store
            .record_submitted_line(
                &endpoint,
                "look",
                false,
                1,
                &[fragment("look", 1, &["look"])],
            )
            .await
            .unwrap();

        assert_eq!(
            raw_inputs(store.recent_raw_history(&disconnected, 10).await.unwrap()),
            ["/scripts load mume/scripts/context.luau"]
        );
        assert_eq!(
            raw_inputs(store.recent_raw_history(&endpoint, 10).await.unwrap()),
            ["look"]
        );
        let submissions = store
            .stored_submitted_lines(&disconnected, 10)
            .await
            .unwrap();
        assert_eq!(submissions.len(), 1);
        assert_eq!(
            submissions[0].raw_input,
            "/scripts load mume/scripts/context.luau"
        );
        assert_eq!(
            submissions[0].fragments[0].fragment,
            "/scripts load mume/scripts/context.luau"
        );
    }

    #[tokio::test]
    async fn submission_round_trips_fragments_expansions_and_flags() {
        let store = store().await;
        let context = UserContext::endpoint_only("mume.org:4242").with_character("Helfric");
        let fragments = vec![
            fragment("n", 1, &["n"]),
            fragment("shoot", 2, &["shoot bear", "look"]),
            fragment("flee", 1, &[]),
            fragment("load crossbow", 3, &["load crossbow"]),
        ];

        store
            .record_submitted_line(&context, "n;shoot;flee;load crossbow", true, 4, &fragments)
            .await
            .unwrap();

        let history = store.recent_raw_history(&context, 10).await.unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].raw_input, "n;shoot;flee;load crossbow");
        assert!(history[0].recalled_history);
        assert_eq!(history[0].repeat_count, 4);

        let submissions = store.stored_submitted_lines(&context, 10).await.unwrap();
        assert_eq!(submissions.len(), 1);
        assert_eq!(submissions[0].raw_input, "n;shoot;flee;load crossbow");
        assert!(submissions[0].recalled_history);
        assert_eq!(submissions[0].repeat_count, 4);
        assert_eq!(submissions[0].fragments, fragments);
    }

    #[tokio::test]
    async fn retains_duplicate_submissions_and_recalled_history_flag() {
        let store = store().await;
        let context = UserContext::endpoint_only("mume.org:4242");

        store
            .record_submitted_line(
                &context,
                "look",
                false,
                1,
                &[fragment("look", 1, &["look"])],
            )
            .await
            .unwrap();
        store
            .record_submitted_line(&context, "look", true, 1, &[fragment("look", 1, &["look"])])
            .await
            .unwrap();
        store
            .record_submitted_line(
                &context,
                "look",
                false,
                1,
                &[fragment("look", 1, &["look"])],
            )
            .await
            .unwrap();

        let history = store.recent_raw_history(&context, 10).await.unwrap();
        assert_eq!(
            history
                .iter()
                .map(|entry| (entry.raw_input.as_str(), entry.recalled_history))
                .collect::<Vec<_>>(),
            [("look", false), ("look", true), ("look", false)]
        );
    }

    #[tokio::test]
    async fn expansion_cap_keeps_parent_and_fragments_without_expansions() {
        let store = UserState::open(UserStateOptions::in_memory())
            .await
            .unwrap();
        let context = UserContext::endpoint_only("mume.org:4242");
        let at_limit: Vec<String> = (0..MAX_EXPANSIONS_PER_SUBMISSION)
            .map(|index| format!("a{index}"))
            .collect();
        let over_limit: Vec<String> = (0..=MAX_EXPANSIONS_PER_SUBMISSION)
            .map(|index| format!("b{index}"))
            .collect();
        let at_limit_refs: Vec<&str> = at_limit.iter().map(String::as_str).collect();

        store
            .record_submitted_line(
                &context,
                "at-limit",
                false,
                1,
                &[fragment("a", 1, &at_limit_refs)],
            )
            .await
            .unwrap();
        store
            .record_submitted_line(
                &context,
                "over-limit",
                false,
                1,
                &[
                    fragment("b", 1, &["b0", "b1"]),
                    fragment(
                        "c",
                        1,
                        &over_limit[2..]
                            .iter()
                            .map(String::as_str)
                            .collect::<Vec<_>>(),
                    ),
                ],
            )
            .await
            .unwrap();

        let submissions = store.stored_submitted_lines(&context, 10).await.unwrap();
        assert_eq!(submissions.len(), 2);
        assert_eq!(submissions[0].raw_input, "over-limit");
        assert_eq!(submissions[0].fragments.len(), 2);
        assert!(submissions[0].fragments[0].expansions.is_empty());
        assert!(submissions[0].fragments[1].expansions.is_empty());
        assert_eq!(submissions[1].raw_input, "at-limit");
        assert_eq!(
            submissions[1].fragments[0].expansions.len(),
            MAX_EXPANSIONS_PER_SUBMISSION
        );
    }

    #[tokio::test]
    async fn skips_blank_oversized_and_invalid_repeat_submissions() {
        let store = UserState::open(UserStateOptions::in_memory())
            .await
            .unwrap();
        let context = UserContext::endpoint_only("mume.org:4242");
        let oversized = "x".repeat(MAX_LINE_BYTES + 1);

        store
            .record_submitted_line(&context, "   ", false, 1, &[])
            .await
            .unwrap();
        store
            .record_submitted_line(&context, &oversized, false, 1, &[])
            .await
            .unwrap();
        store
            .record_submitted_line(
                &context,
                "ok",
                false,
                1,
                &[fragment("ok", 1, &[oversized.as_str()])],
            )
            .await
            .unwrap();
        assert!(
            store
                .record_submitted_line(&context, "ok", false, 0, &[])
                .await
                .is_err()
        );
        assert!(
            store
                .record_submitted_line(&context, "ok", false, 1, &[fragment("ok", 0, &[])],)
                .await
                .is_err()
        );
        assert!(
            store
                .recent_raw_history(&context, 10)
                .await
                .unwrap()
                .is_empty()
        );

        store
            .record_submitted_line(&context, "ok", false, 1, &[fragment("ok", 1, &["ok"])])
            .await
            .unwrap();
        assert_eq!(
            raw_inputs(store.recent_raw_history(&context, 10).await.unwrap()),
            ["ok"]
        );
    }
}
