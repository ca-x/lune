use axum::{
    body::Body,
    extract::Request,
    http::{HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "$LUNE_EMBED_DIR/"]
struct Web;

pub(super) async fn serve(request: Request) -> Response {
    if request.method() != Method::GET && request.method() != Method::HEAD {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let path = request.uri().path().trim_start_matches('/');
    let navigation = !path.starts_with("api/")
        && path != "api"
        && !path.starts_with("assets/")
        && !path.rsplit('/').next().unwrap_or_default().contains('.');
    let (file, asset) = if let Some(asset) = Web::get(path) {
        (path, asset)
    } else if navigation && let Some(index) = Web::get("index.html") {
        ("index.html", index)
    } else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let etag = format!(
        "\"{}\"",
        asset
            .metadata
            .sha256_hash()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    let cached = request
        .headers()
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|s| {
            s.split(',')
                .any(|tag| tag.trim().trim_start_matches("W/") == etag || tag.trim() == "*")
        });
    let mut response = if cached {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        let size = asset.data.len();
        let mut response = if request.method() == Method::HEAD {
            Body::empty()
        } else {
            Body::from(asset.data)
        }
        .into_response();
        response
            .headers_mut()
            .insert(header::CONTENT_LENGTH, size.into());
        response
    };
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(
            mime_guess::from_path(file)
                .first_raw()
                .unwrap_or("application/octet-stream"),
        ),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(if file.starts_with("assets/") {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        }),
    );
    if let Ok(tag) = HeaderValue::from_str(&format!("W/{etag}")) {
        headers.insert(header::ETAG, tag);
    }
    response
}
