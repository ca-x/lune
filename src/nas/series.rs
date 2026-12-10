//! Recognize episodes in scanned folders without grouping unrelated films by title alone.
use super::index::Item;
use crate::{Error, storage::nas::item as file};
use mediascrape::{FilenameParser, MediaKind, SimpleParser};
use sea_orm::{ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::LazyLock;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Summary {
    pub id: String,
    pub title: String,
    pub count: usize,
    pub metadata_id: String,
}

#[derive(Serialize)]
pub(super) struct Episode {
    pub id: String,
    pub name: String,
    pub season: u32,
    pub number: u32,
}

#[derive(Serialize)]
pub(super) struct Series {
    #[serde(flatten)]
    pub summary: Summary,
    pub episodes: Vec<Episode>,
    #[serde(skip)]
    season_folders: HashSet<String>,
}

#[derive(Default)]
pub(super) struct BrowseSeries {
    pub current: Option<Summary>,
    pub entries: HashMap<String, Summary>,
}

#[derive(sea_orm::FromQueryResult)]
struct Entry {
    id: String,
    path: String,
    name: String,
    parent_id: String,
    kind: String,
}

fn positive_number(stem: &str) -> Option<u32> {
    let digits = stem.trim();
    if digits.len() > 4 || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits
        .parse()
        .ok()
        .filter(|number| (1..1900).contains(number))
}

pub(super) fn season_folder(name: &str) -> Option<u32> {
    let name = name.trim().to_ascii_lowercase();
    static SEASON: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?:^|[._ -])(?:season[._ -]*|s)([0-9]{1,2})$|^第([0-9]{1,2})季$")
            .expect("season folder pattern")
    });
    if let Some(parts) = SEASON.captures(&name) {
        return parts.get(1).or(parts.get(2))?.as_str().parse().ok();
    }
    let (first, last) = name.strip_suffix('集')?.split_once('-')?;
    (positive_number(first)? <= positive_number(last)?).then_some(1)
}

fn tagged_episode(stem: &str) -> Option<u32> {
    static EPISODE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"^(?:\[[^\]]+\])+\s*([0-9]{1,3})(?:\s|$)")
            .expect("tagged episode pattern")
    });
    positive_number(EPISODE.captures(stem)?.get(1)?.as_str())
}

fn numbered_release(stem: &str) -> Option<u32> {
    static PREFIX: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)^([0-9]{1,3})[._ -]+(?:[0-9]{3,4}p|4k|web[._-]?(?:dl|rip)|blu[._-]?ray)(?:$|[._ -])")
            .expect("episode number followed by release information")
    });
    positive_number(PREFIX.captures(stem)?.get(1)?.as_str())
}

fn release_episode_suffix(stem: &str) -> Option<u32> {
    static SUFFIX: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)[._ -][0-9]{3,4}p[._ -]+([0-9]{1,3})$")
            .expect("episode number at end of release information")
    });
    positive_number(SUFFIX.captures(stem)?.get(1)?.as_str())
}

