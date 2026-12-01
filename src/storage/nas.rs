//! The published NAS catalog. Source secrets are serialized only inside encrypted snapshots.
use sea_orm::entity::prelude::*;

pub(crate) mod source {
    use super::*;
    #[derive(Clone, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "nas_sources")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: String,
        pub name: String,
        pub kind: String,
        pub address: String,
        pub username: String,
        pub secret: String,
        pub namespace: String,
        pub ticket: Option<String>,
        pub started: Option<i64>,
        pub finished: Option<i64>,
        pub error: Option<String>,
        pub counts: Json,
    }
    impl std::fmt::Debug for Model {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("NasSource")
                .field("id", &self.id)
                .finish_non_exhaustive()
        }
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}

pub(crate) mod item {
    use super::*;
    #[derive(
        Clone, Debug, PartialEq, Eq, DeriveEntityModel, serde::Serialize, serde::Deserialize,
    )]
    #[sea_orm(table_name = "nas_items")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: String,
        pub source_id: String,
        pub parent_id: Option<String>,
        pub path: String,
        pub name: String,
        #[serde(skip)]
        pub search_name: String,
        pub kind: String,
        pub size: i64,
        pub modified: String,
        // None follows the filename, an empty string is an explicit manual clear.
        pub manual_match: Option<String>,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {
        #[sea_orm(
            belongs_to = "super::source::Entity",
            from = "Column::SourceId",
            to = "super::source::Column::Id",
            on_delete = "Cascade"
        )]
        Source,
    }
    impl ActiveModelBehavior for ActiveModel {}
}
