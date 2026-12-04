use super::{
    Flows, bind_cookie, bindings, bootstrap, bound_key, browser, browser_result,
    config::{Protocol, Provider, https_url, providers, registration},
    github, identity, random,
};
use crate::{AppState, Error, account::digest};
use axum::{
    Extension,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
};
use openidconnect::{
    AccessTokenHash, AdditionalClaims, AdditionalProviderMetadata, AuthType, AuthorizationCode,
    ClientId, ClientSecret, CsrfToken, EndpointMaybeSet, EndpointNotSet, EndpointSet, HttpRequest,
    HttpResponse, IssuerUrl, JsonWebKey, JwsSigningAlgorithm, LocalizedClaim, Nonce,
    OAuth2TokenResponse, PkceCodeChallenge, PkceCodeVerifier, ProviderMetadata, RedirectUrl, Scope,
    SubjectIdentifier, TokenResponse, UserInfoClaims,
    core::{
        CoreAuthDisplay, CoreAuthenticationFlow, CoreClaimName, CoreClaimType, CoreClient,
        CoreClientAuthMethod, CoreGenderClaim, CoreGrantType, CoreIdTokenClaims, CoreJsonWebKey,
        CoreJweContentEncryptionAlgorithm, CoreJweKeyManagementAlgorithm, CoreJwsSigningAlgorithm,
        CoreResponseMode, CoreResponseType, CoreSubjectIdentifierType, CoreTokenResponse,
        CoreUserInfoClaims,
    },
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    io,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::OnceCell;
use url::Url;

type ReplyFuture = futures_util::future::BoxFuture<'static, io::Result<HttpResponse>>;
pub(super) struct Transport(pub(super) Box<dyn Fn(HttpRequest) -> ReplyFuture + Send + Sync>);
impl openidconnect::AsyncHttpClient<'_> for Transport {
    type Error = io::Error;
    type Future = ReplyFuture;
    fn call(&self, req: HttpRequest) -> Self::Future {
        (self.0)(req)
    }
}
pub(super) fn transport() -> Transport {
    let client = reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(12))
        .build()
        .expect("build authentication HTTP client");
    Transport(Box::new(move |r| Box::pin(request(client.clone(), r))))
}
type Client = CoreClient<
    EndpointSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointMaybeSet,
    EndpointMaybeSet,
>;
pub(super) struct ProviderClient {
    client: Client,
    profile_scope: bool,
}
pub(super) enum Purpose {
    Login,
    Setup { groups: bool },
    Bind(bindings::Target),
    Probe(Box<Provider>, String),
}
pub(super) struct Grant {
    purpose: Purpose,
    issuer: String,
    client_id: String,
    protocol: Protocol,
    provider: String,
    callback_path: String,
    nonce: Nonce,
    pkce: PkceCodeVerifier,
}
#[derive(Deserialize)]
pub(super) struct Login {
    provider: Option<String>,
}
#[derive(Deserialize)]
pub(super) struct Callback {
    code: Option<String>,
    state: String,
    iss: Option<String>,
    error: Option<String>,
}

fn upstream() -> Error {
    Error(
        StatusCode::BAD_GATEWAY,
        "Identity provider unavailable".into(),
    )
}

// Discovery fetches JWKS before returning metadata. Enforce the URL policy on every request,
// including that first JWKS fetch, and bound even chunked responses from the provider.
async fn request(client: reqwest::Client, input: HttpRequest) -> io::Result<HttpResponse> {
    let (parts, body) = input.into_parts();
    let url = https_url(&parts.uri.to_string())
        .ok_or_else(|| io::Error::other("invalid provider endpoint"))?;
    let mut response = client
        .request(parts.method, url)
        .headers(parts.headers)
        .body(body)
        .send()
        .await
        .map_err(|_| io::Error::other("provider request failed"))?;
    let mut output = axum::http::Response::builder().status(response.status());
    *output
        .headers_mut()
        .ok_or_else(|| io::Error::other("invalid provider response"))? = response.headers().clone();
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| io::Error::other("incomplete provider response"))?
    {
        if bytes.len() + chunk.len() > 256 * 1024 {
            return Err(io::Error::other("provider response too large"));
        }
        bytes.extend_from_slice(&chunk);
    }
    output.body(bytes).map_err(io::Error::other)
}

