//! Site-scoped splice evidence. A snapshot is derived from committed observations.
pub(crate) mod settings;

use super::Module;
use crate::{
    AppState, Error, account,
    catalog::{Catalog, Source},
    plugins, storage,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{StreamExt, stream};
use sea_orm::{ConnectionTrait, TransactionTrait};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};
use url::Url;

pub(crate) const OPTION: &str = "hls-ad-fingerprint";
pub(crate) const KIND: &str = "hls_ad_evidence_v2";
const VERSION: &[u8] = b"lune/hls-ad-evidence/v2\0";
const MAX_RULES: usize = 256;
const MIN_WORKS: usize = 3;
const MAX_WORKS: usize = 16;
const PREFIX_BYTES: usize = 65536;
const MAX_PROBES: usize = 40;

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Episode {
    // Only CMS metadata issued by LUNE can construct this identity.
    pub work: String,
    pub number: usize,
}

#[derive(Deserialize)]
pub(super) struct Group {
    start: usize,
    end: usize,
    shape: u32,
}

#[derive(Deserialize)]
pub(super) struct ProbePlan {
    groups: Vec<Group>,
    targets: BTreeMap<usize, String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub(super) struct Observation {
    start: usize,
    end: usize,
    shape: u32,
    fingerprint: String,
    #[serde(default)]
    prefix_fingerprint: String,
    passed: bool,
    pts_error: f64,
    main_fps: f64,
    insert_fps: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    encoding: Option<String>,
}

#[derive(Serialize)]
struct Probe {
    size: u64,
    prefix: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct Evidence {
    episode: usize,
    source: WorkSource,
    measurement: Observation,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum WorkSource {
    Cms,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Rule {
    works: BTreeMap<String, Evidence>,
    counterexample: Option<Observation>,
}

impl Rule {
    fn confirmed(&self) -> bool {
        self.counterexample.is_none() && self.works.len() >= MIN_WORKS
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Library(BTreeMap<String, Rule>);

impl Library {
    fn record(&mut self, episode: &Episode, events: &[Observation]) -> bool {
        let mut changed = false;
        let enough_to_observe = events.iter().filter(|e| e.passed).count() >= 2;
        for event in events {
            if !valid_observation(event) {
                continue;
            }
            if !self.0.contains_key(&event.fingerprint) {
                if !event.prefix_fingerprint.is_empty()
                    && self.0.values().any(|rule| {
                        rule.confirmed()
                            && rule.works.values().any(|e| {
                                e.measurement.prefix_fingerprint == event.prefix_fingerprint
                            })
                    })
                {
                    tracing::debug!(
                        shape = event.shape,
                        "HLS ad prefix matched but segment size differed"
                    );
                    continue;
                }
                if (event.passed && !enough_to_observe) || self.0.len() >= MAX_RULES {
                    continue;
                }
                self.0.insert(event.fingerprint.clone(), Rule::default());
            }
            let rule = self
                .0
                .get_mut(&event.fingerprint)
                .expect("known fingerprint");
            if rule.counterexample.is_some() {
                continue;
            }
            if !event.passed {
                rule.counterexample = Some(event.clone());
                changed = true;
            } else if rule.works.len() < MAX_WORKS && !rule.works.contains_key(&episode.work) {
                rule.works.insert(
                    episode.work.clone(),
                    Evidence {
                        episode: episode.number,
                        source: WorkSource::Cms,
                        measurement: event.clone(),
                    },
                );
                changed = true;
            }
        }
        changed
    }

    fn decision(&self, events: &[Observation]) -> Vec<(usize, usize)> {
        let eligible: Vec<_> = events
            .iter()
            .filter(|e| {
                e.passed
                    && valid_observation(e)
                    && self
                        .0
                        .get(&e.fingerprint)
                        .is_none_or(|rule| rule.counterexample.is_none())
            })
            .collect();
        eligible
            .iter()
            .filter_map(|e| {
                let confirmed = self.0.get(&e.fingerprint).is_some_and(Rule::confirmed);
                // Two separate inserts must leave and rejoin the same encoding pair.
                let corroborated = || {
                    e.encoding.is_some()
                        && eligible.iter().any(|other| {
                            e.encoding == other.encoding
                                && (e.end < other.start || other.end < e.start)
                        })
                };
                (confirmed || corroborated()).then_some((e.start, e.end))
            })
            .collect()
    }

    fn revision(&self, shapes: &[u32]) -> String {
        let mut digest = Sha256::new();
        digest.update(VERSION);
        for (fp, rule) in &self.0 {
            let observed = rule
                .works
                .values()
                .any(|e| shapes.contains(&e.measurement.shape));
            if rule.confirmed() && observed {
                digest.update(fp.as_bytes());
            }
            if rule
                .counterexample
                .as_ref()
                .is_some_and(|e| observed || shapes.contains(&e.shape))
            {
                digest.update(b"blocked\0");
                digest.update(fp.as_bytes());
            }
        }
        format!("{:x}", digest.finalize())
    }
}

fn valid_id(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
fn valid_work(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
fn valid_observation(e: &Observation) -> bool {
    valid_id(&e.fingerprint)
        && (e.prefix_fingerprint.is_empty() || valid_id(&e.prefix_fingerprint))
        && e.encoding.as_deref().is_none_or(valid_id)
        && (2..=12).contains(&e.end.saturating_sub(e.start))
        && e.pts_error.is_finite()
        && e.pts_error >= 0.0
        && (10.0..=120.0).contains(&e.main_fps)
        && (10.0..=120.0).contains(&e.insert_fps)
        && (!e.passed || e.pts_error <= 2.0 / e.main_fps)
}

pub(crate) fn valid_backup(key: &str, value: &serde_json::Value) -> bool {
    valid_id(key)
        && serde_json::from_value::<Library>(value.clone()).is_ok_and(|library| {
            library.0.len() <= MAX_RULES
                && library.0.iter().all(|(fp, rule)| {
                    valid_id(fp)
                        && rule.works.len() <= MAX_WORKS
                        && rule.works.iter().all(|(work, e)| {
                            valid_work(work)
                                && e.episode > 0
                                && &e.measurement.fingerprint == fp
                                && e.measurement.passed
                                && valid_observation(&e.measurement)
                        })
                        && rule.counterexample.as_ref().is_none_or(|e| {
                            &e.fingerprint == fp && !e.passed && valid_observation(e)
                        })
                })
        })
}

fn library_key(site: &str, source_revision: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(VERSION);
    hash.update((site.len() as u64).to_be_bytes());
    hash.update(site);
    hash.update(source_revision);
    format!("{:x}", hash.finalize())
}

async fn load(db: &impl ConnectionTrait, user: &str, key: &str) -> Result<Library, Error> {
    storage::item(db, user, KIND, key)
        .await?
        .map(serde_json::from_value)
        .transpose()
        .map(|v| v.unwrap_or_default())
        .map_err(Error::internal)
}

async fn record(
    db: &sea_orm::DatabaseConnection,
    user: &str,
    key: &str,
    episode: &Episode,
    events: &[Observation],
) -> Result<Library, Error> {
    let _backup = account::background_write().await;
    let tx = db.begin().await?;
    storage::lock_viewer(&tx, user).await?;
    let mut rules = load(&tx, user, key).await?;
    if rules.record(episode, events) {
        storage::put(
            &tx,
            user,
            KIND,
            key,
            serde_json::to_value(&rules).map_err(Error::internal)?,
        )
        .await?;
    }
    tx.commit().await?;
    // This snapshot includes any more recent committed counterexample.
    load(db, user, key).await
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Stamp {
    #[serde(default)]
    mode: String,
    #[serde(default)]
    shapes: Vec<u32>,
    #[serde(default)]
    revision: String,
}

impl Stamp {
    pub(crate) fn learning(&self) -> bool {
        self.mode.ends_with(":true")
    }

    pub(crate) fn matches_mode(&self, filter: &Filter, site: &str) -> bool {
        self.mode == filter.mode(site) || (self.mode.is_empty() && filter.uses_legacy_mode(site))
    }
}

#[derive(Default)]
pub(crate) struct Filter {
    module: Option<Arc<Module>>,
    advanced: bool,
    first_play: bool,
    automatic_disabled: bool,
    manual: BTreeMap<String, Vec<String>>,
    keyword_preset: bool,
}

impl Filter {
    pub(crate) async fn load(state: &AppState, user: &str) -> Result<Self, Error> {
        let Some(module) = super::hls_filter(state, user).await? else {
            return Ok(Self::default());
        };
        let settings = settings::load(&state.db, user).await?;
        let advanced = module.supports_learning() && plugins::enabled(state, user, OPTION).await?;
        let first_play = module.supports_first_play();
        let keyword_preset = settings.keyword_preset && module.supports_keyword_preset();
        let manual = if module.supports_manual() {
            settings.patterns()
        } else {
            BTreeMap::new()
        };
        Ok(Self {
            module: Some(module),
            advanced,
            first_play,
            automatic_disabled: !settings.automatic,
            manual,
            keyword_preset,
        })
    }

    fn probes(&self) -> bool {
        self.advanced || self.first_play
    }

    pub(crate) fn enabled(&self) -> bool {
        self.module.is_some()
    }

    fn uses_legacy_mode(&self, site: &str) -> bool {
        !self.probes()
            && !self.automatic_disabled
            && !self.manual.contains_key(site)
            && !self.keyword_preset
    }

    fn mode(&self, site: &str) -> String {
        self.module.as_ref().map_or(String::new(), |m| {
            let automatic = !self.automatic_disabled;
            let patterns = self.manual.get(site);
            if automatic && patterns.is_none() && !self.keyword_preset {
                return format!("{}:{}", m.revision(), self.advanced);
            }
            let mut hash = Sha256::new();
            for pattern in patterns.into_iter().flatten() {
                hash.update((pattern.len() as u64).to_be_bytes());
                hash.update(pattern);
            }
            if self.keyword_preset {
                hash.update(b"built-in-keywords/v1\0");
            }
            let rules = hash.finalize();
            format!(
                "{}:manual-v1:{automatic}:{rules:x}:{}",
                m.revision(),
                self.advanced
            )
        })
    }

    pub(crate) fn pending(&self, site: &str) -> Stamp {
        Stamp {
            mode: self.mode(site),
            ..Stamp::default()
        }
    }

    pub(crate) async fn matches(
        &self,
        stamp: &Stamp,
        enabled: bool,
        db: &impl ConnectionTrait,
        user: &str,
        site: &str,
        source_revision: &str,
    ) -> bool {
        if stamp.mode.is_empty() && enabled && self.uses_legacy_mode(site) {
            // The prior release stored only a boolean for basic mode.
            return self.enabled();
        }
        if stamp.mode != self.mode(site) || enabled != self.enabled() {
            return false;
        }
        if !self.advanced || stamp.shapes.is_empty() {
            return true;
        }
        load(db, user, &library_key(site, source_revision))
            .await
            .is_ok_and(|rules| rules.revision(&stamp.shapes) == stamp.revision)
    }

    pub(crate) async fn clean(
        &self,
        state: &AppState,
        context: Media<'_>,
        input: &str,
        base: &Url,
    ) -> (Option<String>, Stamp) {
        let site = &context.source.key;
        let Some(module) = &self.module else {
            return (None, self.pending(site));
        };
        let (automatic, stamp) = if self.automatic_disabled {
            (None, self.pending(site))
        } else {
            self.clean_automatic(state, context, input, base, module)
                .await
        };
        let patterns = self.manual.get(site).map(Vec::as_slice).unwrap_or_default();
        let matched = if self.keyword_preset || !patterns.is_empty() {
            module.clean_rules(
                automatic.as_deref().unwrap_or(input),
                base.as_str(),
                patterns,
                self.keyword_preset,
            )
        } else {
            None
        };
        (matched.or(automatic), stamp)
    }

    async fn clean_automatic(
        &self,
        state: &AppState,
        context: Media<'_>,
        input: &str,
        base: &Url,
        module: &Module,
    ) -> (Option<String>, Stamp) {
        let Media {
            user,
            source,
            source_revision,
            episode,
        } = context;
        let mut stamp = self.pending(&source.key);
        let basic = || module.clean(input, base.as_str());
        let episode = episode.filter(|e| self.advanced && valid_work(&e.work) && e.number > 0);
        if !self.first_play && episode.is_none() {
            return (basic(), stamp);
        }
        let Some(plan) = module
            .probe_plan(input)
            .filter(|p| !p.groups.is_empty() && p.targets.len() <= MAX_PROBES)
        else {
            tracing::debug!("HLS ad probe skipped: no eligible probe plan");
            return (basic(), stamp);
        };
        let key = library_key(&source.key, source_revision);
        if episode.is_some() {
            stamp.shapes = plan
                .groups
                .iter()
                .map(|group| group.shape)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
        }
        let mut probes = BTreeMap::new();
        let planned = plan.targets.len();
        let requests = stream::iter(plan.targets)
            .map(|(i, uri)| probe_target(&state.catalog, source, base, i, uri))
            .buffer_unordered(10);
        let mut requests = std::pin::pin!(requests);
        // A timeout retains completed observations and leaves the remaining ranges untouched.
        let timed_out = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(result) = requests.next().await {
                if let Some((i, probe)) = result {
                    probes.insert(i, probe);
                }
            }
        })
        .await
        .is_err();
        let evidence = serde_json::to_string(&probes)
            .ok()
            .and_then(|data| module.observe(input, &data))
            .unwrap_or_default();
        let evidence: Vec<_> = evidence
            .into_iter()
            .filter(|e| {
                plan.groups
                    .iter()
                    .any(|g| (g.start, g.end, g.shape) == (e.start, e.end, e.shape))
            })
            .collect();
        let snapshot = match episode {
            None => Ok(Library::default()),
            Some(_) if evidence.is_empty() => load(&state.db, user, &key).await,
            Some(episode) => record(&state.db, user, &key, episode, &evidence).await,
        };
        let Ok(snapshot) = snapshot else {
            tracing::debug!("HLS ad probe skipped: evidence unavailable");
            return (module.clean_observed(input, base.as_str(), &[]), stamp);
        };
        stamp.revision = snapshot.revision(&stamp.shapes);
        let ranges = snapshot.decision(&evidence);
        let filtered = module.clean_observed(input, base.as_str(), &ranges);
        tracing::debug!(
            candidates = plan.groups.len(),
            planned,
            completed = probes.len(),
            timed_out,
            observations = evidence.len(),
            verified = evidence.iter().filter(|event| event.passed).count(),
            selected = ranges.len(),
            rewritten = filtered.is_some(),
            "HLS ad probe outcome"
        );
        (filtered, stamp)
    }
}

pub(crate) struct Media<'a> {
    pub user: &'a str,
    pub source: &'a Source,
    pub source_revision: &'a str,
    pub episode: Option<&'a Episode>,
}

async fn probe_target(
    catalog: &Catalog,
    source: &Source,
    base: &Url,
    index: usize,
    uri: String,
) -> Option<(usize, Probe)> {
    let url = base.join(&uri).ok()?;
    if url.origin() != base.origin() || url.password().is_some() || !url.username().is_empty() {
        return None;
    }
    let mut headers = HeaderMap::new();
    headers.insert(header::RANGE, HeaderValue::from_static("bytes=0-65535"));
    headers.insert(
        header::ACCEPT_ENCODING,
        HeaderValue::from_static("identity"),
    );
    let origin = url.origin();
    let (target, response) = catalog
        .hls_probe_response(source, url, headers)
        .await
        .ok()?;
    if target.origin() != origin {
        return None;
    }
    read_probe(response).await.map(|probe| (index, probe))
}

async fn read_probe(mut response: reqwest::Response) -> Option<Probe> {
    let size = probe_size(response.status(), response.headers())?;
    let mut prefix = Vec::with_capacity(PREFIX_BYTES);
    while let Some(chunk) = response.chunk().await.ok()? {
        let remaining = PREFIX_BYTES - prefix.len();
        if response.status() == StatusCode::OK && chunk.len() >= remaining {
            prefix.extend_from_slice(&chunk[..remaining]);
            break;
        }
        if chunk.len() > remaining {
            return None;
        }
        prefix.extend_from_slice(&chunk);
    }
    (prefix.len() == PREFIX_BYTES).then(|| Probe {
        size,
        prefix: STANDARD.encode(prefix),
    })
}

fn probe_size(status: StatusCode, headers: &HeaderMap) -> Option<u64> {
    if headers
        .get(header::CONTENT_ENCODING)
        .is_some_and(|value| !value.as_bytes().eq_ignore_ascii_case(b"identity"))
    {
        return None;
    }
    let length = headers.get(header::CONTENT_LENGTH);
    let size = match status {
        StatusCode::OK if !headers.contains_key(header::CONTENT_RANGE) => {
            length?.to_str().ok()?.parse::<u64>().ok()?
        }
        StatusCode::PARTIAL_CONTENT => {
            if let Some(length) = length
                && length.to_str().ok()?.parse::<usize>().ok()? != PREFIX_BYTES
            {
                return None;
            }
            let range = headers.get(header::CONTENT_RANGE)?.to_str().ok()?;
            let (unit, interval) = range.split_once(' ')?;
            if !unit.eq_ignore_ascii_case("bytes") {
                return None;
            }
            interval.strip_prefix("0-65535/")?.parse::<u64>().ok()?
        }
        _ => return None,
    };
    (size > PREFIX_BYTES as u64).then_some(size)
}

#[cfg(test)]
mod tests;
