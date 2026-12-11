//! Progressive playback of an episode that is still being cached. The plan lists
//! every asset of the chosen variant and lives on the job record; the in-memory
//! board tracks which assets are on disk, which are being fetched, and where the
//! viewer is so download workers read ahead of playback.
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::Notify;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct PlanAsset {
    pub(super) name: String,
    pub(super) url: String,
    pub(super) segment: bool,
}

/// The chosen media playlist, with every URI replaced by a cache asset name.
/// Kept on the job record so a paused job can still serve its missing segments.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct Plan {
    pub(super) media_revision: String,
    #[serde(default)]
    pub(super) filter_ads: bool,
    #[serde(default)]
    pub(super) ad_rules: crate::plugin_market::hls::Stamp,
    #[serde(default)]
    pub(super) source_revision: String,
    #[serde(default)]
    pub(super) ad_skipped: bool,
    pub(super) manifest: String,
    pub(super) ua: String,
    pub(super) assets: Vec<PlanAsset>,
}

impl Plan {
    pub(super) fn index(&self, name: &str) -> Option<usize> {
        self.assets.iter().position(|asset| asset.name == name)
    }
    pub(super) fn names(&self) -> Vec<String> {
        self.assets.iter().map(|asset| asset.name.clone()).collect()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Claim {
    /// Already on disk with this size.
    Done(u64),
    /// The caller now owns the download and must call `finish`.
    Mine,
    /// Another reader or worker is fetching it.
    Busy,
}

#[derive(Default)]
struct Board {
    done: Vec<Option<(u64, String)>>,
    busy: Vec<bool>,
    focus: usize,
}

pub(super) struct Live {
    pub(super) owner: String,
    pub(super) source: String,
    pub(super) plan: Arc<Plan>,
    board: Mutex<Board>,
    changed: Notify,
}

impl Live {
    pub(super) fn new(owner: &str, source: &str, plan: Plan) -> Self {
        let len = plan.assets.len();
        Self {
            owner: owner.to_owned(),
            source: source.to_owned(),
            plan: Arc::new(plan),
            board: Mutex::new(Board {
                done: vec![None; len],
                busy: vec![false; len],
                focus: 0,
            }),
            changed: Notify::new(),
        }
    }
    fn board(&self) -> std::sync::MutexGuard<'_, Board> {
        self.board
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }
    pub(super) fn len(&self) -> usize {
        self.plan.assets.len()
    }
    pub(super) fn claim(&self, index: usize) -> Claim {
        let mut board = self.board();
        if let Some((bytes, _)) = board.done[index] {
            Claim::Done(bytes)
        } else if board.busy[index] {
            Claim::Busy
        } else {
            board.busy[index] = true;
            Claim::Mine
        }
    }
    pub(super) fn release(&self, index: usize) {
        self.board().busy[index] = false;
        self.changed.notify_waiters();
    }
    pub(super) fn finish(&self, index: usize, bytes: u64, digest: String) {
        let mut board = self.board();
        board.done[index] = Some((bytes, digest));
        board.busy[index] = false;
        drop(board);
        self.changed.notify_waiters();
    }
    /// The viewer asked for this segment; workers move their reading position here.
    pub(super) fn focus(&self, index: usize) {
        let mut board = self.board();
        if self.plan.assets[index].segment && board.focus != index {
            board.focus = index;
            drop(board);
            self.changed.notify_waiters();
        }
    }
    /// Pick the next missing asset: keys and init sections first, then segments
    /// from the viewer's position forward, then the earlier part of the episode.
    pub(super) fn next(&self) -> Option<usize> {
        let mut board = self.board();
        let len = self.len();
        let free = |board: &Board, i: usize| board.done[i].is_none() && !board.busy[i];
        let pick = (0..len)
            .find(|&i| !self.plan.assets[i].segment && free(&board, i))
            .or_else(|| {
                (0..len)
                    .map(|n| (board.focus + n) % len)
                    .find(|&i| free(&board, i))
            })?;
        board.busy[pick] = true;
        Some(pick)
    }
    pub(super) fn complete(&self) -> bool {
        self.board().done.iter().all(Option::is_some)
    }
    /// Wait until another task changes the board, bounded so callers re-check.
    pub(super) async fn changed(&self, bound: Duration) {
        let _ = tokio::time::timeout(bound, self.changed.notified()).await;
    }
    pub(super) fn coverage(&self) -> Option<super::hls::Coverage> {
        let done: Vec<_> = self
            .board()
            .done
            .iter()
            .map(|asset| asset.as_ref().is_some_and(|(bytes, _)| *bytes > 0))
            .collect();
        super::hls::coverage(
            &self.plan.manifest,
            self.plan
                .assets
                .iter()
                .zip(done)
                .filter_map(|(asset, done)| done.then_some(asset.name.as_str())),
        )
    }
    /// Finished assets as (name, bytes, sha256), in playlist order.
    pub(super) fn finished(&self) -> Vec<(String, u64, String)> {
        let board = self.board();
        self.plan
            .assets
            .iter()
            .zip(&board.done)
            .filter_map(|(asset, done)| {
                done.as_ref()
                    .map(|(bytes, digest)| (asset.name.clone(), *bytes, digest.clone()))
            })
            .collect()
    }
}

/// A viewer's claim on one asset. Dropping it without `finish` (for example
/// when the browser cancels the request) frees the asset for the workers.
pub(super) struct Hold {
    live: Arc<Live>,
    index: usize,
    open: bool,
}

impl Hold {
    pub(super) fn new(live: Arc<Live>, index: usize) -> Self {
        Self {
            live,
            index,
            open: true,
        }
    }
    pub(super) fn finish(mut self, bytes: u64, digest: String) {
        self.open = false;
        self.live.finish(self.index, bytes, digest);
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        if self.open {
            self.live.release(self.index);
        }
    }
}

/// Live boards by cache id. A board exists only while its job runs.
pub(super) type Boards = Arc<Mutex<HashMap<String, Arc<Live>>>>;

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(segments: usize) -> Plan {
        let mut assets = vec![PlanAsset {
            name: "1.key".into(),
            url: "https://x/k".into(),
            segment: false,
        }];
        for i in 0..segments {
            assets.push(PlanAsset {
                name: format!("{}.ts", i + 2),
                url: format!("https://x/{i}.ts"),
                segment: true,
            });
        }
        Plan {
            media_revision: "m".into(),
            filter_ads: false,
            ad_rules: Default::default(),
            source_revision: String::new(),
            ad_skipped: false,
            manifest: String::new(),
            ua: String::new(),
            assets,
        }
    }