// Coalesce discovery and key fetches for each issuer, including concurrent provider-list requests.
#[derive(Clone, Debug, Deserialize, Serialize)]
struct PkceMetadata {
    code_challenge_methods_supported: Option<Vec<String>>,
}
impl AdditionalProviderMetadata for PkceMetadata {}
type Metadata = ProviderMetadata<
    PkceMetadata,
    CoreAuthDisplay,
    CoreClientAuthMethod,
    CoreClaimName,
    CoreClaimType,
    CoreGrantType,
    CoreJweContentEncryptionAlgorithm,
    CoreJweKeyManagementAlgorithm,
    CoreJsonWebKey,
    CoreResponseMode,
    CoreResponseType,
    CoreSubjectIdentifierType,
>;
type CachedMetadata = Arc<OnceCell<Option<Metadata>>>;
#[derive(Default)]
pub(super) struct Discovery(Mutex<HashMap<String, (Instant, CachedMetadata)>>);
impl Discovery {
    fn slot(&self, issuer: &str) -> Result<CachedMetadata, Error> {
        let mut cache = self.0.lock().map_err(Error::internal)?;
        let now = Instant::now();
        cache.retain(|_, (expiry, _)| *expiry > now);
        Ok(cache
            .entry(issuer.to_owned())
            .or_insert_with(|| (now + Duration::from_secs(60), Arc::default()))
            .1
            .clone())
    }
}

pub(super) async fn discover(flows: &Flows, p: &Provider) -> Result<ProviderClient, Error> {
    discover_with_slot(flows, p, flows.discovery.slot(&p.issuer)?).await
}

pub(super) async fn probe_discovery(flows: &Flows, p: &Provider) -> Result<ProviderClient, Error> {
    // A deliberate diagnostic should observe the current IdP, even just after an outage.
    discover_with_slot(flows, p, Arc::default()).await
}

async fn discover_with_slot(
    flows: &Flows,
    p: &Provider,
    slot: CachedMetadata,
) -> Result<ProviderClient, Error> {
    let site = flows.site()?;
    let metadata = slot
        .get_or_try_init(|| async {
            let _permit = flows.network.try_acquire().map_err(|_| upstream())?;
            let issuer = IssuerUrl::new(p.issuer.clone()).map_err(|_| upstream())?;
            Ok::<_, Error>(Metadata::discover_async(issuer, &flows.http).await.ok())
        })
        .await?
        .as_ref()
        .ok_or_else(upstream)?;
    if https_url(metadata.authorization_endpoint().as_str()).is_none()
        || metadata
            .token_endpoint()
            .and_then(|u| https_url(u.as_str()))
            .is_none()
        || https_url(metadata.jwks_uri().as_str()).is_none()
        || !metadata
            .response_types_supported()
            .iter()
            .any(|r| r.as_slice() == [CoreResponseType::Code])
        || metadata
            .additional_metadata()
            .code_challenge_methods_supported
            .as_ref()
            .is_some_and(|ms| !ms.iter().any(|m| m == "S256"))
        || metadata
            .grant_types_supported()
            .is_some_and(|gs| !gs.contains(&CoreGrantType::AuthorizationCode))
        || metadata
            .response_modes_supported()
            .is_some_and(|ms| !ms.contains(&CoreResponseMode::Query))
    {
        return Err(upstream());
    }
    let signing_algs: Vec<_> = metadata
        .id_token_signing_alg_values_supported()
        .iter()
        .filter(|alg| match alg {
            CoreJwsSigningAlgorithm::None => false,
            CoreJwsSigningAlgorithm::HmacSha256 => p.client_secret.len() >= 32,
            CoreJwsSigningAlgorithm::HmacSha384 => p.client_secret.len() >= 48,
            CoreJwsSigningAlgorithm::HmacSha512 => p.client_secret.len() >= 64,
            alg => metadata
                .jwks()
                .keys()
                .iter()
                .any(|key| Some(key.key_type()) == alg.key_type().as_ref()),
        })
        .cloned()
        .collect();
    if signing_algs.is_empty() {
        return Err(upstream());
    }
    let methods = metadata.token_endpoint_auth_methods_supported();
    let secret = (!p.client_secret.is_empty()).then(|| ClientSecret::new(p.client_secret.clone()));
    let auth = if secret.is_none() {
        if methods.is_some_and(|ms| !ms.contains(&CoreClientAuthMethod::None)) {
            return Err(upstream());
        }
        AuthType::RequestBody
    } else if methods.is_none_or(|m| m.contains(&CoreClientAuthMethod::ClientSecretBasic)) {
        AuthType::BasicAuth
    } else if methods.is_some_and(|m| m.contains(&CoreClientAuthMethod::ClientSecretPost)) {
        AuthType::RequestBody
    } else {
        return Err(upstream());
    };
    let redirect =
        RedirectUrl::new(format!("{site}{}", p.callback_path())).map_err(|_| upstream())?;
    let profile_scope = metadata
        .scopes_supported()
        .is_none_or(|scopes| scopes.iter().any(|scope| scope.as_str() == "profile"));
    let client = CoreClient::from_provider_metadata(
        metadata
            .clone()
            .set_id_token_signing_alg_values_supported(signing_algs),
        ClientId::new(p.client_id.clone()),
        secret,
    )
    .set_auth_type(auth)
    .set_redirect_uri(redirect);
    Ok(ProviderClient {
        client,
        profile_scope,
    })
}

