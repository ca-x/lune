use sea_orm::entity::prelude::*;

pub(crate) mod viewer {
    use super::*;

    #[derive(
        Clone,
        Copy,
        Debug,
        Default,
        PartialEq,
        Eq,
        EnumIter,
        DeriveActiveEnum,
        serde::Serialize,
        serde::Deserialize,
    )]
    #[sea_orm(rs_type = "i32", db_type = "Integer")]
    #[serde(rename_all = "snake_case")]
    pub enum NameChange {
        #[default]
        #[sea_orm(num_value = 0)]
        Original,
        #[sea_orm(num_value = 1)]
        Managed,
        #[sea_orm(num_value = 2)]
        SelfService,
    }

    impl NameChange {
        fn is_original(&self) -> bool {
            *self == Self::Original
        }
    }

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel, serde::Serialize, serde::Deserialize)]
    #[sea_orm(table_name = "viewers")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub username: String,
        pub hash: String,
        pub admin: bool,
        pub banned: bool,
        pub created: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub login_name: Option<String>,
        #[sea_orm(default_value = 0)]
        #[serde(default, skip_serializing_if = "NameChange::is_original")]
        pub name_change: NameChange,
    }

    impl Model {
        pub fn login_name(&self) -> &str {
            self.login_name.as_deref().unwrap_or(&self.username)
        }

        pub fn accepts_login_name(&self, name: &str) -> bool {
            self.login_name() == name
                || (self.name_change == NameChange::Original && self.username == name)
        }
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}

pub(crate) mod session {
    use super::*;
    #[derive(Clone, Debug, PartialEq, DeriveEntityModel, serde::Serialize, serde::Deserialize)]
    #[sea_orm(table_name = "sessions")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub digest: String,
        #[sea_orm(indexed)]
        pub username: String,
        #[sea_orm(indexed)]
        pub expires: i64,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {
        #[sea_orm(
            belongs_to = "super::viewer::Entity",
            from = "Column::Username",
            to = "super::viewer::Column::Username",
            on_delete = "Cascade"
        )]
        Viewer,
    }
    impl Related<super::viewer::Entity> for Entity {
        fn to() -> RelationDef {
            Relation::Viewer.def()
        }
    }
    impl ActiveModelBehavior for ActiveModel {}
}

pub(crate) mod entry {
    use super::*;
    #[derive(Clone, Debug, PartialEq, DeriveEntityModel, serde::Serialize, serde::Deserialize)]
    #[sea_orm(table_name = "library_entries")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub username: String,
        #[sea_orm(primary_key, auto_increment = false)]
        pub kind: String,
        #[sea_orm(primary_key, auto_increment = false)]
        pub key: String,
        pub value: Json,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {
        #[sea_orm(
            belongs_to = "super::viewer::Entity",
            from = "Column::Username",
            to = "super::viewer::Column::Username",
            on_delete = "Cascade"
        )]
        Viewer,
    }
    impl ActiveModelBehavior for ActiveModel {}
}

pub(crate) mod setting {
    use super::*;
    #[derive(Clone, Debug, PartialEq, DeriveEntityModel, serde::Serialize, serde::Deserialize)]
    #[sea_orm(table_name = "settings")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub key: String,
        pub value: Json,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}

pub(crate) mod invite {
    use super::*;
    #[derive(Clone, Debug, PartialEq, DeriveEntityModel, serde::Serialize, serde::Deserialize)]
    #[sea_orm(table_name = "invites")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub code: String,
        pub creator: String,
        pub created: i64,
        pub expires: i64,
        pub uses: i32,
        pub max_uses: i32,
        pub disabled: bool,
        pub users: Json,
    }
    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}
