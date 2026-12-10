use sea_orm_migration::prelude::*;

pub struct Migrator;

impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![Box::new(
            m20261209_000001_create_persistence_tables::Migration,
        )]
    }
}

mod m20261209_000001_create_persistence_tables {
    use super::*;

    #[derive(DeriveIden)]
    enum Sessions {
        Table,
        Id,
        StartedAt,
        EndedAt,
        EndReason,
        Endpoint,
        ClientVersion,
        Capture,
    }

    #[derive(DeriveIden)]
    enum ProtocolEvents {
        Table,
        Id,
        SessionId,
        Seq,
        Origin,
        RecordedAt,
        Kind,
        Payload,
        Detail,
    }

    #[derive(DeriveMigrationName)]
    pub struct Migration;

    #[async_trait::async_trait]
    impl MigrationTrait for Migration {
        async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
            manager
                .create_table(
                    Table::create()
                        .table(Sessions::Table)
                        .if_not_exists()
                        .col(
                            ColumnDef::new(Sessions::Id)
                                .string()
                                .not_null()
                                .primary_key(),
                        )
                        .col(ColumnDef::new(Sessions::StartedAt).big_integer().not_null())
                        .col(ColumnDef::new(Sessions::EndedAt).big_integer())
                        .col(ColumnDef::new(Sessions::EndReason).string())
                        .col(ColumnDef::new(Sessions::Endpoint).string().not_null())
                        .col(ColumnDef::new(Sessions::ClientVersion).string().not_null())
                        .col(ColumnDef::new(Sessions::Capture).string().not_null())
                        .to_owned(),
                )
                .await?;

            manager
                .create_table(
                    Table::create()
                        .table(ProtocolEvents::Table)
                        .if_not_exists()
                        .col(
                            ColumnDef::new(ProtocolEvents::Id)
                                .big_integer()
                                .not_null()
                                .auto_increment()
                                .primary_key(),
                        )
                        .col(
                            ColumnDef::new(ProtocolEvents::SessionId)
                                .string()
                                .not_null(),
                        )
                        .col(ColumnDef::new(ProtocolEvents::Seq).big_integer().not_null())
                        .col(ColumnDef::new(ProtocolEvents::Origin).string().not_null())
                        .col(
                            ColumnDef::new(ProtocolEvents::RecordedAt)
                                .big_integer()
                                .not_null(),
                        )
                        .col(ColumnDef::new(ProtocolEvents::Kind).string().not_null())
                        .col(ColumnDef::new(ProtocolEvents::Payload).binary())
                        .col(ColumnDef::new(ProtocolEvents::Detail).text())
                        .foreign_key(
                            ForeignKey::create()
                                .name("fk_protocol_events_session")
                                .from(ProtocolEvents::Table, ProtocolEvents::SessionId)
                                .to(Sessions::Table, Sessions::Id)
                                .on_delete(ForeignKeyAction::Cascade),
                        )
                        .to_owned(),
                )
                .await?;

            manager
                .create_index(
                    Index::create()
                        .name("idx_protocol_events_session_seq")
                        .table(ProtocolEvents::Table)
                        .col(ProtocolEvents::SessionId)
                        .col(ProtocolEvents::Seq)
                        .unique()
                        .to_owned(),
                )
                .await?;

            manager
                .create_index(
                    Index::create()
                        .name("idx_sessions_started_at")
                        .table(Sessions::Table)
                        .col(Sessions::StartedAt)
                        .to_owned(),
                )
                .await?;

            Ok(())
        }

        async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
            manager
                .drop_table(Table::drop().table(ProtocolEvents::Table).to_owned())
                .await?;
            manager
                .drop_table(Table::drop().table(Sessions::Table).to_owned())
                .await?;
            Ok(())
        }
    }
}
