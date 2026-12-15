use sea_orm_migration::prelude::*;

pub struct Migrator;

impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![Box::new(
            m20261215_000001_create_user_state_tables::Migration,
        )]
    }
}

mod m20261215_000001_create_user_state_tables {
    use super::*;

    #[derive(DeriveMigrationName)]
    pub struct Migration;

    const UP: &[&str] = &[
        "CREATE TABLE IF NOT EXISTS input_history (
            id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
            endpoint TEXT NOT NULL,
            character TEXT NOT NULL,
            raw_input TEXT NOT NULL,
            recalled_history BOOLEAN NOT NULL DEFAULT FALSE,
            repeat_count BIGINT NOT NULL DEFAULT 1,
            recorded_at BIGINT NOT NULL
        )",
        "CREATE INDEX idx_input_history_context
            ON input_history (endpoint, character, id)",
        "CREATE TABLE IF NOT EXISTS input_fragments (
            id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
            input_id BIGINT NOT NULL REFERENCES input_history (id) ON DELETE CASCADE,
            ordinal BIGINT NOT NULL,
            fragment TEXT NOT NULL,
            repeat_count BIGINT NOT NULL DEFAULT 1
        )",
        "CREATE UNIQUE INDEX idx_input_fragments_input_ordinal
            ON input_fragments (input_id, ordinal)",
        "CREATE TABLE IF NOT EXISTS input_expansions (
            id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
            fragment_id BIGINT NOT NULL REFERENCES input_fragments (id) ON DELETE CASCADE,
            ordinal BIGINT NOT NULL,
            expanded_input TEXT NOT NULL
        )",
        "CREATE UNIQUE INDEX idx_input_expansions_fragment_ordinal
            ON input_expansions (fragment_id, ordinal)",
    ];

    const DOWN: &[&str] = &[
        "DROP TABLE input_expansions",
        "DROP TABLE input_fragments",
        "DROP TABLE input_history",
    ];

    #[async_trait::async_trait]
    impl MigrationTrait for Migration {
        async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
            for sql in UP {
                manager.get_connection().execute_unprepared(sql).await?;
            }
            Ok(())
        }

        async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
            for sql in DOWN {
                manager.get_connection().execute_unprepared(sql).await?;
            }
            Ok(())
        }
    }
}
