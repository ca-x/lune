use sea_orm::{ConnectionTrait, DatabaseTransaction, DbErr, Schema, entity::prelude::*};

pub(crate) async fn migrate(tx: &DatabaseTransaction, schema: &Schema) -> Result<(), DbErr> {
    let backend = tx.get_database_backend();
    for mut table in [
        schema.create_table_from_entity(profile::Entity),
        schema.create_table_from_entity(watch::Entity),
        schema.create_table_from_entity(heartbeat::Entity),
        schema.create_table_from_entity(time_policy::Entity),
        schema.create_table_from_entity(time_schedule::Entity),
        schema.create_table_from_entity(settings::Entity),
    ] {
        tx.execute_raw(backend.build(table.if_not_exists())).await?;
    }
    tx.execute_raw(
        backend.build(
            sea_orm::sea_query::Index::create()
                .name("child_viewing_settings_policy")
                .table(settings::Entity)
                .col(settings::Column::TimePolicyId)
                .if_not_exists(),
        ),
    )
    .await?;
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
        #[sea_orm(has_one = "super::settings::Entity")]
        Settings,
    }
    impl Related<super::settings::Entity> for Entity {
        fn to() -> RelationDef {
            Relation::Settings.def()
        }
    }
    impl ActiveModelBehavior for ActiveModel {}
}

pub(crate) mod time_policy {
    use super::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "child_time_policies")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: String,
        #[sea_orm(unique)]
        pub name: String,
        pub weekday_minutes: i32,
        pub weekend_minutes: i32,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {
        #[sea_orm(has_one = "super::time_schedule::Entity")]
        Schedule,
    }
    impl Related<super::time_schedule::Entity> for Entity {
        fn to() -> RelationDef {
            Relation::Schedule.def()
        }
    }
    impl ActiveModelBehavior for ActiveModel {}
}

pub(crate) mod time_schedule {
    use super::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "child_time_policy_schedules")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub policy_id: String,
        pub windows: Json,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {
        #[sea_orm(
            belongs_to = "super::time_policy::Entity",
            from = "Column::PolicyId",
            to = "super::time_policy::Column::Id",
            on_delete = "Cascade"
        )]
        Policy,
    }
    impl Related<super::time_policy::Entity> for Entity {
        fn to() -> RelationDef {
            Relation::Policy.def()
        }
    }
    impl ActiveModelBehavior for ActiveModel {}
}

pub(crate) mod settings {
    use super::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "child_viewing_settings")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub username: String,
        pub time_policy_id: Option<String>,
        pub allowed_types: Json,
        pub suggested_keywords: Json,
        pub content_revision: String,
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
        #[sea_orm(
            belongs_to = "super::time_policy::Entity",
            from = "Column::TimePolicyId",
            to = "super::time_policy::Column::Id",
            on_delete = "Restrict"
        )]
        TimePolicy,
    }
    impl Related<super::profile::Entity> for Entity {
        fn to() -> RelationDef {
            Relation::Child.def()
        }
    }
    impl Related<super::time_policy::Entity> for Entity {
        fn to() -> RelationDef {
            Relation::TimePolicy.def()
        }
    }
    impl ActiveModelBehavior for ActiveModel {}
}

pub(crate) mod logout {
    use super::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "child_quota_logout")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub username: String,
        pub day: i32,
        pub deadline: Option<i64>,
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
