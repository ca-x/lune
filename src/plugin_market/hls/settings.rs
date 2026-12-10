use axum::{
    Extension, Json, Router,
    extract::{Query, State},
    http::HeaderMap,
    routing::get,
};
use regex::{RegexBuilder, RegexSetBuilder};
use sea_orm::{ConnectionTrait, TransactionTrait};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

use crate::{
    AppState, Error,
    account::{self, User},
    plugins::ViewerCheck,
    storage,
};

pub(crate) const KIND: &str = "hls_ad_settings";
const KEY: &str = "preferences";
const MAX_REGEX_SIZE: usize = 1 << 20;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Settings {
    pub(super) automatic: bool,
    #[serde(default)]
    pub(super) keyword_preset: bool,
    rules: Vec<Rule>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            automatic: true,
            keyword_preset: false,
            rules: Vec::new(),
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    source: String,
    kind: Match,
    pattern: String,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Match {
    Contains,
    Regex,
}

impl Settings {
    pub(super) fn patterns(&self) -> BTreeMap<String, Vec<String>> {
        let mut patterns: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for rule in &self.rules {
            patterns
                .entry(rule.source.clone())
                .or_default()
                .push(match rule.kind {
                    Match::Contains => regex::escape(&rule.pattern),
                    Match::Regex => rule.pattern.clone(),
                });
        }
        for entries in patterns.values_mut() {
            entries.sort_unstable();
            entries.dedup();
        }
        patterns
    }

    fn validate(&self) -> Result<(), Error> {
        if self.rules.len() > 32 {
            return Err(Error::bad("At most 32 ad rules are allowed"));
        }
        for (index, rule) in self.rules.iter().enumerate() {
            let number = index + 1;
            if rule.source.trim().is_empty()
                || rule.source.len() > 512
                || rule.source.chars().any(char::is_control)
                || rule.pattern.trim().is_empty()
                || rule.pattern.len() > 256
                || rule.pattern.chars().any(char::is_control)
            {
                return Err(Error::bad(format!(
                    "Invalid source or pattern in ad rule {number}"
                )));
            }
            if let Match::Regex = rule.kind {
                let re = RegexBuilder::new(&rule.pattern)
                    .size_limit(MAX_REGEX_SIZE)
                    .build()
                    .map_err(|_| {
                        Error::bad(format!("Invalid regular expression in ad rule {number}"))
                    })?;
                if re.is_match("") {
                    return Err(Error::bad(format!(
                        "Ad rule {number} matches an empty string"
                    )));
                }
            }
        }
        for entries in self.patterns().into_values() {
            RegexSetBuilder::new(entries)
                .size_limit(MAX_REGEX_SIZE)
                .build()
                .map_err(|_| Error::bad("The combined ad rules for a source are too complex"))?;
        }
        Ok(())
    }
}

pub(crate) fn valid_backup(key: &str, value: &Value) -> bool {
    key == KEY
        && serde_json::from_value::<Settings>(value.clone())
            .is_ok_and(|settings| settings.validate().is_ok())
}

pub(super) async fn load(db: &impl ConnectionTrait, user: &str) -> Result<Settings, Error> {
    storage::item(db, user, KIND, KEY)
        .await?
        .map(serde_json::from_value)
        .transpose()
        .map(Option::unwrap_or_default)
        .map_err(Error::internal)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Response {
    #[serde(flatten)]
    settings: Settings,
    manual_supported: bool,
    keyword_preset_supported: bool,
}

impl Response {
    fn new(state: &AppState, settings: Settings) -> Self {
        let module = super::super::module(state, super::super::HLS);
        Self {
            settings,
            manual_supported: module
                .as_ref()
                .is_some_and(|module| module.supports_manual()),
            keyword_preset_supported: module.is_some_and(|module| module.supports_keyword_preset()),
        }
    }
}

async fn read(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(check): Query<ViewerCheck>,
) -> Result<Json<Response>, Error> {
    check.verify(&user)?;
    let settings = load(&state.db, &user.username).await?;
    Ok(Json(Response::new(&state, settings)))
}

async fn save(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(check): Query<ViewerCheck>,
    headers: HeaderMap,
    Json(settings): Json<Settings>,
) -> Result<Json<Response>, Error> {
    check.verify(&user)?;
    settings.validate()?;
    let tx = state.db.begin().await?;
    storage::lock_viewer(&tx, &user.username).await?;
    account::lock_live_session(&tx, &user.username, &headers).await?;
    let value = serde_json::to_value(&settings).map_err(Error::internal)?;
    storage::put(&tx, &user.username, KIND, KEY, value).await?;
    tx.commit().await?;
    Ok(Json(Response::new(&state, settings)))
}

pub(in crate::plugin_market) fn routes() -> Router<AppState> {
    Router::new().route("/api/hls-ad-filter/settings", get(read).put(save))
}