fn identify(
    folder_id: &str,
    folder_name: &str,
    videos: &[(Option<u32>, &Entry)],
) -> Option<Series> {
    let mut named: BTreeMap<String, (String, Vec<_>)> = BTreeMap::new();
    let mut bare = Vec::new();
    let folder_title = SimpleParser.parse(folder_name).map_or_else(
        || super::metadata::clean_title(folder_name),
        |parsed| super::metadata::clean_title(&parsed.title),
    );
    for &(season, row) in videos {
        let stem = row
            .name
            .rsplit_once('.')
            .map_or(row.name.as_str(), |(stem, _)| stem);
        if let Some(number) = positive_number(stem).or_else(|| numbered_release(stem)) {
            bare.push((season, number, row));
            continue;
        }
        let parsed = SimpleParser.parse(&row.path);
        let episode = season
            .and_then(|_| tagged_episode(stem))
            .or_else(|| parsed.as_ref()?.episode)
            .or_else(|| release_episode_suffix(stem))
            .filter(|number| *number > 0);
        if let Some(number) = episode {
            let title = if season.is_some() {
                folder_title.as_str()
            } else {
                parsed.as_ref().map_or("", |parsed| parsed.title.as_str())
            };
            let key = title
                .to_lowercase()
                .chars()
                .filter(|c| c.is_alphanumeric())
                .collect::<String>();
            if !key.is_empty() {
                named
                    .entry(key)
                    .or_insert_with(|| (title.to_owned(), Vec::new()))
                    .1
                    .push((
                        season.or_else(|| parsed.as_ref()?.season).unwrap_or(1),
                        number,
                        row,
                    ));
            }
        }
    }
    let named_count = |entries: &[(u32, u32, &Entry)]| -> usize {
        entries
            .iter()
            .map(|(s, n, _)| (*s, *n))
            .collect::<BTreeSet<_>>()
            .len()
    };
    let mut ranked: Vec<_> = named.into_values().collect();
    ranked.sort_by_key(|(_, rows)| std::cmp::Reverse(named_count(rows)));
    let (title, anchored) = if let Some((title, rows)) = ranked.first()
        && (named_count(rows) >= 2 || !bare.is_empty() && rows.len() + bare.len() == videos.len())
        && ranked
            .get(1)
            .is_none_or(|(_, other)| named_count(other) < named_count(rows))
    {
        (title.clone(), rows.as_slice())
    } else if ranked.is_empty() && bare.len() >= 3 && bare.len() == videos.len() {
        for season in bare
            .iter()
            .map(|(season, _, _)| season)
            .collect::<BTreeSet<_>>()
        {
            let numbers: BTreeSet<_> = bare
                .iter()
                .filter_map(|(s, n, _)| (s == season).then_some(*n))
                .collect();
            let count = numbers.len() as u32;
            if !numbers.into_iter().eq(1..=count) {
                return None;
            }
        }
        (folder_title, &[][..])
    } else {
        return None;
    };
    let seasons: BTreeSet<_> = anchored.iter().map(|(season, _, _)| *season).collect();
    let base_season = seasons.first().copied().filter(|_| seasons.len() == 1);
    let mut by_number = BTreeMap::new();
    for &(season, number, row) in anchored {
        by_number.entry((season, number)).or_insert(row);
    }
    for (season, number, row) in bare {
        if let Some(season) = season
            .or(base_season)
            .or_else(|| seasons.is_empty().then_some(1))
        {
            by_number.entry((season, number)).or_insert(row);
        }
    }
    if by_number.len() < 2 {
        return None;
    }
    let metadata_id = by_number.first_key_value()?.1.id.clone();
    let season_folders = by_number
        .values()
        .filter(|row| row.parent_id != folder_id)
        .map(|row| row.parent_id.clone())
        .collect();
    let episodes: Vec<_> = by_number
        .into_iter()
        .map(|((season, number), row)| Episode {
            id: row.id.clone(),
            name: row.name.clone(),
            season,
            number,
        })
        .collect();
    Some(Series {
        summary: Summary {
            id: folder_id.to_owned(),
            title,
            count: episodes.len(),
            metadata_id,
        },
        episodes,
        season_folders,
    })
}

/// Rebuild the browse projection for a complete source after scan, restore or migration.
pub(crate) fn classify(rows: &mut [file::Model]) {
    let (members, single_videos) = {
        let folders: HashMap<_, _> = rows
            .iter()
            .filter(|row| row.kind == "folder")
            .map(|row| (row.id.as_str(), row))
            .collect();
        let seasons: HashMap<_, _> = folders
            .values()
            .filter_map(|folder| {
                Some((
                    folder.id.as_str(),
                    (folder.parent_id.as_deref()?, season_folder(&folder.name)?),
                ))
            })
            .collect();
        let entries: Vec<_> = rows
            .iter()
            .filter(|row| row.kind == "video")
            .filter_map(|row| {
                Some(Entry {
                    id: row.id.clone(),
                    path: row.path.clone(),
                    name: row.name.clone(),
                    parent_id: row.parent_id.clone()?,
                    kind: row.kind.clone(),
                })
            })
            .collect();
        let mut candidates: HashMap<&str, Vec<_>> = HashMap::new();
        let mut single_videos = HashMap::new();
        for row in &entries {
            let parent = row.parent_id.as_str();
            candidates.entry(parent).or_default().push((None, row));
            single_videos
                .entry(parent)
                .and_modify(|only| *only = None)
                .or_insert(Some(row));
            if let Some(&(show, season)) = seasons.get(parent) {
                candidates
                    .entry(show)
                    .or_default()
                    .push((Some(season), row));
            }
        }
        let mut groups = Vec::new();
        for (id, mut videos) in candidates {
            let Some(folder) = folders.get(id) else {
                continue;
            };
            if videos.len() < 2 {
                continue;
            }
            videos.sort_by_key(|(season, row)| {
                (season.is_some(), row.name.as_str(), row.id.as_str())
            });
            if let Some(group) = identify(id, &folder.name, &videos) {
                groups.push(group);
            }
        }
        // A recognized show takes precedence over a group inferred for one of its seasons.
        groups.sort_by_key(|group| {
            std::cmp::Reverse(folders[group.summary.id.as_str()].path.split('/').count())
        });
        let mut members = HashMap::new();
        for group in groups {
            let id = group.summary.id;
            let year = folders[id.as_str()].local_year;
            for member in group
                .episodes
                .into_iter()
                .map(|episode| episode.id)
                .chain(group.season_folders)
                .chain(std::iter::once(id.clone()))
            {
                members.insert(member, (id.clone(), year));
            }
        }
        let single_videos = single_videos
            .into_iter()
            .filter_map(|(folder, only)| {
                let video = only?;
                (!members.contains_key(&video.id))
                    .then(|| (folder.to_owned(), video_category(&video.path)))
            })
            .collect::<HashMap<_, _>>();
        (members, single_videos)
    };
    for row in rows {
        let group = members.get(&row.id);
        row.series_id = group.map(|(id, _)| id.clone());
        row.local_category = match row.kind.as_str() {
            _ if group.is_some() => Some("series"),
            "video" => Some(video_category(&row.path)),
            "folder" => single_videos.get(&row.id).copied(),
            _ => None,
        }
        .map(str::to_owned);
        if let Some((_, year)) = group {
            row.local_year = row.local_year.or(*year);
        }
    }
}

