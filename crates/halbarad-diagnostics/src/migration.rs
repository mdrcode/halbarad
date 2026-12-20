use sea_orm_migration::prelude::*;

pub struct Migrator;

impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![Box::new(
            m20261209_000001_create_diagnostics_tables::Migration,
        )]
    }
}

mod m20261209_000001_create_diagnostics_tables {
    use super::*;

    #[derive(DeriveIden)]
    enum Sessions {
        Table,
        Id,
        Uuid,
        StartedAt,
        EndedAt,
        EndReason,
        EndDetail,
        Endpoint,
        ClientVersion,
        Journal,
        EventCount,
        PayloadBytes,
    }

    #[derive(DeriveIden)]
    enum ProtocolLogical {
        Table,
        Id,
        SessionId,
        Seq,
        Origin,
        RecordedAt,
        Kind,
        Payload,
        Meta,
        Preview,
        GmcpModule,
        PayloadBytes,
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
                                .big_integer()
                                .not_null()
                                .auto_increment()
                                .primary_key(),
                        )
                        .col(
                            ColumnDef::new(Sessions::Uuid)
                                .string()
                                .not_null()
                                .unique_key(),
                        )
                        .col(ColumnDef::new(Sessions::StartedAt).big_integer().not_null())
                        .col(ColumnDef::new(Sessions::EndedAt).big_integer())
                        .col(ColumnDef::new(Sessions::EndReason).string())
                        .col(ColumnDef::new(Sessions::EndDetail).string())
                        .col(ColumnDef::new(Sessions::Endpoint).string().not_null())
                        .col(ColumnDef::new(Sessions::ClientVersion).string().not_null())
                        .col(ColumnDef::new(Sessions::Journal).string().not_null())
                        .col(
                            ColumnDef::new(Sessions::EventCount)
                                .big_integer()
                                .not_null()
                                .default(0),
                        )
                        .col(
                            ColumnDef::new(Sessions::PayloadBytes)
                                .big_integer()
                                .not_null()
                                .default(0),
                        )
                        .to_owned(),
                )
                .await?;

            manager
                .create_table(
                    Table::create()
                        .table(ProtocolLogical::Table)
                        .if_not_exists()
                        .col(
                            ColumnDef::new(ProtocolLogical::Id)
                                .big_integer()
                                .not_null()
                                .auto_increment()
                                .primary_key(),
                        )
                        .col(
                            ColumnDef::new(ProtocolLogical::SessionId)
                                .big_integer()
                                .not_null(),
                        )
                        .col(
                            ColumnDef::new(ProtocolLogical::Seq)
                                .big_integer()
                                .not_null(),
                        )
                        .col(ColumnDef::new(ProtocolLogical::Origin).string().not_null())
                        .col(
                            ColumnDef::new(ProtocolLogical::RecordedAt)
                                .big_integer()
                                .not_null(),
                        )
                        .col(ColumnDef::new(ProtocolLogical::Kind).string().not_null())
                        .col(ColumnDef::new(ProtocolLogical::Payload).binary())
                        .col(ColumnDef::new(ProtocolLogical::Meta).text())
                        .col(ColumnDef::new(ProtocolLogical::Preview).text())
                        .col(ColumnDef::new(ProtocolLogical::GmcpModule).string())
                        .col(
                            ColumnDef::new(ProtocolLogical::PayloadBytes)
                                .big_integer()
                                .not_null()
                                .default(0),
                        )
                        .foreign_key(
                            ForeignKey::create()
                                .name("fk_protocol_logical_session")
                                .from(ProtocolLogical::Table, ProtocolLogical::SessionId)
                                .to(Sessions::Table, Sessions::Id)
                                .on_delete(ForeignKeyAction::Cascade),
                        )
                        .to_owned(),
                )
                .await?;

            manager
                .create_index(
                    Index::create()
                        .name("idx_protocol_logical_session_seq")
                        .table(ProtocolLogical::Table)
                        .col(ProtocolLogical::SessionId)
                        .col(ProtocolLogical::Seq)
                        .unique()
                        .to_owned(),
                )
                .await?;

            manager
                .create_index(
                    Index::create()
                        .name("idx_protocol_logical_preview")
                        .table(ProtocolLogical::Table)
                        .col(ProtocolLogical::Preview)
                        .to_owned(),
                )
                .await?;

            manager
                .create_index(
                    Index::create()
                        .name("idx_protocol_logical_gmcp_module")
                        .table(ProtocolLogical::Table)
                        .col(ProtocolLogical::SessionId)
                        .col(ProtocolLogical::GmcpModule)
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
                .drop_table(Table::drop().table(ProtocolLogical::Table).to_owned())
                .await?;
            manager
                .drop_table(Table::drop().table(Sessions::Table).to_owned())
                .await?;
            Ok(())
        }
    }
}
