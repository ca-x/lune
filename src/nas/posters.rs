//! Read indexed JPEG covers from single-film folders and recognized series folders.
use super::{BrowseMedia, Result, access, index, transport};
use crate::{AppState, Error, account::User, storage::nas::item as file};
use axum::{
    Extension,
    body::Bytes,
    extract::{Path, Query, State},
    http::{StatusCode, header},
    response::IntoResponse,
};
use moka::future::Cache;
use sea_orm::{ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, QuerySelect};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, LazyLock},
    time::Duration,
};

const IMAGE_LIMIT: usize = 8 * 1024 * 1024;
type Version = (String, i64, String);
static IMAGES: LazyLock<Cache<Version, Bytes>> = LazyLock::new(|| {
    Cache::builder()
        .max_capacity(32 * 1024 * 1024)
        .weigher(|_: &Version, data: &Bytes| data.len() as u32 + 512)
        .time_to_live(Duration::from_secs(3600))
        .build()
});

pub(super) fn priority(name: &str) -> Option<u8> {
    let (stem, extension) = name.rsplit_once('.')?;
    if !extension.eq_ignore_ascii_case("jpg") && !extension.eq_ignore_ascii_case("jpeg") {
        return None;
    }
    ["poster", "front", "cover", "folder"]
        .iter()
        .position(|name| stem.eq_ignore_ascii_case(name))
        .map(|n| n as u8)
}

pub(super) async fn for_items(
    db: &impl ConnectionTrait,
    source: &str,
    items: &[index::Item],
) -> Result<HashMap<String, String>> {
    let movie_parents: HashSet<_> = items
        .iter()
        .filter(|row| row.series_id.is_none())
        .filter_map(movie_folder)
        .collect();
    let movie_folders: HashSet<_> = file::Entity::find()
        .select_only()
        .column(file::Column::Id)
        .filter(file::Column::SourceId.eq(source))
        .filter(file::Column::Id.is_in(movie_parents))
        .filter(file::Column::Kind.eq("folder"))
        .filter(file::Column::LocalCategory.eq("movie"))
        .into_tuple::<String>()
        .all(db)
        .await?
        .into_iter()
        .collect();
    let folders: HashSet<_> = movie_folders
        .iter()
        .map(String::as_str)
        .chain(items.iter().filter_map(|row| row.series_id.as_deref()))
        .collect();
    if folders.is_empty() {
        return Ok(HashMap::new());
    }
    let covers = file::Entity::find()
        .filter(file::Column::SourceId.eq(source))
        .filter(file::Column::Kind.eq("poster"))
        .filter(file::Column::ParentId.is_in(folders))
        .filter(file::Column::Size.lte(IMAGE_LIMIT as i64))
        .all(db)
        .await?;
    let mut best = HashMap::new();
    for image in &covers {
        let Some((folder, rank)) = image.parent_id.as_deref().zip(priority(&image.name)) else {
            continue;
        };
        let ranked = (rank, image.name.as_str(), image.id.as_str());
        let cover = best.entry(folder).or_insert(ranked);
        *cover = (*cover).min(ranked);
    }
    Ok(items
        .iter()
        .filter_map(|row| {
            let parent = row
                .series_id
                .as_deref()
                .or_else(|| movie_folder(row).filter(|id| movie_folders.contains(*id)))?;
            let (_, _, poster) = best.get(parent)?;
            Some((
                row.id.clone(),
                format!("/api/nas/posters/{poster}?source={source}"),
            ))
        })
        .collect())
}

fn movie_folder(row: &index::Item) -> Option<&str> {
    match row.kind.as_str() {
        "folder" => Some(&row.id),
        "video" => row.parent_id.as_deref(),
        _ => None,
    }
}

pub(super) async fn image(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(id): Path<String>,
    Query(query): Query<BrowseMedia>,
) -> Result<impl IntoResponse> {
    access(&state, &user, false).await?;
    let (source, item) = index::media(&state.db, &query.source, &id).await?;
    if item.kind != "poster" || item.size > IMAGE_LIMIT as i64 {
        return Err(Error(StatusCode::NOT_FOUND, "Poster not found".into()));
    }
    let read = async { transport::read_poster(&source, &item.path, IMAGE_LIMIT).await };
    let bytes = if item.modified.is_empty() || item.size < 0 {
        read.await?
    } else {
        IMAGES
            .try_get_with((id, item.size, item.modified), read)
            .await
            .map_err(|error: Arc<Error>| Error(error.0, error.1.clone()))?
    };
    Ok((
        [
            (header::CONTENT_TYPE, "image/jpeg"),
            (header::CACHE_CONTROL, "private, no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        bytes,
    ))
}
