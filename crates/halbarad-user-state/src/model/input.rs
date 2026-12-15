use sea_orm::entity::prelude::*;

pub mod input_history {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "input_history")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i64,
        pub endpoint: String,
        /// Empty string represents an endpoint-only context.
        pub character: String,
        pub raw_input: String,
        pub recalled_history: bool,
        pub repeat_count: i64,
        pub recorded_at: i64,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

pub mod input_fragments {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "input_fragments")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i64,
        pub input_id: i64,
        pub ordinal: i64,
        pub fragment: String,
        pub repeat_count: i64,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

pub mod input_expansions {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "input_expansions")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i64,
        pub fragment_id: i64,
        pub ordinal: i64,
        pub expanded_input: String,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}
