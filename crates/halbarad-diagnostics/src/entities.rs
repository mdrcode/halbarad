use sea_orm::entity::prelude::*;

pub mod sessions {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "sessions")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i64,
        #[sea_orm(unique)]
        pub uuid: String,
        pub started_at: i64,
        pub ended_at: Option<i64>,
        pub end_reason: Option<String>,
        pub end_detail: Option<String>,
        pub endpoint: String,
        pub client_version: String,
        pub journal: String,
        pub event_count: i64,
        pub payload_bytes: i64,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {
        #[sea_orm(has_many = "super::protocol_logical::Entity")]
        ProtocolLogical,
    }

    impl Related<super::protocol_logical::Entity> for Entity {
        fn to() -> RelationDef {
            Relation::ProtocolLogical.def()
        }
    }

    impl ActiveModelBehavior for ActiveModel {}
}

pub mod protocol_logical {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "protocol_logical")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i64,
        pub session_id: i64,
        pub seq: i64,
        pub origin: String,
        pub recorded_at: i64,
        pub kind: String,
        pub payload: Option<Vec<u8>>,
        pub meta: Option<String>,
        pub preview: Option<String>,
        pub gmcp_module: Option<String>,
        pub payload_bytes: i64,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {
        #[sea_orm(
            belongs_to = "super::sessions::Entity",
            from = "Column::SessionId",
            to = "super::sessions::Column::Id"
        )]
        Session,
    }

    impl Related<super::sessions::Entity> for Entity {
        fn to() -> RelationDef {
            Relation::Session.def()
        }
    }

    impl ActiveModelBehavior for ActiveModel {}
}
