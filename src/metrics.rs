//! Local, bounded measurements. Keep only fixed route classes and upstream host names.
use axum::{
    body::{Body, Bytes},
    extract::{Request, State},
    middleware::Next,
    response::Response,
};
use http_body::{Body as HttpBody, Frame, SizeHint};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
    time::Instant,
};
use url::Url;

const BUCKET_SECONDS: u64 = 60;
const BUCKETS: u64 = 60;
const DOMAIN_LIMIT: usize = 32;
const OVERFLOW: &str = "(other)";

fn route(path: &str) -> &'static str {
    match path {
        "/healthz" | "/api/health" => "health",
        p if p.starts_with("/api/media/") => "media",
        p if p.starts_with("/api/live/") => "live",
        p if p.starts_with("/api/admin/") || p.starts_with("/api/source-test") => "admin",
        p if p.starts_with("/api/source-browser/")
            || p.starts_with("/api/search")
            || matches!(p, "/api/detail" | "/api/sources" | "/api/source-weights") =>
        {
            "catalog"
        }
        p if p.starts_with("/api/") => "api",
        _ => "web",
    }
}

#[derive(Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Http {
    requests: u64,
    headers: u64,
    statuses: [u64; 5],
    header_micros: u64,
    max_header_micros: u64,
    bytes: u64,
}
impl Http {
    fn merge(&mut self, other: &Self) {
        self.requests += other.requests;
        self.headers += other.headers;
        self.header_micros += other.header_micros;
        self.max_header_micros = self.max_header_micros.max(other.max_header_micros);
        self.bytes += other.bytes;
        for (sum, value) in self.statuses.iter_mut().zip(other.statuses) {
            *sum += value;
        }
    }
}
#[derive(Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Upstream {
    ok: u64,
    failed: u64,
    bytes: u64,
    cache_hits: u64,
    joined: u64,
}
impl Upstream {
    fn merge(&mut self, other: &Self) {
        self.ok += other.ok;
        self.failed += other.failed;
        self.bytes += other.bytes;
        self.cache_hits += other.cache_hits;
        self.joined += other.joined;
    }
}
#[derive(Default)]
struct Bucket {
    tick: u64,
    routes: BTreeMap<&'static str, Http>,
    domains: BTreeMap<String, Upstream>,
}
fn domain<'a>(map: &'a mut BTreeMap<String, Upstream>, name: &str) -> &'a mut Upstream {
    if map.contains_key(name) {
        return map.get_mut(name).expect("known domain");
    }
    let key = if map.len() < DOMAIN_LIMIT {
        name
    } else {
        OVERFLOW
    };
    map.entry(key.to_owned()).or_default()
}
#[derive(Default)]
struct Window {
    buckets: VecDeque<Bucket>,
}
impl Window {
    fn advance(&mut self, tick: u64) {
        while self
            .buckets
            .front()
            .is_some_and(|b| b.tick + BUCKETS <= tick)
        {
            self.buckets.pop_front();
        }
        if self.buckets.back().is_none_or(|b| b.tick != tick) {
            self.buckets.push_back(Bucket {
                tick,
                ..Default::default()
            });
        }
    }
    fn current(&mut self, tick: u64) -> &mut Bucket {
        self.advance(tick);
        self.buckets.back_mut().expect("current minute")
    }
    fn snapshot(&mut self, tick: u64) -> Value {
        self.advance(tick);
        let mut routes: BTreeMap<&str, Http> = BTreeMap::new();
        let mut domains = BTreeMap::new();
        let mut total = Http::default();
        for b in &self.buckets {
            for (&key, v) in &b.routes {
                routes.entry(key).or_default().merge(v);
                total.merge(v);
            }
            for (key, v) in &b.domains {
                domain(&mut domains, key).merge(v);
            }
        }
        json!({"bucketSeconds":BUCKET_SECONDS,"bucketCount":BUCKETS,"domainLimit":DOMAIN_LIMIT,"http":total,"routes":routes,"upstreams":domains})
    }
}
struct Recorder {
    started: Instant,
    window: Mutex<Window>,
}
#[derive(Clone)]
pub(crate) struct Metrics(Arc<Recorder>);
impl Default for Metrics {
    fn default() -> Self {
        Self(Arc::new(Recorder {
            started: Instant::now(),
            window: Mutex::default(),
        }))
    }
}
impl Metrics {
    fn with<T>(&self, f: impl FnOnce(&mut Window, u64) -> T) -> T {
        let mut window = self.0.window.lock().unwrap_or_else(|e| e.into_inner());
        f(
            &mut window,
            self.0.started.elapsed().as_secs() / BUCKET_SECONDS,
        )
    }
    pub(crate) fn snapshot(&self) -> Value {
        self.with(Window::snapshot)
    }
    fn http(&self, name: &'static str, update: impl FnOnce(&mut Http)) {
        self.with(|w, t| update(w.current(t).routes.entry(name).or_default()));
    }
    pub(crate) fn cache_read(&self, target: &Url, joined: bool) {
        self.with(|w, t| {
            let d = domain(
                &mut w.current(t).domains,
                target.host_str().unwrap_or(OVERFLOW),
            );
            if joined {
                d.joined += 1;
            } else {
                d.cache_hits += 1;
            }
        });
    }
    pub(crate) fn upstream(&self, target: &Url) -> UpstreamRead {
        UpstreamRead {
            metrics: self.clone(),
            host: target.host_str().unwrap_or(OVERFLOW).into(),
            bytes: 0,
            ok: false,
        }
    }
}
// Drop also records upstream timeout/cancellation and bytes already read before a failure.
pub(crate) struct UpstreamRead {
    metrics: Metrics,
    host: String,
    pub(crate) bytes: u64,
    pub(crate) ok: bool,
}
impl Drop for UpstreamRead {
    fn drop(&mut self) {
        self.metrics.with(|w, t| {
            let d = domain(&mut w.current(t).domains, &self.host);
            d.bytes += self.bytes;
            if self.ok {
                d.ok += 1;
            } else {
                d.failed += 1;
            }
        });
    }
}
pub(crate) async fn observe(
    State(metrics): State<Metrics>,
    request: Request,
    next: Next,
) -> Response {
    let name = route(request.uri().path());
    let start = Instant::now();
    metrics.http(name, |r| r.requests += 1);
    let response = next.run(request).await;
    let elapsed = start.elapsed().as_micros().min(u64::MAX as u128) as u64;
    let status = response.status().as_u16() as usize / 100;
    metrics.http(name, |r| {
        r.headers += 1;
        r.header_micros += elapsed;
        r.max_header_micros = r.max_header_micros.max(elapsed);
        if let Some(n) = status.checked_sub(1).and_then(|i| r.statuses.get_mut(i)) {
            *n += 1;
        }
    });
    response.map(|inner| {
        Body::new(CountedBody {
            inner,
            name,
            metrics,
        })
    })
}
struct CountedBody {
    inner: Body,
    name: &'static str,
    metrics: Metrics,
}
impl HttpBody for CountedBody {
    type Data = Bytes;
    type Error = axum::Error;
    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        let next = Pin::new(&mut self.inner).poll_frame(cx);
        if let Poll::Ready(Some(Ok(frame))) = &next
            && let Some(data) = frame.data_ref()
        {
            self.metrics
                .http(self.name, |r| r.bytes += data.len() as u64);
        }
        next
    }
    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Router,
        body::to_bytes,
        http::{Request as HttpRequest, StatusCode},
        middleware,
        routing::get,
    };
    use futures_util::{StreamExt, stream};
    use std::convert::Infallible;
    use tower::ServiceExt;

    #[tokio::test]
    async fn streamed_bytes_follow_polled_frames_and_hide_resource_identifiers() {
        let metrics = Metrics::default();
        let app = Router::new()
            .route(
                "/api/media/{id}",
                get(|| async {
                    let pieces = stream::iter([
                        Ok::<_, Infallible>(Bytes::from_static(b"abc")),
                        Ok(Bytes::from_static(b"defgh")),
                    ]);
                    (StatusCode::PARTIAL_CONTENT, Body::from_stream(pieces))
                }),
            )
            .route("/api/live/channels", get(|| async { "known-size" }))
            .layer(middleware::from_fn_with_state(metrics.clone(), observe));
        let request = |uri| HttpRequest::builder().uri(uri).body(Body::empty()).unwrap();
        let res = app
            .clone()
            .oneshot(request("/api/media/sample-grant?search=private-term"))
            .await
            .unwrap();
        assert_eq!(metrics.snapshot()["http"]["bytes"], 0);
        let mut body = res.into_body().into_data_stream();
        assert_eq!(body.next().await.unwrap().unwrap(), "abc");
        assert_eq!(metrics.snapshot()["http"]["bytes"], 3);
        drop(body);
        let res = app.oneshot(request("/api/live/channels")).await.unwrap();
        assert_eq!(res.body().size_hint().exact(), Some(10));
        assert_eq!(to_bytes(res.into_body(), 10).await.unwrap(), "known-size");
        let view = metrics.snapshot();
        assert_eq!(view["http"]["requests"], 2);
        assert_eq!(view["http"]["statuses"], json!([0, 2, 0, 0, 0]));
        assert_eq!(view["http"]["bytes"], 13);
        assert_eq!(view["routes"]["media"]["bytes"], 3);
        assert!(!view.to_string().contains("sample-grant"));
        assert!(!view.to_string().contains("private-term"));
    }
    #[test]
    fn bounds_windows_and_domains_preserving_overflow_totals() {
        let mut window = Window::default();
        for tick in 0..80 {
            let b = window.current(tick);
            for host in 0..45 {
                domain(&mut b.domains, &format!("host-{tick}-{host}")).ok += 1;
            }
            assert!(b.domains.len() <= DOMAIN_LIMIT + 1);
        }
        let view = window.snapshot(79);
        assert_eq!(window.buckets.len(), 60);
        let hosts = view["upstreams"].as_object().unwrap();
        assert!(hosts.len() <= DOMAIN_LIMIT + 1);
        assert_eq!(
            hosts
                .values()
                .map(|v| v["ok"].as_u64().unwrap())
                .sum::<u64>(),
            60 * 45
        );
        assert!(
            window.snapshot(139)["upstreams"]
                .as_object()
                .unwrap()
                .is_empty()
        );
    }
}