fn video_category(path: &str) -> &'static str {
    if SimpleParser
        .parse(path)
        .is_some_and(|query| query.kind != MediaKind::Movie)
    {
        "series"
    } else {
        "movie"
    }
}

async fn children(
    db: &impl ConnectionTrait,
    source: &str,
    parents: &[&str],
    kind: Option<&str>,
) -> Result<Vec<Entry>, Error> {
    if parents.is_empty() {
        return Ok(Vec::new());
    }
    let rows = file::Entity::find()
        .select_only()
        .columns([
            file::Column::Id,
            file::Column::Path,
            file::Column::Name,
            file::Column::ParentId,
            file::Column::Kind,
        ])
        .filter(file::Column::SourceId.eq(source))
        .filter(file::Column::ParentId.is_in(parents.iter().copied()));
    let rows = match kind {
        Some(kind) => rows.filter(file::Column::Kind.eq(kind)),
        None => rows,
    };
    Ok(rows
        .order_by_asc(file::Column::Name)
        .order_by_asc(file::Column::Id)
        .into_model::<Entry>()
        .all(db)
        .await?)
}

async fn groups(
    db: &impl ConnectionTrait,
    source: &str,
    folders: &[&Item],
) -> Result<HashMap<String, Series>, Error> {
    let ids: Vec<_> = folders.iter().map(|folder| folder.id.as_str()).collect();
    let direct = children(db, source, &ids, None).await?;
    let seasons: HashMap<_, _> = direct
        .iter()
        .filter(|entry| entry.kind == "folder")
        .filter_map(|entry| {
            Some((
                entry.id.as_str(),
                (entry.parent_id.as_str(), season_folder(&entry.name)?),
            ))
        })
        .collect();
    let nested = children(
        db,
        source,
        &seasons.keys().copied().collect::<Vec<_>>(),
        Some("video"),
    )
    .await?;
    let mut videos: HashMap<&str, Vec<_>> = HashMap::new();
    for row in direct.iter().filter(|entry| entry.kind == "video") {
        videos.entry(&row.parent_id).or_default().push((None, row));
    }
    for row in &nested {
        if let Some(&(folder, season)) = seasons.get(row.parent_id.as_str()) {
            videos.entry(folder).or_default().push((Some(season), row));
        }
    }
    Ok(folders
        .iter()
        .filter_map(|folder| {
            Some((
                folder.id.clone(),
                identify(&folder.id, &folder.name, videos.get(folder.id.as_str())?)?,
            ))
        })
        .collect())
}

async fn folders(
    db: &impl ConnectionTrait,
    source: &str,
    ids: HashSet<&str>,
) -> Result<Vec<Item>, Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    Ok(file::Entity::find()
        .filter(file::Column::SourceId.eq(source))
        .filter(file::Column::Kind.eq("folder"))
        .filter(file::Column::Id.is_in(ids))
        .all(db)
        .await?
        .into_iter()
        .map(Item::from)
        .collect())
}

pub(super) async fn browse(
    db: &impl ConnectionTrait,
    source: &str,
    parent: Option<&str>,
    rows: &[Item],
) -> Result<BrowseSeries, Error> {
    let parent_folders = folders(db, source, parent.into_iter().collect()).await?;
    let current_id = parent_folders
        .first()
        .and_then(|row| row.series_id.as_deref());
    let ids = rows
        .iter()
        .filter_map(|row| row.series_id.as_deref())
        .chain(current_id)
        .collect();
    let folder_rows = folders(db, source, ids).await?;
    let groups = groups(db, source, &folder_rows.iter().collect::<Vec<_>>()).await?;
    let current = current_id
        .and_then(|id| groups.get(id))
        .map(|group| group.summary.clone());
    let entries = rows
        .iter()
        .filter_map(|row| {
            let group = groups.get(row.series_id.as_deref()?)?;
            Some((row.id.clone(), group.summary.clone()))
        })
        .collect();
    Ok(BrowseSeries { current, entries })
}

pub(super) async fn for_item(
    db: &impl ConnectionTrait,
    row: &Item,
) -> Result<Option<Series>, Error> {
    let Some(id) = row.series_id.as_deref() else {
        return Ok(None);
    };
    if row.id == id {
        return Ok(groups(db, &row.source_id, &[row]).await?.remove(&row.id));
    }
    let folders = folders(db, &row.source_id, HashSet::from([id])).await?;
    let Some(folder) = folders.first() else {
        return Ok(None);
    };
    Ok(groups(db, &row.source_id, &[folder]).await?.remove(id))
}
