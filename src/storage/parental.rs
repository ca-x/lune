use sea_orm::{ConnectionTrait, DatabaseTransaction, DbErr, Schema, entity::prelude::*};

pub(crate) async fn migrate(tx: &DatabaseTransaction, schema: &Schema) -> Result<(), DbErr> {
    let backend = tx.get_database_backend();
    for mut table in [
        schema.create_table_from_entity(profile::Entity),
        schema.create_table_from_entity(watch::Entity),
        schema.create_table_from_entity(heartbeat::Entity),
    ] {
        tx.execute_raw(backend.build(table.if_not_exists())).await?;
    }
    Ok(())
}

pub(crate) mod profile {
    use super::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "child_profiles")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub username: String,
        pub hash: String,
        #[sea_orm(unique)]
        pub selection_id: String,
        #[sea_orm(unique)]
        pub display_name: String,
        pub daily_minutes: i32,
        pub blocked_keywords: Json,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {
        #[sea_orm(
            belongs_to = "super::super::entities::viewer::Entity",
            from = "Column::Username",
            to = "super::super::entities::viewer::Column::Username",
            on_delete = "Cascade"
        )]
        Viewer,
    }
    impl ActiveModelBehavior for ActiveModel {}
}

pub(crate) mod watch {
    use super::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "child_watch")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub username: String,
        pub day: i32,
        pub used_millis: i64,
        pub session: Option<String>,
        pub player: Option<String>,
        pub through: i64,
        pub expires: i64,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {
        #[sea_orm(
            belongs_to = "super::profile::Entity",
            from = "Column::Username",
            to = "super::profile::Column::Username",
            on_delete = "Cascade"
        )]
        Child,
    }
    impl ActiveModelBehavior for ActiveModel {}
}

pub(crate) mod heartbeat {
    use super::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "child_heartbeats")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub session: String,
        #[sea_orm(primary_key, auto_increment = false)]
        pub player: String,
        pub sequence: i64,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {
        #[sea_orm(
            belongs_to = "super::super::entities::session::Entity",
            from = "Column::Session",
            to = "super::super::entities::session::Column::Digest",
            on_delete = "Cascade"
        )]
        Session,
    }
    impl ActiveModelBehavior for ActiveModel {}
}