fn authorize(provider: &ProviderClient, p: &Provider, purpose: Purpose) -> (Url, CsrfToken, Grant) {
    let (challenge, pkce) = PkceCodeChallenge::new_random_sha256();
    let request = provider
        .client
        .authorize_url(
            CoreAuthenticationFlow::AuthorizationCode,
            CsrfToken::new_random,
            Nonce::new_random,
        )
        .set_pkce_challenge(challenge);
    let request = match &purpose {
        Purpose::Login if provider.profile_scope => request.add_scope(Scope::new("profile".into())),
        Purpose::Login => request,
        Purpose::Setup { groups } => {
            let request = request.add_prompt(openidconnect::core::CoreAuthPrompt::SelectAccount);
            if *groups {
                request.add_scope(Scope::new("groups".into()))
            } else {
                request
            }
        }
        _ => request.add_prompt(openidconnect::core::CoreAuthPrompt::SelectAccount),
    };
    let (url, state, nonce) = request.url();
    (
        url,
        state,
        Grant {
            purpose,
            issuer: p.issuer.clone(),
            provider: p.id.clone(),
            client_id: p.client_id.clone(),
            protocol: p.protocol,
            callback_path: p.callback_path(),
            nonce,
            pkce,
        },
    )
}

pub(super) async fn login(
    State(state): State<AppState>,
    Extension(flows): Extension<Arc<Flows>>,
    Query(query): Query<Login>,
    headers: HeaderMap,
) -> Response {
    browser_result(
        async move {
            let setup = if crate::account::deployment::pending(&state.db).await? {
                Some(flows.setup.as_ref().ok_or_else(Error::forbidden)?)
            } else {
                None
            };
            let p = providers(&state.config().await?)
                .into_iter()
                .find(|p| {
                    query.provider.as_ref().is_none_or(|id| id == &p.id)
                        && setup.is_none_or(|setup| p.id == setup.provider)
                })
                .ok_or_else(Error::forbidden)?;
            let purpose = setup.map_or(Purpose::Login, |setup| Purpose::Setup {
                groups: setup.group().is_some(),
            });
            begin(&flows, &p, &headers, purpose).await
        }
        .await,
    )
}

