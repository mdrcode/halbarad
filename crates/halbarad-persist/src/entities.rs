use sea_orm::entity::prelude::*;

pub mod sessions {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "sessions")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: String,
        pub started_at: i64,
        pub ended_at: Option<i64>,
        pub end_reason: Option<String>,
        pub endpoint: String,
        pub client_version: String,
        pub capture: String,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {
        #[sea_orm(has_many = "super::protocol_events::Entity")]
        ProtocolEvents,
    }

    impl Related<super::protocol_events::Entity> for Entity {
        fn to() -> RelationDef {
            Relation::ProtocolEvents.def()
        }
    }

    impl ActiveModelBehavior for ActiveModel {}
}

pub mod protocol_events {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "protocol_events")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i64,
        pub session_id: String,
        pub seq: i64,
        pub origin: String,
        pub recorded_at: i64,
        pub kind: String,
        pub payload: Option<Vec<u8>>,
        pub detail: Option<String>,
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
