//! Torrent filenames never become filesystem paths. Each job owns one anonymous file,
//! charged to the process until its last file handle closes (including stopped streams).
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
    sync::{Arc, Mutex},
};

use anyhow::{Context, ensure};
use librqbit::{
    ManagedTorrentShared, TorrentMetadata,
    storage::{BoxStorageFactory, StorageFactory, StorageFactoryExt, TorrentStorage},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

const MIB: u64 = 1024 * 1024;
const MAX_TORRENT: u64 = 4 * 1024 * MIB;
const GLOBAL_MIB: usize = 8 * 1024;

#[derive(Clone)]
pub(super) struct Scratch(Arc<Semaphore>);

impl Default for Scratch {
    fn default() -> Self {
        Self(Arc::new(Semaphore::new(GLOBAL_MIB)))
    }
}

#[derive(Debug)]
pub(super) struct Limit(pub(super) &'static str);

impl std::fmt::Display for Limit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Limit {}

impl Scratch {
    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.0.available_permits() == GLOBAL_MIB
    }
    fn reserve(&self, bytes: u64) -> anyhow::Result<OwnedSemaphorePermit> {
        ensure!(
            bytes > 0 && bytes <= MAX_TORRENT,
            Limit("Torrent exceeds the 4 GiB job limit")
        );
        Ok(self
            .0
            .clone()
            .try_acquire_many_owned(bytes.div_ceil(MIB) as u32)
            .map_err(|_| Limit("Magnet cache is full"))?)
    }
}

impl StorageFactory for Scratch {
    type Storage = ScratchFile;
    fn clone_box(&self) -> BoxStorageFactory {
        self.clone().boxed()
    }
    fn create(
        &self,
        _: &ManagedTorrentShared,
        metadata: &TorrentMetadata,
    ) -> anyhow::Result<ScratchFile> {
        ensure!(
            metadata.file_infos.len() <= 1024
                && metadata.info.lengths().total_pieces() <= 262144
                && metadata.info.info().piece_length <= 16 * MIB as u32,
            Limit("Torrent metadata exceeds playback limits")
        );
        ensure!(
            metadata
                .file_infos
                .iter()
                .any(|f| super::video_type(f).is_some()),
            Limit("Torrent contains no supported video files")
        );
        let total = metadata.file_infos.iter().try_fold(0u64, |offset, file| {
            ensure!(
                file.offset_in_torrent == offset,
                "invalid torrent file span"
            );
            offset
                .checked_add(file.len)
                .context("invalid torrent length")
        })?;
        ensure!(
            total == metadata.info.lengths().total_length()
                && metadata.info.info().pieces.0.len()
                    == metadata.info.lengths().total_pieces() as usize * 20,
            "invalid torrent piece map"
        );
        let reservation = self.reserve(total)?;
        Ok(ScratchFile {
            spans: metadata
                .file_infos
                .iter()
                .map(|f| (f.offset_in_torrent, f.len))
                .collect(),
            backing: Mutex::new(Some(Backing {
                file: tempfile::tempfile()?,
                _reservation: reservation,
            })),
        })
    }
}

struct Backing {
    file: File,
    _reservation: OwnedSemaphorePermit,
}
pub(super) struct ScratchFile {
    spans: Vec<(u64, u64)>,
    backing: Mutex<Option<Backing>>,
}
impl ScratchFile {
    fn at<R>(
        &self,
        id: usize,
        offset: u64,
        n: usize,
        op: impl FnOnce(&mut File) -> std::io::Result<R>,
    ) -> anyhow::Result<R> {
        let &(start, size) = self.spans.get(id).context("unknown file")?;
        ensure!(
            offset <= size && n as u64 <= size - offset,
            "out of bounds torrent I/O"
        );
        let mut backing = self.backing.lock().expect("cache file lock");
        let f = &mut backing.as_mut().context("closed torrent")?.file;
        f.seek(SeekFrom::Start(
            start.checked_add(offset).context("invalid offset")?,
        ))?;
        Ok(op(f)?)
    }
}
impl TorrentStorage for ScratchFile {
    fn init(&mut self, _: &ManagedTorrentShared, _: &TorrentMetadata) -> anyhow::Result<()> {
        Ok(())
    }
    fn pread_exact(&self, id: usize, offset: u64, buf: &mut [u8]) -> anyhow::Result<()> {
        self.at(id, offset, buf.len(), |f| f.read_exact(buf))
    }
    fn pwrite_all(&self, id: usize, offset: u64, buf: &[u8]) -> anyhow::Result<()> {
        self.at(id, offset, buf.len(), |f| f.write_all(buf))
    }
    fn ensure_file_length(&self, id: usize, len: u64) -> anyhow::Result<()> {
        ensure!(
            self.spans.get(id).is_some_and(|&(_, size)| size == len),
            "invalid torrent file length"
        );
        Ok(()) // Writes extend the anonymous file on demand.
    }
    fn remove_file(&self, _: usize, _: &Path) -> anyhow::Result<()> {
        Ok(())
    }
    fn remove_directory_if_empty(&self, _: &Path) -> anyhow::Result<()> {
        Ok(())
    }
    fn take(&self) -> anyhow::Result<Box<dyn TorrentStorage>> {
        // rqbit moves storage from initializing to paused to live through this hook.
        let backing = self
            .backing
            .lock()
            .expect("cache file lock")
            .take()
            .context("closed torrent")?;
        Ok(Box::new(Self {
            spans: self.spans.clone(),
            backing: Mutex::new(Some(backing)),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cache_reservations_follow_storage_lifetime() {
        let cache = Scratch::default();
        assert!(cache.reserve(MAX_TORRENT + 1).is_err());
        let first = cache.reserve(MAX_TORRENT).unwrap();
        let second = cache.reserve(MAX_TORRENT).unwrap();
        assert!(cache.reserve(1).is_err());
        drop(first);
        assert!(cache.reserve(MAX_TORRENT).is_ok());
        drop(second);
        assert_eq!(cache.0.available_permits(), GLOBAL_MIB);
    }
}
