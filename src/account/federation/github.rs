//! GitHub user sign-in uses OAuth, with a stable GitHub user ID as the subject.
use super::{config::Provider, identity::Profile, oidc::Transport};
use crate::Error;
use axum::http::{Method, Request, header};
use openidconnect::{AsyncHttpClient, PkceCodeVerifier, SubjectIdentifier};
use serde::Deserialize;
use url::Url;

pub(super) const ISSUER: &str = "https://github.com";

pub(super) fn authorize(site: &str, provider: &Provider, state: &str, challenge: &str) -> Url {
    let mut url =
        Url::parse("https://github.com/login/oauth/authorize").expect("GitHub authorization URL");
    url.query_pairs_mut()
        .append_pair("client_id", &provider.client_id)
        .append_pair(
            "redirect_uri",
            &format!("{site}{}", provider.callback_path()),
        )
        .append_pair("state", state)
        .append_pair("code_challenge", challenge)
        .append_pair("code_challenge_method", "S256");
    url
}

#[derive(Deserialize)]
struct Access {
    access_token: String,
    token_type: String,
}

#[derive(Deserialize)]
struct Viewer {
    id: u64,
    login: String,
    name: Option<String>,
}

pub(super) async fn identity(
    http: &Transport,
    site: &str,
    provider: &Provider,
    code: &str,
    verifier: &PkceCodeVerifier,
) -> Result<(SubjectIdentifier, Profile), Error> {
    let form = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("client_id", &provider.client_id)
        .append_pair("client_secret", &provider.client_secret)
        .append_pair(
            "redirect_uri",
            &format!("{site}{}", provider.callback_path()),
        )
        .append_pair("code", code)
        .append_pair("code_verifier", verifier.secret())
        .finish();
    let request = Request::builder()
        .method(Method::POST)
        .uri("https://github.com/login/oauth/access_token")
        .header(header::ACCEPT, "application/json")
        .header(
            header::USER_AGENT,
            concat!("Lune/", env!("CARGO_PKG_VERSION")),
        )
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(form.into_bytes())
        .map_err(|_| Error::unauthorized())?;
    let reply = http
        .call(request)
        .await
        .map_err(|_| Error::unauthorized())?;
    let access: Access = serde_json::from_slice(reply.body()).map_err(|_| Error::unauthorized())?;
    if !reply.status().is_success()
        || !access.token_type.eq_ignore_ascii_case("bearer")
        || access.access_token.is_empty()
    {
        return Err(Error::unauthorized());
    }
    let request = Request::builder()
        .uri("https://api.github.com/user")
        .header(header::ACCEPT, "application/vnd.github+json")
        .header(
            header::USER_AGENT,
            concat!("Lune/", env!("CARGO_PKG_VERSION")),
        )
        .header(
            header::AUTHORIZATION,
            format!("Bearer {}", access.access_token),
        )
        .body(Vec::new())
        .map_err(|_| Error::unauthorized())?;
    let reply = http
        .call(request)
        .await
        .map_err(|_| Error::unauthorized())?;
    let viewer: Viewer = serde_json::from_slice(reply.body()).map_err(|_| Error::unauthorized())?;
    if !reply.status().is_success() || viewer.id == 0 || viewer.login.is_empty() {
        return Err(Error::unauthorized());
    }
    let profile = super::oidc::profile_names(
        Some(&viewer.login),
        viewer.name.as_deref(),
        Some(&viewer.login),
    );
    Ok((SubjectIdentifier::new(viewer.id.to_string()), profile))
}
