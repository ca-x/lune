//! Public daily artwork. Only the two fixed Bing markets and their archive image IDs are fetched.
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, Query, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;

const BING: &str = "https://www.bing.com";
const REFRESH: Duration = Duration::from_secs(3600);
const BACKOFF: Duration = Duration::from_secs(180);
const FETCH_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Language {
    #[default]
    Zh,
    En,
}
impl Language {
    fn code(self) -> &'static str {
        match self {
            Self::Zh => "zh",
            Self::En => "en",
        }
    }
    fn market(self) -> &'static str {
        match self {
            Self::Zh => "zh-CN",
            Self::En => "en-US",
        }
    }
}
#[derive(Deserialize)]
struct Params {
    #[serde(default)]
    lang: Language,
}
#[derive(Clone, Serialize)]
struct Photo {
    url: String,
    title: String,
    copyright: String,
    link: String,
    source: &'static str,
}
impl Photo {
    fn fallback(lang: Language) -> Self {
        let (title, copyright) = match lang {
            Language::Zh => ("地出", "阿波罗八号 · 美国国家航空航天局 · 1968"),
            Language::En => ("Earthrise", "Apollo 8 · NASA · 1968"),
        };
        Self {
            url: "/earthrise.webp".into(),
            title: title.into(),
            copyright: copyright.into(),
            link: "https://images.nasa.gov/details/as08-14-2383".into(),
            source: "local",
        }
    }
}
#[derive(Deserialize)]
struct Archive {
    images: Vec<Entry>,
}
#[derive(Deserialize)]
struct Entry {
    urlbase: String,
    title: String,
    copyright: String,
    copyrightlink: String,
}
struct Image {
    photo: Photo,
    hash: String,
    bytes: Bytes,
}
#[derive(Default)]
struct Slot {
    current: Option<Image>,
    previous: Option<Image>,
    retry_at: Option<Instant>,
    available: bool,
}
struct Service {
    client: Option<Client>,
    origin: String,
    markets: [Mutex<Slot>; 2],
}
impl Service {
    fn slot(&self, lang: Language) -> &Mutex<Slot> {
        &self.markets[usize::from(lang == Language::En)]
    }
    async fn refresh(&self, slot: &mut Slot, lang: Language) {
        if slot.retry_at.is_some_and(|t| Instant::now() < t) {
            return;
        }
        let image = tokio::time::timeout(FETCH_TIMEOUT, self.fetch(lang))
            .await
            .ok()
            .and_then(Result::ok);
        slot.available = image.is_some();
        let ttl = if let Some(image) = image {
            if slot
                .current
                .as_ref()
                .is_none_or(|old| old.hash != image.hash)
            {
                slot.previous = slot.current.take();
            }
            slot.current = Some(image);
            REFRESH
        } else {
            BACKOFF
        };
        slot.retry_at = Some(Instant::now() + ttl);
    }
    async fn fetch(&self, lang: Language) -> anyhow::Result<Image> {
        let client = self
            .client
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("wallpaper transport unavailable"))?;
        let mut archive = client
            .get(format!("{}/HPImageArchive.aspx", self.origin))
            .query(&[
                ("format", "js"),
                ("idx", "0"),
                ("n", "1"),
                ("mkt", lang.market()),
            ]);
        if lang == Language::En {
            archive = archive.query(&[("ensearch", "1")]);
        }
        let archive: Archive = serde_json::from_slice(&bounded(archive, 32 * 1024).await?)?;
        let entry = archive
            .images
            .into_iter()
            .next()
            .ok_or_else(|| anyhow::anyhow!("empty archive"))?;
        let id = entry
            .urlbase
            .strip_prefix("/th?id=OHR.")
            .filter(|id| {
                !id.is_empty()
                    && id.len() <= 180
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            })
            .ok_or_else(|| anyhow::anyhow!("invalid archive image ID"))?;
        let request = client
            .get(format!("{}/th", self.origin))
            .query(&[("id", format!("OHR.{id}_1366x768.jpg"))]);
        let bytes = bounded(request, 2 * 1024 * 1024).await?;
        anyhow::ensure!(
            bytes.starts_with(&[0xff, 0xd8, 0xff]) && bytes.ends_with(&[0xff, 0xd9]),
            "incomplete JPEG"
        );
        let hash = format!("{:x}", Sha256::digest(&bytes));
        let link = Url::parse(&entry.copyrightlink)
            .ok()
            .filter(|u| {
                u.origin().ascii_serialization() == BING
                    && u.path() == "/search"
                    && u.username().is_empty()
                    && u.password().is_none()
            })
            .map_or_else(|| BING.to_owned(), Into::into);
        let photo = Photo {
            url: format!("/api/bing-wallpaper/image/{}/{hash}.jpg", lang.code()),
            title: entry.title,
            copyright: entry.copyright,
            link,
            source: "bing",
        };
        Ok(Image { photo, hash, bytes })
    }
}
async fn bounded(request: reqwest::RequestBuilder, limit: usize) -> anyhow::Result<Bytes> {
    let mut response = request.send().await?.error_for_status()?;
    anyhow::ensure!(
        response.status().is_success()
            && response.content_length().is_none_or(|n| n <= limit as u64),
        "invalid wallpaper response"
    );
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        anyhow::ensure!(
            chunk.len() <= limit - data.len(),
            "wallpaper exceeds size limit"
        );
        data.extend_from_slice(&chunk);
    }
    Ok(data.into())
}
async fn metadata(
    State(service): State<Arc<Service>>,
    Query(Params { lang }): Query<Params>,
) -> Response {
    let mut slot = service.slot(lang).lock().await;
    service.refresh(&mut slot, lang).await;
    let photo = slot
        .current
        .as_ref()
        .filter(|_| slot.available)
        .map_or_else(|| Photo::fallback(lang), |image| image.photo.clone());
    let remaining = slot
        .retry_at
        .map_or(0, |t| t.saturating_duration_since(Instant::now()).as_secs());
    (
        [(
            header::CACHE_CONTROL,
            format!("public, max-age={}", remaining.min(300)),
        )],
        Json(photo),
    )
        .into_response()
}
async fn image(
    State(service): State<Arc<Service>>,
    Path((lang, file)): Path<(Language, String)>,
) -> Response {
    let Some(hash) = file
        .strip_suffix(".jpg")
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
    else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mut slot = service.slot(lang).lock().await;
    // A browser can keep metadata across a server restart. Recover the current image on first use.
    if slot.current.is_none() {
        service.refresh(&mut slot, lang).await;
    }
    if let Some(image) = [&slot.current, &slot.previous]
        .into_iter()
        .flatten()
        .find(|p| p.hash == hash)
    {
        (
            [
                (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
                (header::CONTENT_TYPE, "image/jpeg"),
            ],
            image.bytes.clone(),
        )
            .into_response()
    } else {
        StatusCode::NOT_FOUND.into_response()
    }
}
pub(super) fn routes() -> Router<crate::AppState> {
    let client = Client::builder()
        .user_agent(concat!("Lune/", env!("CARGO_PKG_VERSION")))
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(2))
        .timeout(FETCH_TIMEOUT)
        .build();
    if let Err(error) = &client {
        tracing::warn!(%error, "daily wallpaper transport unavailable");
    }
    Router::new()
        .route("/api/bing-wallpaper", get(metadata))
        .route("/api/bing-wallpaper/image/{lang}/{file}", get(image))
        .with_state(Arc::new(Service {
            client: client.ok(),
            origin: BING.into(),
            markets: Default::default(),
        }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::to_bytes, extract::RawQuery};
    use serde_json::json;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    #[derive(Default)]
    struct Upstream {
        calls: AtomicUsize,
        images: AtomicUsize,
        broken: AtomicBool,
    }
    async fn archive(State(state): State<Arc<Upstream>>, RawQuery(query): RawQuery) -> Response {
        state.calls.fetch_add(1, Ordering::Relaxed);
        let query = query.unwrap();
        assert!(
            query.contains("idx=0") && query.contains("mkt=en-US") && query.contains("ensearch=1")
        );
        if state.broken.load(Ordering::Relaxed) {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
        Json(json!({"images":[{"urlbase":"/th?id=OHR.Mountain_EN-US123","title":"Mountain","copyright":"Mountain (© Photographer)","copyrightlink":"https://www.bing.com/search?q=mountain"}]})).into_response()
    }
    async fn jpeg(State(state): State<Arc<Upstream>>, RawQuery(query): RawQuery) -> Bytes {
        state.images.fetch_add(1, Ordering::Relaxed);
        assert_eq!(
            query.as_deref(),
            Some("id=OHR.Mountain_EN-US123_1366x768.jpg")
        );
        Bytes::from_static(&[0xff, 0xd8, 0xff, 0xab, 0xff, 0xd9])
    }
    #[tokio::test]
    async fn cache_coalesces_readers_and_backs_off_after_an_archive_failure() {
        let upstream = Arc::new(Upstream::default());
        let router = Router::new()
            .route("/HPImageArchive.aspx", get(archive))
            .route("/th", get(jpeg))
            .with_state(upstream.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let service = Arc::new(Service {
            client: Some(Client::new()),
            origin,
            markets: Default::default(),
        });
        let lang = Language::En;
        let results = futures_util::future::join_all(
            (0..12).map(|_| metadata(State(service.clone()), Query(Params { lang }))),
        )
        .await;
        assert_eq!(upstream.calls.load(Ordering::Relaxed), 1);
        assert_eq!(upstream.images.load(Ordering::Relaxed), 1);
        let meta: serde_json::Value = serde_json::from_slice(
            &to_bytes(results.into_iter().next().unwrap().into_body(), 4096)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(meta["source"], "bing");
        assert_eq!(meta["copyright"], "Mountain (© Photographer)");
        let file = meta["url"]
            .as_str()
            .unwrap()
            .strip_prefix("/api/bing-wallpaper/image/en/")
            .unwrap();
        let bytes = image(State(service.clone()), Path((lang, file.to_owned()))).await;
        assert_eq!(bytes.headers()[header::CONTENT_TYPE], "image/jpeg");
        assert!(
            bytes.headers()[header::CACHE_CONTROL]
                .to_str()
                .unwrap()
                .contains("immutable")
        );
        assert_eq!(
            to_bytes(bytes.into_body(), 20).await.unwrap().as_ref(),
            [0xff, 0xd8, 0xff, 0xab, 0xff, 0xd9]
        );
        upstream.broken.store(true, Ordering::Relaxed);
        service.slot(lang).lock().await.retry_at = None;
        for _ in 0..2 {
            let response = metadata(State(service.clone()), Query(Params { lang })).await;
            let meta: serde_json::Value =
                serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap())
                    .unwrap();
            assert_eq!(meta["url"], "/earthrise.webp");
            assert_eq!(meta["title"], "Earthrise");
        }
        assert_eq!(upstream.calls.load(Ordering::Relaxed), 2);
        assert_eq!(
            image(State(service), Path((lang, file.to_owned())))
                .await
                .status(),
            StatusCode::OK
        );
        server.abort();
    }
}