pub(super) async fn begin(
    flows: &Flows,
    p: &Provider,
    headers: &HeaderMap,
    purpose: Purpose,
) -> Result<Response, Error> {
    let linking = matches!(purpose, Purpose::Bind(_) | Purpose::Probe(..));
    let (url, state, grant) = if p.protocol == Protocol::Github {
        if matches!(purpose, Purpose::Setup { .. } | Purpose::Probe(..)) {
            return Err(Error::forbidden());
        }
        let state = CsrfToken::new_random();
        let (challenge, pkce) = PkceCodeChallenge::new_random_sha256();
        let url = github::authorize(flows.site()?, p, state.secret(), challenge.as_str());
        (
            url,
            state,
            Grant {
                purpose,
                issuer: p.issuer.clone(),
                client_id: p.client_id.clone(),
                protocol: p.protocol,
                provider: p.id.clone(),
                callback_path: p.callback_path(),
                nonce: Nonce::new_random(),
                pkce,
            },
        )
    } else {
        let client = if matches!(purpose, Purpose::Probe(_, _)) {
            probe_discovery(flows, p).await?
        } else {
            discover(flows, p).await?
        };
        authorize(&client, p, purpose)
    };
    let secret = browser(headers).map(str::to_owned).unwrap_or_else(random);
    flows
        .oidc
        .insert(bound_key(&digest(&secret), state.secret()), grant)?;
    let response = if linking {
        axum::Json(serde_json::json!({"url":url.as_str()})).into_response()
    } else {
        Redirect::to(url.as_str()).into_response()
    };
    bind_cookie(response, &secret)
}

async fn exchange(
    http: &Transport,
    client: &Client,
    grant: Grant,
    p: &Provider,
    code: String,
    purpose: &Purpose,
    setup: Option<&bootstrap::Authority>,
) -> Result<(SubjectIdentifier, Option<identity::Profile>), Error> {
    let tokens = client
        .exchange_code(AuthorizationCode::new(code))
        .map_err(|_| upstream())?
        .set_pkce_verifier(grant.pkce)
        .request_async(http)
        .await
        .map_err(|_| Error::unauthorized())?;
    let claims = verified_claims(client, &tokens, &grant.nonce, p)?;
    if matches!(purpose, Purpose::Setup { .. }) {
        let setup = setup
            .filter(|setup| setup.provider == p.id)
            .ok_or_else(Error::forbidden)?;
        let allowed = if let Some(group) = setup.group() {
            setup_group(http, client, &tokens, claims.subject(), group).await
        } else {
            setup.matches_subject(claims.subject().as_str())
        };
        if !allowed {
            return Err(Error::forbidden());
        }
    }
    let profile = if matches!(purpose, Purpose::Login) {
        Some(profile(http, client, &tokens, claims).await)
    } else {
        None
    };
    Ok((claims.subject().clone(), profile))
}

#[derive(Debug, Deserialize, Serialize)]
struct SetupGroups {
    #[serde(default)]
    groups: serde_json::Value,
}
impl AdditionalClaims for SetupGroups {}

async fn setup_group(
    http: &Transport,
    client: &Client,
    tokens: &CoreTokenResponse,
    subject: &SubjectIdentifier,
    group: &str,
) -> bool {
    // The exact group may be an additional signed ID token claim. Claims are used only after
    // signature, nonce, issuer, audience and subject checks have succeeded for this token.
    if tokens
        .id_token()
        .and_then(|token| {
            token.to_string().split('.').nth(1).and_then(|claims| {
                use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
                serde_json::from_slice::<SetupGroups>(&URL_SAFE_NO_PAD.decode(claims).ok()?).ok()
            })
        })
        .is_some_and(|claims| has_group(&claims.groups, group))
    {
        return true;
    }
    if client
        .user_info_url()
        .and_then(|url| https_url(url.as_str()))
        .is_none()
    {
        return false;
    }
    let Ok(request) = client.user_info(tokens.access_token().clone(), Some(subject.clone())) else {
        return false;
    };
    type Info = UserInfoClaims<SetupGroups, CoreGenderClaim>;
    let result: Result<Result<Info, _>, _> =
        tokio::time::timeout(Duration::from_secs(3), request.request_async(http)).await;
    matches!(result, Ok(Ok(info)) if has_group(&info.additional_claims().groups, group))
}

