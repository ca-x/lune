//! Ordered, account-scoped Douban shelves for the home library.
use axum::{
    Extension, Json, Router,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    routing::get,
};
use sea_orm::TransactionTrait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{AppState, Error, account::User, discovery::DoubanCatalog, storage};

pub(super) const KIND: &str = "home_douban";
const KEY: &str = "sections";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Section {
    Movies,
    Series,
    Animation,
    Variety,
}

fn defaults(config: &Value) -> Vec<Section> {
    [
        (Section::Movies, "showHotMovies"),
        (Section::Series, "showHotTvShows"),
        (Section::Animation, "showNewAnime"),
        (Section::Variety, "showHotVariety"),
    ]
    .into_iter()
    .filter(|(_, flag)| config["HomePageConfig"][flag].as_bool().unwrap_or(true))
    .map(|(section, _)| section)
    .collect()
}

fn unique(sections: &[Section]) -> bool {
    sections.len() <= 4
        && sections
            .iter()
            .enumerate()
            .all(|(i, s)| !sections[..i].contains(s))
}

pub(super) fn valid_backup(key: &str, value: &Value) -> bool {
    key == KEY && serde_json::from_value::<Vec<Section>>(value.clone()).is_ok_and(|s| unique(&s))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Viewer {
    expected_user: String,
}

async fn access(state: &AppState, user: &User, viewer: &Viewer) -> Result<Value, Error> {
    if user.username != viewer.expected_user {
        return Err(Error(StatusCode::CONFLICT, "Active account changed".into()));
    }
    let config = state.config().await?;
    state
        .plugins
        .service::<DoubanCatalog>()?
        .require(state, &user.username, &config)
        .await?;
    Ok(config)
}

async fn read(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(viewer): Query<Viewer>,
) -> super::Reply {
    let default = defaults(&access(&state, &user, &viewer).await?);
    let saved = storage::item(&state.db, &user.username, KIND, KEY).await?;
    Ok(Json(
        json!({ "sections": saved.unwrap_or_else(|| json!(default)), "defaults": default }),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, untagged)]
enum Edit {
    Choose { sections: Vec<Section> },
    Restore { reset: bool },
}

async fn save(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(viewer): Query<Viewer>,
    headers: HeaderMap,
    Json(edit): Json<Edit>,
) -> super::Reply {
    let default = defaults(&access(&state, &user, &viewer).await?);
    let tx = state.db.begin().await?;
    storage::lock_viewer(&tx, &user.username).await?;
    super::lock_live_session(&tx, &user.username, &headers).await?;
    let sections = match edit {
        Edit::Choose { sections } if unique(&sections) => {
            storage::put(&tx, &user.username, KIND, KEY, json!(sections)).await?;
            sections
        }
        Edit::Restore { reset: true } => {
            storage::remove(&tx, &user.username, KIND, Some(KEY)).await?;
            default.clone()
        }
        _ => return Err(Error::bad("Invalid home categories")),
    };
    tx.commit().await?;
    Ok(Json(json!({ "sections": sections, "defaults": default })))
}

pub(super) fn routes() -> Router<AppState> {
    Router::new().route("/api/home/douban", get(read).put(save))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn original_defaults_follow_home_display_order_and_overrides() {
        use Section::*;
        assert_eq!(defaults(&Value::Null), [Movies, Series, Animation, Variety]);
        assert_eq!(
            defaults(&json!({"HomePageConfig":{"showHotMovies":false,"showNewAnime":false}})),
            [Series, Variety]
        );
    }

    #[test]
    fn imported_sections_accept_an_ordered_subset_including_none() {
        for value in [json!([]), json!(["variety", "movies"])] {
            assert!(valid_backup(KEY, &value));
        }
        for value in [json!(["movies", "movies"]), json!(["other"]), Value::Null] {
            assert!(!valid_backup(KEY, &value));
        }
        assert!(!valid_backup("unexpected", &json!([])));
    }
}
