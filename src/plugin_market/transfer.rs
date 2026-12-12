use super::*;
use axum::extract::{DefaultBodyLimit, Multipart};
use std::sync::{Arc, Mutex as StdMutex};

#[derive(Default, Clone, Serialize)]
struct Snapshot {
    received: usize,
    total: Option<u64>,
    verifying: bool,
}
#[derive(Default)]
pub(super) struct Progress(StdMutex<Snapshot>);
impl Progress {
    pub(super) fn download(&self, received: usize, total: Option<u64>) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Snapshot {
            received,
            total,
            verifying: false,
        };
    }
    pub(super) fn verifying(&self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).verifying = true;
    }
}
static JOBS: LazyLock<moka::future::Cache<String, Arc<Progress>>> = LazyLock::new(|| {
    moka::future::Cache::builder()
        .max_capacity(128)
        .time_to_live(Duration::from_secs(1800))
        .build()
});
pub(super) async fn start(key: Option<&str>) -> Result<Option<Arc<Progress>>, Error> {
    let Some(key) = key else { return Ok(None) };
    if key.len() != 32 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::bad("Invalid download identifier"));
    }
    let progress = Arc::new(Progress::default());
    JOBS.insert(key.into(), progress.clone()).await;
    Ok(Some(progress))
}
async fn progress(
    Extension(user): Extension<User>,
    Query(check): Query<ViewerCheck>,
    Path(key): Path<String>,
) -> Result<Json<Option<Snapshot>>, Error> {
    manage(&user, &check)?;
    Ok(Json(JOBS.get(&key).await.map(|p| {
        p.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    })))
}
async fn upload(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(check): Query<ViewerCheck>,
    mut parts: Multipart,
) -> Result<Json<Listing>, Error> {
    manage(&user, &check)?;
    let mut files = BTreeMap::new();
    let mut binary = None;
    while let Some(mut field) = parts
        .next_field()
        .await
        .map_err(|_| Error::bad("Invalid plugin upload"))?
    {
        let name = field.file_name().ok_or_else(invalid)?.to_owned();
        let limit = match name.as_str() {
            CATALOG => MANIFEST_LIMIT,
            SIGNATURE | CERT_SIGNATURE => 64,
            CERTIFICATE => 4096,
            _ if name.ends_with(".so") && binary.is_none() => {
                binary = Some(name.clone());
                BINARY_LIMIT
            }
            _ => return Err(Error::bad("Unexpected plugin file")),
        };
        let mut data = Vec::new();
        while let Some(chunk) = field
            .chunk()
            .await
            .map_err(|_| Error::bad("Invalid plugin upload"))?
        {
            if chunk.len() > limit - data.len() {
                return Err(Error::bad("Plugin file too large"));
            }
            data.extend_from_slice(&chunk);
        }
        if files.insert(name, data).is_some() {
            return Err(Error::bad("Duplicate plugin file"));
        }
    }
    let mut take = |name: &str| {
        files
            .remove(name)
            .ok_or_else(|| Error::bad("Missing plugin file"))
    };
    let proof = Proof {
        catalog: take(CATALOG)?,
        signature: take(SIGNATURE)?,
        certificate: take(CERTIFICATE)?,
        certificate_signature: take(CERT_SIGNATURE)?,
    };
    let filename = binary.ok_or_else(|| Error::bad("Missing plugin binary"))?;
    let catalog = proof.verify()?;
    let platform = platform();
    let plugin = catalog
        .plugins
        .iter()
        .find(|p| {
            p.binaries
                .get(&platform)
                .is_some_and(|b| b.name == filename)
        })
        .ok_or_else(|| Error::bad("Plugin file does not match this server platform or catalog"))?;
    let capability =
        Capability::supported(&plugin.id).ok_or_else(|| Error::bad("Unsupported plugin"))?;
    apply_install(
        &state,
        plugin.id.clone(),
        capability,
        plugin.license,
        proof,
        take(&filename)?,
        Origin::Upload,
    )
    .await
}
pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/plugins/market/progress/{key}", get(progress))
        .route(
            "/api/plugins/market/upload",
            axum::routing::post(upload)
                .layer(DefaultBodyLimit::max(BINARY_LIMIT + MANIFEST_LIMIT + 65536)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn progress_reports_bytes_with_and_without_content_length() {
        let p = start(Some("abcdabcdabcdabcdabcdabcdabcdabcd"))
            .await
            .unwrap()
            .unwrap();
        p.download(11, None);
        assert_eq!(p.0.lock().unwrap().received, 11);
        p.download(20, Some(30));
        p.verifying();
        let state = p.0.lock().unwrap();
        assert_eq!(state.total, Some(30));
        assert!(state.verifying);
    }
}