fn has_group(groups: &serde_json::Value, group: &str) -> bool {
    groups
        .as_array()
        .is_some_and(|groups| groups.iter().any(|name| name.as_str() == Some(group)))
}

fn verified_claims<'token>(
    client: &Client,
    tokens: &'token CoreTokenResponse,
    nonce: &Nonce,
    p: &Provider,
) -> Result<&'token CoreIdTokenClaims, Error> {
    let id_token = tokens.id_token().ok_or_else(Error::unauthorized)?;
    let verifier = client.id_token_verifier();
    let claims = id_token
        .claims(&verifier, nonce)
        .map_err(|_| Error::unauthorized())?;
    if claims
        .authorized_party()
        .is_some_and(|azp| azp.as_str() != p.client_id)
        || claims.issue_time() > chrono::Utc::now() + chrono::Duration::minutes(1)
    {
        return Err(Error::unauthorized());
    }
    if let Some(expected) = claims.access_token_hash() {
        let alg = id_token.signing_alg().map_err(|_| Error::unauthorized())?;
        let shared;
        let key = if alg.uses_shared_secret() {
            shared = CoreJsonWebKey::new_symmetric(p.client_secret.as_bytes().to_vec());
            &shared
        } else {
            id_token
                .signing_key(&verifier)
                .map_err(|_| Error::unauthorized())?
        };
        let actual = AccessTokenHash::from_token(tokens.access_token(), alg, key)
            .map_err(|_| Error::unauthorized())?;
        if &actual != expected {
            return Err(Error::unauthorized());
        }
    }
    let sub = claims.subject().as_str();
    if sub.is_empty() || sub.len() > 255 || !sub.is_ascii() {
        return Err(Error::unauthorized());
    }
    Ok(claims)
}

fn localized<T>(values: &LocalizedClaim<T>) -> Option<&T> {
    values
        .get(None)
        .or_else(|| values.iter().next().map(|(_, value)| value))
}

pub(super) fn profile_names(
    preferred_username: Option<&str>,
    nickname: Option<&str>,
    full_name: Option<&str>,
) -> identity::Profile {
    let login_name = preferred_username.filter(|name| crate::account::validate_name(name).is_ok());
    let nickname = [nickname, full_name]
        .into_iter()
        .flatten()
        .filter_map(|name| crate::account::profile::clean_name(name).ok())
        .find(|name| !name.is_empty());
    identity::Profile {
        login_name: login_name.map(str::to_owned),
        nickname: nickname.map(str::to_owned),
    }
}

async fn profile(
    http: &Transport,
    client: &Client,
    tokens: &CoreTokenResponse,
    claims: &CoreIdTokenClaims,
) -> identity::Profile {
    let preferred_username = claims.preferred_username().map(|name| name.as_str());
    let mut profile = profile_names(
        preferred_username,
        claims
            .nickname()
            .and_then(localized)
            .map(|name| name.as_str()),
        claims.name().and_then(localized).map(|name| name.as_str()),
    );
    let mut display_username = preferred_username.map(str::to_owned);
    if (profile.login_name.is_none() || profile.nickname.is_none())
        && client
            .user_info_url()
            .is_some_and(|url| https_url(url.as_str()).is_some())
        && let Ok(request) = client.user_info(
            tokens.access_token().clone(),
            Some(claims.subject().clone()),
        )
    {
        let result: Result<Result<CoreUserInfoClaims, _>, _> =
            tokio::time::timeout(Duration::from_secs(3), request.request_async(http)).await;
        if let Ok(Ok(info)) = result {
            let preferred_username = info.preferred_username().map(|name| name.as_str());
            let info = profile_names(
                preferred_username,
                info.nickname()
                    .and_then(localized)
                    .map(|name| name.as_str()),
                info.name().and_then(localized).map(|name| name.as_str()),
            );
            display_username = display_username.or_else(|| preferred_username.map(str::to_owned));
            profile.login_name = profile.login_name.or(info.login_name);
            profile.nickname = profile.nickname.or(info.nickname);
        }
    }
    if profile.login_name.is_none() && profile.nickname.is_none() {
        profile.nickname = display_username;
    }
    profile
}

