//! Source ranking combines operator weights with bounded observations from the viewer's link.
use crate::{AppState, Error, account::User, catalog};
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode},
    routing::post,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};
use tokio::sync::Semaphore;

const MAX_CANDIDATES: usize = 32;
#[derive(Clone)]
pub(crate) struct SmartSource {
    slots: Arc<Semaphore>,
}
impl Default for SmartSource {
    fn default() -> Self {
        Self {
            slots: Arc::new(Semaphore::new(8)),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, Eq, Hash, PartialEq)]
#[serde(deny_unknown_fields)]
struct Key {
    source: String,
    id: String,
}
impl Key {
    fn valid(&self) -> bool {
        !self.source.trim().is_empty()
            && self.source.len() <= 256
            && !self.id.is_empty()
            && self.id.len() <= 128
            && self
                .id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
    }
}
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Candidate {
    source: String,
    id: String,
    latency_ms: Option<u32>,
    bytes_per_second: Option<u64>,
    required_bytes_per_second: Option<u64>,
    late_fragments: Option<u8>,
    observed_fragments: Option<u8>,
    width: Option<u32>,
    height: Option<u32>,
    #[serde(default)]
    failed: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Candidates {
    candidates: Vec<Candidate>,
    #[serde(default)]
    mode: Mode,
}
#[derive(Serialize)]
struct Ranked {
    order: Vec<Key>,
}

#[derive(Default, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Mode {
    #[default]
    Desktop,
    Mobile,
    Weight,
}

impl SmartSource {
    fn rank(
        &self,
        candidates: Vec<Candidate>,
        weights: &HashMap<String, u64>,
        mode: Mode,
    ) -> Result<Ranked, Error> {
        if candidates.len() > MAX_CANDIDATES {
            return Err(Error::bad("Too many candidates"));
        }
        let mut rows = Vec::new();
        let mut seen = HashSet::new();
        for c in candidates {
            let Some(&weight) = weights.get(&c.source) else {
                continue;
            };
            let key = Key {
                source: c.source.clone(),
                id: c.id.clone(),
            };
            if !key.valid() {
                return Err(Error::bad("Invalid source or title ID"));
            }
            if seen.insert(key.clone()) {
                rows.push((c, key, weight.min(100)));
            }
        }
        let valid = rows.iter().map(|(c, _, _)| c).filter(|c| !c.failed);
        let max_speed = valid
            .clone()
            .filter_map(|c| c.bytes_per_second)
            .filter(|v| *v > 0)
            .max()
            .unwrap_or(1024 * 1024);
        let pings = valid.filter_map(|c| c.latency_ms).filter(|v| *v > 0);
        let min_ping = pings.clone().min().unwrap_or(50);
        let max_ping = pings.max().unwrap_or(1000);
        let mut scored = Vec::with_capacity(rows.len());
        for (c, key, weight) in rows {
            let observed = c.width.is_some()
                || c.height.is_some()
                || c.bytes_per_second.is_some()
                || c.latency_ms.is_some();
            let lacks_headroom = c
                .bytes_per_second
                .zip(c.required_bytes_per_second)
                .is_some_and(|(measured, required)| {
                    // The hls.js ABR factor for remaining on the current level is 0.95.
                    u128::from(measured) * 95 < u128::from(required) * 100
                });
            let frequently_late =
                c.late_fragments
                    .zip(c.observed_fragments)
                    .is_some_and(|(late, total)| {
                        (3..=8).contains(&total) && late <= total && late * 2 > total
                    });
            let too_slow = matches!(mode, Mode::Desktop) && (lacks_headroom || frequently_late);
            let tier = if matches!(mode, Mode::Weight) {
                1
            } else if c.failed {
                0
            } else if too_slow {
                1
            } else if observed {
                3
            } else {
                2
            };
            let priority = match mode {
                Mode::Desktop if observed => desktop_score(
                    &c,
                    Range {
                        max_speed,
                        min_ping,
                        max_ping,
                    },
                    weight,
                ),
                Mode::Mobile => {
                    (weight << 32) as f64 + f64::from(u32::MAX - c.latency_ms.unwrap_or(u32::MAX))
                }
                _ => weight as f64,
            };
            scored.push(((tier, priority), key));
        }
        scored.sort_by(|(a, _), (b, _)| b.0.cmp(&a.0).then_with(|| b.1.total_cmp(&a.1)));
        Ok(Ranked {
            order: scored.into_iter().map(|(_, key)| key).collect(),
        })
    }
}

// Input dimensions come from parsed media headers. LunaTV classifies by display width;
// height is a fallback for clients that only retained the vertical resolution.
fn quality_points(width: Option<u32>, height: Option<u32>) -> f64 {
    match width.filter(|v| *v > 0) {
        Some(w) => match w {
            3840.. => 100.,
            2560.. => 85.,
            1920.. => 75.,
            1280.. => 60.,
            854.. => 40.,
            _ => 20.,
        },
        None => match height.unwrap_or(0) {
            2160.. => 100.,
            1440.. => 85.,
            1080.. => 75.,
            720.. => 60.,
            480.. => 40.,
            1.. => 20.,
            0 => 0.,
        },
    }
}
#[derive(Clone, Copy)]
struct Range {
    max_speed: u64,
    min_ping: u32,
    max_ping: u32,
}
fn desktop_score(candidate: &Candidate, range: Range, weight: u64) -> f64 {
    let quality = quality_points(candidate.width, candidate.height);
    let speed = candidate.bytes_per_second.map_or(30., |v| {
        (v as f64 / range.max_speed as f64 * 100.).clamp(0., 100.)
    });
    let ping = match candidate.latency_ms {
        None | Some(0) => 0.,
        Some(_) if range.max_ping == range.min_ping => 100.,
        Some(ms) => ((f64::from(range.max_ping) - f64::from(ms))
            / (f64::from(range.max_ping) - f64::from(range.min_ping))
            * 100.)
            .clamp(0., 100.),
    };
    let base = ((quality * 0.4 + speed * 0.4 + ping * 0.2) * 100.).round() / 100.;
    base * (1. + (weight as f64 - 50.) * 0.005)
}

async fn service(state: &AppState, user: &User) -> Result<Arc<SmartSource>, Error> {
    if !super::enabled(state, &user.username, "smart-source").await? {
        return Err(Error::forbidden());
    }
    state.plugins.service::<SmartSource>()
}
async fn rank(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Json(input): Json<Candidates>,
) -> Result<Json<Ranked>, Error> {
    let smart = service(&state, &user).await?;
    let weights = catalog::smart_weights(&state, &user.username).await?;
    smart.rank(input.candidates, &weights, input.mode).map(Json)
}
async fn probe(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    headers: HeaderMap,
    Json(key): Json<Key>,
) -> Result<Json<Value>, Error> {
    if !key.valid() {
        return Err(Error::bad("Invalid source or title ID"));
    }
    let smart = state.plugins.service::<SmartSource>()?;
    let session = crate::account::session_digest(&headers)?;
    let film = tokio::time::timeout(
        Duration::from_secs(3),
        catalog::smart_detail(
            &state,
            &user.username,
            &key.source,
            &key.id,
            &session,
            &smart.slots,
        ),
    )
    .await
    .map_err(|_| Error(StatusCode::GATEWAY_TIMEOUT, "Source timed out".into()))??;
    Ok(Json(film))
}
pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/plugins/smart-source/rank", post(rank))
        .route("/api/plugins/smart-source/probe", post(probe))
        .layer(DefaultBodyLimit::max(24 * 1024))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(s: &str) -> Candidate {
        Candidate {
            source: s.into(),
            id: "71".into(),
            ..Candidate::default()
        }
    }
    #[test]
    fn ranking_uses_operator_weights_visible_sources_and_stable_ties() {
        let weights = [("a".into(), 40), ("b".into(), 80), ("c".into(), 80)].into();
        let out = SmartSource::default()
            .rank(
                ["c", "hidden", "a", "b", "c"].map(row).into(),
                &weights,
                Mode::Desktop,
            )
            .unwrap();
        assert_eq!(
            out.order
                .iter()
                .map(|c| c.source.as_str())
                .collect::<Vec<_>>(),
            ["c", "b", "a"]
        );
    }
    #[test]
    fn desktop_golden_scores_match_slow_line_and_missing_samples() {
        let range = Range {
            max_speed: 81920,
            min_ping: 2400,
            max_ping: 3500,
        };
        let mut c = Candidate {
            width: Some(1920),
            bytes_per_second: Some(40960),
            latency_ms: Some(2950),
            ..row("a")
        };
        assert_eq!(desktop_score(&c, range, 50), 60.0);
        assert_eq!(desktop_score(&c, range, 100), 75.0);
        c.bytes_per_second = None;
        c.width = None;
        c.latency_ms = Some(0);
        assert_eq!(desktop_score(&c, range, 50), 12.0);
        c.latency_ms = Some(9000);
        c.width = Some(854);
        assert_eq!(
            desktop_score(
                &c,
                Range {
                    max_speed: 1,
                    min_ping: 9000,
                    max_ping: 9000
                },
                50
            ),
            48.0
        );
        assert_eq!(
            [3840, 2560, 1920, 1280, 854, 853, 0].map(|w| quality_points(Some(w), None)),
            [100., 85., 75., 60., 40., 20., 0.]
        );
    }
    #[test]
    fn slow_batch_uses_its_own_extrema_and_mobile_ties_use_ping() {
        let make = || {
            vec![
                Candidate {
                    width: Some(1920),
                    bytes_per_second: Some(1024),
                    latency_ms: Some(4000),
                    ..row("a")
                },
                Candidate {
                    width: Some(854),
                    bytes_per_second: Some(4096),
                    latency_ms: Some(2100),
                    ..row("b")
                },
                Candidate {
                    failed: true,
                    bytes_per_second: Some(u64::MAX),
                    ..row("bad")
                },
            ]
        };
        let weights = [("a".into(), 70), ("b".into(), 50), ("bad".into(), 100)].into();
        let rank = |mode, w| {
            SmartSource::default()
                .rank(make(), w, mode)
                .unwrap()
                .order
                .remove(0)
                .source
        };
        assert_eq!(rank(Mode::Desktop, &weights), "b");
        assert_eq!(rank(Mode::Mobile, &weights), "a");
        assert_eq!(
            rank(Mode::Mobile, &[("a".into(), 50), ("b".into(), 50)].into()),
            "b"
        );
    }
    #[test]
    fn rejects_out_of_budget_and_caller_weights() {
        assert!(
            SmartSource::default()
                .rank(
                    (0..33).map(|_| row("a")).collect(),
                    &HashMap::new(),
                    Mode::Desktop
                )
                .is_err()
        );
        assert!(
            serde_json::from_value::<Candidate>(
                serde_json::json!({"source":"a","id":"1","weight":100})
            )
            .is_err()
        );
        assert!(
            !Key {
                source: "a".into(),
                id: "../1".into()
            }
            .valid()
        );
    }
}