    #[test]
    fn workers_take_keys_first_then_read_from_the_viewer_position() {
        let live = Live::new("u", "s", plan(6));
        assert_eq!(live.next(), Some(0));
        live.finish(0, 16, "k".into());
        live.focus(4);
        assert_eq!(live.next(), Some(4));
        assert_eq!(live.next(), Some(5));
        assert_eq!(live.next(), Some(6));
        // Past the end the workers wrap to the part before the viewer.
        assert_eq!(live.next(), Some(1));
    }

    #[test]
    fn a_claimed_asset_is_not_downloaded_twice() {
        let live = Live::new("u", "s", plan(2));
        assert_eq!(live.claim(1), Claim::Mine);
        assert_eq!(live.claim(1), Claim::Busy);
        live.release(1);
        assert_eq!(live.claim(1), Claim::Mine);
        live.finish(1, 10, "d".into());
        assert_eq!(live.claim(1), Claim::Done(10));
        let live = Arc::new(live);
        assert_eq!(live.claim(2), Claim::Mine);
        drop(Hold::new(live.clone(), 2));
        assert_eq!(
            live.claim(2),
            Claim::Mine,
            "a cancelled viewer frees its asset"
        );
        assert!(!live.complete());
        assert_eq!(live.finished(), vec![("2.ts".into(), 10, "d".into())]);
    }
}