pub(super) async fn callback(
    State(state): State<AppState>,
    Extension(flows): Extension<Arc<Flows>>,
    path: Option<Path<String>>,
    Query(q): Query<Callback>,
    site: crate::account::licensing::RequestSite,
    headers: HeaderMap,
) -> Response {
    let Some(mut grant) = browser(&headers)
        .and_then(|secret| flows.oidc.take(&bound_key(&digest(secret), &q.state)).ok())
    else {
        return browser_result(Err(Error::unauthorized()));
    };
    let purpose = std::mem::replace(&mut grant.purpose, Purpose::Login);
    let linking = matches!(purpose, Purpose::Bind(_));
    let probing = matches!(purpose, Purpose::Probe(_, _));
    let result = async move {
        let p = if let Purpose::Probe(p, session) = &purpose {
            super::diagnostics::check(&state, &headers, session).await?;
            *p.clone()
        } else {
            let cfg = state.config().await?;
            providers(&cfg)
                .into_iter()
                .find(|p| {
                    p.id == grant.provider
                        && p.callback_path() == grant.callback_path
                        && p.issuer == grant.issuer
                        && p.client_id == grant.client_id
                        && p.protocol == grant.protocol
                })
                .ok_or_else(Error::forbidden)?
        };
        if path.as_deref() != (!p.legacy).then_some(&p.id)
            || q.iss.as_ref().is_some_and(|iss| iss != &p.issuer)
            || q.error.is_some()
        {
            return Err(Error::unauthorized());
        }
        let code = q
            .code
            .filter(|c| !c.is_empty())
            .ok_or_else(Error::unauthorized)?;
        let (sub, profile) = if p.protocol == Protocol::Github {
            let _permit = flows.network.try_acquire().map_err(|_| upstream())?;
            let (sub, profile) =
                github::identity(&flows.http, flows.site()?, &p, &code, &grant.pkce).await?;
            (sub, Some(profile))
        } else {
            let client = if probing {
                probe_discovery(&flows, &p).await?
            } else {
                discover(&flows, &p).await?
            };
            let _permit = flows.network.try_acquire().map_err(|_| upstream())?;
            exchange(
                &flows.http,
                &client.client,
                grant,
                &p,
                code,
                &purpose,
                flows.setup.as_ref(),
            )
            .await?
        };
        if probing {
            return Ok(super::diagnostics::result(true));
        }
        if let Purpose::Bind(target) = purpose {
            bindings::complete(
                &state,
                &headers,
                &p,
                sub.as_str(),
                target,
                flows.allow_owner_binding,
            )
            .await?;
            return Ok(Redirect::to(&format!("{}&oidc=linked", bindings::SETTINGS)).into_response());
        }
        if matches!(purpose, Purpose::Setup { .. }) {
            if !crate::account::deployment::pending(&state.db).await? {
                return Err(Error::forbidden());
            }
            return bootstrap::challenge(&flows, &headers, p, sub.as_str().into());
        }
        let mut session = identity::sign_in_with_binding(
            &state,
            &site,
            [p.method(), &p.issuer, sub.as_str()],
            profile,
            |cfg| {
                if !providers(cfg).contains(&p) {
                    return Err(Error::forbidden());
                }
                Ok(registration(cfg, p.enable_registration))
            },
            flows.allow_owner_binding,
        )
        .await?;
        let destination = if session.name_conflict {
            "/play-stats?section=account&account=username"
        } else {
            "/"
        };
        let mut response = Redirect::to(destination).into_response();
        if let Some(cookie) = session.response.headers_mut().remove(header::SET_COOKIE) {
            response.headers_mut().insert(header::SET_COOKIE, cookie);
        }
        Ok(response)
    }
    .await;
    if probing && result.is_err() {
        super::diagnostics::result(false)
    } else if linking && result.is_err() {
        Redirect::to(&format!("{}&oidc=failed", bindings::SETTINGS)).into_response()
    } else {
        browser_result(result)
    }
}
