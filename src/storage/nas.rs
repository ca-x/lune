//! The published NAS catalog. Source secrets are serialized only inside encrypted snapshots.
use sea_orm::{
    ConnectionTrait, DatabaseTransaction, DbBackend, QuerySelect, entity::prelude::*,
    sea_query::Expr,
};

pub(crate) async fn migrate_browse_projection(tx: &DatabaseTransaction) -> Result<(), DbErr> {
    for (name, data_type) in [
        ("local_year", "INTEGER"),
        ("local_category", "TEXT"),
        ("series_id", "TEXT"),
    ] {
        let postgres = tx.get_database_backend() == DbBackend::Postgres;
        if !postgres
            && tx
                .query_one_raw(sea_orm::Statement::from_string(
                    DbBackend::Sqlite,
                    format!(
                        "SELECT name FROM pragma_table_info('nas_items') WHERE name = '{name}'"
                    ),
                ))
                .await?
                .is_some()
        {
            continue;
        }
        let if_missing = if postgres { "IF NOT EXISTS " } else { "" };
        tx.execute_unprepared(&format!(
            "ALTER TABLE nas_items ADD COLUMN {if_missing}{name} {data_type}"
        ))
        .await?;
    }
    let sources = source::Entity::find()
        .select_only()
        .column(source::Column::Id)
        .into_tuple::<String>()
        .all(tx)
        .await?;
    for source_id in sources {
        let mut rows = item::Entity::find()
            .filter(item::Column::SourceId.eq(source_id))
            .all(tx)
            .await?;
        let previous: Vec<_> = rows
            .iter()
            .map(|row| {
                (
                    row.local_year,
                    row.local_category.clone(),
                    row.series_id.clone(),
                )
            })
            .collect();
        rebuild_browse_projection(&mut rows);
        let changed: Vec<_> = rows
            .iter()
            .zip(previous)
            .filter_map(|(row, (year, category, series))| {
                (row.local_year != year
                    || row.local_category != category
                    || row.series_id != series)
                    .then_some(row)
            })
            .collect();
        for batch in changed.chunks(128) {
            let Some((first, tail)) = batch.split_first() else {
                continue;
            };
            let mut years = Expr::case(item::Column::Id.eq(&first.id), first.local_year);
            let mut categories = Expr::case(
                item::Column::Id.eq(&first.id),
                first.local_category.as_deref(),
            );
            let mut series = Expr::case(item::Column::Id.eq(&first.id), first.series_id.as_deref());
            for row in tail {
                years = years.case(item::Column::Id.eq(&row.id), row.local_year);
                categories =
                    categories.case(item::Column::Id.eq(&row.id), row.local_category.as_deref());
                series = series.case(item::Column::Id.eq(&row.id), row.series_id.as_deref());
            }
            item::Entity::update_many()
                .col_expr(
                    item::Column::LocalYear,
                    years.finally(Expr::col(item::Column::LocalYear)).into(),
                )
                .col_expr(
                    item::Column::LocalCategory,
                    categories
                        .finally(Expr::col(item::Column::LocalCategory))
                        .into(),
                )
                .col_expr(
                    item::Column::SeriesId,
                    series.finally(Expr::col(item::Column::SeriesId)).into(),
                )
                .filter(item::Column::Id.is_in(batch.iter().map(|row| &row.id)))
                .exec(tx)
                .await?;
        }
    }
    Ok(())
}

pub(crate) fn rebuild_browse_projection(rows: &mut [item::Model]) {
    for row in &mut *rows {
        row.local_year = crate::nas::indexed_year(&row.kind, &row.path);
    }
    crate::nas::series::classify(rows);
}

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
        #[serde(skip)]
        pub local_year: Option<i32>,
        #[serde(skip)]
        pub local_category: Option<String>,
        #[serde(skip)]
        pub series_id: Option<String>,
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
