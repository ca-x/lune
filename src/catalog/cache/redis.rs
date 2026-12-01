//! Optional second-level cache. The SQL-backed generation in each key survives Redis eviction.
use super::{Document, Key, RESPONSE_LIMIT};
use anyhow::{Result, ensure};
use redis::aio::{ConnectionManager, ConnectionManagerConfig};
use sha2::{Digest, Sha256};
use std::{
    env,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use url::Url;

const IO_BUDGET: Duration = Duration::from_millis(400);
const MAX_URL: usize = 16 * 1024;
const MAX_VALUE: usize = RESPONSE_LIMIT + MAX_URL + 4 + 32;

pub(crate) struct RedisCache {
    connection: ConnectionManager,
    prefix: String,
    started: Instant,
    retry_after_ms: AtomicU64,
    slots: tokio::sync::Semaphore,
    pub(super) hits: AtomicU64,
    pub(super) errors: AtomicU64,
}

impl RedisCache {
    pub(crate) fn from_env() -> Result<Option<Arc<Self>>> {
        let value = |key| env::var(key).ok().filter(|s| !s.trim().is_empty());
        let Some(address) = value("REDIS_URL").or_else(|| value("KVROCKS_URL")) else {
            return Ok(None);
        };
        let prefix = value("REDIS_KEY_PREFIX").unwrap_or_else(|| "lune".into());
        ensure!(
            prefix.len() <= 128
                && prefix
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_:.".contains(&b)),
            "invalid REDIS_KEY_PREFIX"
        );
        // Redis errors and URLs can contain credentials. Report only the configuration field.
        let url = Url::parse(&address)
            .ok()
            .filter(|u| {
                matches!(u.scheme(), "redis" | "rediss")
                    && u.host().is_some()
                    && u.fragment().is_none()
            })
            .ok_or_else(|| anyhow::anyhow!("invalid REDIS_URL or KVROCKS_URL"))?;
        let client = redis::Client::open(url.as_str())
            .map_err(|_| anyhow::anyhow!("invalid Redis connection settings"))?;
        let config = ConnectionManagerConfig::new()
            .set_connection_timeout(Some(IO_BUDGET))
            .set_response_timeout(Some(IO_BUDGET))
            .set_number_of_retries(0);
        let connection = ConnectionManager::new_lazy_with_config(client, config)
            .map_err(|_| anyhow::anyhow!("cannot configure Redis client"))?;
        Ok(Some(Arc::new(Self {
            connection,
            prefix,
            started: Instant::now(),
            retry_after_ms: 0.into(),
            slots: tokio::sync::Semaphore::new(8),
            hits: 0.into(),
            errors: 0.into(),
        })))
    }

    pub(super) fn key(&self, key: &Key, epoch: &str) -> String {
        let mut hash = Sha256::new();
        for field in [
            key.source.as_bytes(),
            key.configured.as_str().as_bytes(),
            key.target.as_str().as_bytes(),
            key.ua.as_bytes(),
        ] {
            hash.update((field.len() as u64).to_be_bytes());
            hash.update(field);
        }
        hash.update(key.ttl.as_nanos().to_be_bytes());
        format!(
            "{}:catalog:v1:{}:{epoch}:{:x}",
            self.prefix,
            key.kind.name(),
            hash.finalize()
        )
    }

    async fn execute<T>(&self, command: impl Future<Output = redis::RedisResult<T>>) -> Option<T> {
        let elapsed_ms = || self.started.elapsed().as_millis() as u64;
        if elapsed_ms() < self.retry_after_ms.load(Ordering::Relaxed) {
            return None;
        }
        match tokio::time::timeout(IO_BUDGET, command).await {
            Ok(Ok(value)) => Some(value),
            _ => {
                self.errors.fetch_add(1, Ordering::Relaxed);
                if self
                    .retry_after_ms
                    .swap(elapsed_ms() + 2000, Ordering::Relaxed)
                    <= elapsed_ms()
                {
                    tracing::warn!("Redis cache unavailable; using the local cache and upstream");
                }
                None
            }
        }
    }

    pub(super) async fn read(&self, key: &str, ttl: Duration) -> Option<(Document, Instant)> {
        let _permit = self.slots.try_acquire().ok()?;
        // Cap replies even for malformed external entries. Start the local deadline before the round trip.
        let started = Instant::now();
        let (raw, ttl_ms): (Vec<u8>, i64) = self
            .execute(
                redis::pipe()
                    .cmd("GETRANGE")
                    .arg(key)
                    .arg(0)
                    .arg(MAX_VALUE)
                    .cmd("PTTL")
                    .arg(key)
                    .query_async(&mut self.connection.clone()),
            )
            .await?;
        let remaining = Duration::from_millis(u64::try_from(ttl_ms).ok()?).min(ttl);
        let expires = started + remaining;
        if raw.len() > MAX_VALUE || expires <= Instant::now() {
            return None;
        }
        let document = decode(&raw)?;
        self.hits.fetch_add(1, Ordering::Relaxed);
        Some((document, expires))
    }

    pub(super) async fn write(&self, key: &str, document: &Document, expires: Instant) {
        let Ok(_permit) = self.slots.try_acquire() else {
            return;
        };
        if self.started.elapsed().as_millis()
            < u128::from(self.retry_after_ms.load(Ordering::Relaxed))
            || expires <= Instant::now()
            || document.url.as_str().len() > MAX_URL
        {
            return;
        }
        let mut raw = Vec::with_capacity(36 + document.url.as_str().len() + document.bytes.len());
        raw.extend_from_slice(&(document.url.as_str().len() as u32).to_be_bytes());
        raw.extend_from_slice(document.url.as_str().as_bytes());
        raw.extend_from_slice(&document.bytes);
        raw.extend_from_slice(&Sha256::digest(&raw));
        let ms = expires
            .saturating_duration_since(Instant::now())
            .as_millis() as u64;
        if ms > 0 {
            let _: Option<()> = self
                .execute(
                    redis::cmd("SET")
                        .arg(key)
                        .arg(&raw)
                        .arg("PX")
                        .arg(ms)
                        .query_async(&mut self.connection.clone()),
                )
                .await;
        }
    }
    pub(super) async fn remove(&self, key: &str) {
        // Unlike a read miss, dropping this invalidation would keep a known bad wrapper.
        let Ok(Ok(_permit)) = tokio::time::timeout(IO_BUDGET, self.slots.acquire()).await else {
            return;
        };
        let _: Option<u64> = self
            .execute(
                redis::cmd("DEL")
                    .arg(key)
                    .query_async(&mut self.connection.clone()),
            )
            .await;
    }
}

fn decode(raw: &[u8]) -> Option<Document> {
    let url_len = u32::from_be_bytes(raw.get(..4)?.try_into().ok()?) as usize;
    let (data, checksum) = raw.split_at_checked(raw.len().checked_sub(32)?)?;
    if url_len > MAX_URL || Sha256::digest(data)[..] != *checksum {
        return None;
    }
    let url = super::super::url(std::str::from_utf8(data.get(4..4 + url_len)?).ok()?).ok()?;
    let body = data.get(4 + url_len..)?;
    if body.len() > RESPONSE_LIMIT {
        return None;
    }
    Some(Document {
        url,
        bytes: body.into(),
        write: None,
    })
}
