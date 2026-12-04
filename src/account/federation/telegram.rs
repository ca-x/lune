use super::{
    Flows, bind_cookie, bound_key, browser, browser_result,
    config::{Telegram, registration},
    identity, random, valid_token,
};
use crate::{AppState, Error, account::digest};
use axum::{
    Extension, Json,
    extract::State,
    http::HeaderMap,
    response::{IntoResponse, Redirect, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
use subtle::ConstantTimeEq;

pub(super) struct Challenge {
    browser_hash: String,
    config_hash: String,
}
pub(super) struct Magic {
    config_hash: String,
    user_id: i64,
}
impl Telegram {
    fn config_hash(&self) -> String {
        digest(&format!(
            "{}:{}:{}",
            self.bot_token, self.bot_username, self.webhook_secret
        ))
    }
}
async fn start(
    state: &AppState,
    flows: &Flows,
    headers: &HeaderMap,
) -> Result<(String, String, String), Error> {
    flows.site()?;
    let tg = Telegram::parse(&state.config().await?).ok_or_else(Error::forbidden)?;
    let token = random();
    let secret = browser(headers).map(str::to_owned).unwrap_or_else(random);
    flows.telegram.insert(
        digest(&token),
        Challenge {
            browser_hash: digest(&secret),
            config_hash: tg.config_hash(),
        },
    )?;
    Ok((
        format!("https://t.me/{}?start={token}", tg.bot_username),
        tg.bot_username,
        secret,
    ))
}
pub(super) async fn login(
    State(state): State<AppState>,
    Extension(flows): Extension<Arc<Flows>>,
    headers: HeaderMap,
) -> Response {
    browser_result(
        async {
            let (link, _, secret) = start(&state, &flows, &headers).await?;
            bind_cookie(Redirect::to(&link).into_response(), &secret)
        }
        .await,
    )
}
pub(super) async fn start_json(
    State(state): State<AppState>,
    Extension(flows): Extension<Arc<Flows>>,
    headers: HeaderMap,
) -> Result<Response, Error> {
    let (link, name, secret) = start(&state, &flows, &headers).await?;
    bind_cookie(
        Json(json!({"success":true,"deepLink":link,"botUsername":name})).into_response(),
        &secret,
    )
}
fn telegram_request(headers: &HeaderMap, tg: &Telegram) -> Result<(), Error> {
    let mut values = headers.get_all("x-telegram-bot-api-secret-token").iter();
    if let Some(value) = values.next()
        && values.next().is_none()
        && bool::from(value.as_bytes().ct_eq(tg.webhook_secret.as_bytes()))
    {
        return Ok(());
    }
    Err(Error::forbidden())
}
fn sender(update: &Value) -> Option<(i64, &str)> {
    let msg = &update["message"];
    let id = msg["from"]["id"].as_i64()?;
    let token = msg["text"].as_str()?.strip_prefix("/start ")?;
    (valid_token(token)
        && msg["chat"]["type"] == "private"
        && id > 0
        && msg["from"]["is_bot"] == false
        && msg["chat"]["id"].as_i64() == Some(id))
    .then_some((id, token))
}
pub(super) async fn webhook(
    State(state): State<AppState>,
    Extension(flows): Extension<Arc<Flows>>,
    headers: HeaderMap,
    Json(update): Json<Value>,
) -> Result<Json<Value>, Error> {
    let site = flows.site()?;
    let tg = Telegram::parse(&state.config().await?).ok_or_else(Error::forbidden)?;
    telegram_request(&headers, &tg)?;
    let ack = Json(json!({"ok":true}));
    let Some((id, token)) = sender(&update) else {
        return Ok(ack);
    };
    let challenge_key = digest(token);
    let Ok(challenge) = flows.telegram.take(&challenge_key) else {
        return Ok(ack);
    };
    if challenge.config_hash != tg.config_hash() {
        return Ok(ack);
    }
    let magic = random();
    let magic_key = bound_key(&challenge.browser_hash, &magic);
    flows.magic.insert(
        magic_key,
        Magic {
            config_hash: tg.config_hash(),
            user_id: id,
        },
    )?;
    // Username and forwarded-message fields are intentionally irrelevant to the identity.
    // Telegram executes a Bot API method returned directly in the webhook response.
    // This keeps the magic link in the authenticated private-chat exchange.
    Ok(Json(
        json!({"method":"sendMessage", "chat_id":id,"text":format!("请在发起登录的浏览器中打开链接。\nOpen this link in the browser where you started signing in.\n\n{site}/login#telegram={magic}"),"link_preview_options":{"is_disabled":true}}),
    ))
}
#[derive(Deserialize)]
pub(super) struct Verification {
    token: String,
}
pub(super) async fn verify(
    State(state): State<AppState>,
    Extension(flows): Extension<Arc<Flows>>,
    site: crate::account::licensing::RequestSite,
    headers: HeaderMap,
    Json(body): Json<Verification>,
) -> Result<Response, Error> {
    flows.site()?;
    let secret = browser(&headers).ok_or_else(Error::unauthorized)?;
    if !valid_token(&body.token) {
        return Err(Error::unauthorized());
    }
    let cfg = state.config().await?;
    let tg = Telegram::parse(&cfg).ok_or_else(Error::forbidden)?;
    let grant = flows.magic.take(&bound_key(&digest(secret), &body.token))?;
    if grant.config_hash != tg.config_hash() {
        return Err(Error::forbidden());
    }
    identity::sign_in_with_binding(
        &state,
        &site,
        ["telegram", tg.bot_id(), &grant.user_id.to_string()],
        None,
        |cfg| {
            let current = Telegram::parse(cfg)
                .filter(|t| t.config_hash() == grant.config_hash)
                .ok_or_else(Error::forbidden)?;
            Ok(registration(cfg, current.auto_register))
        },
        false,
    )
    .await
    .map(|auth| auth.response)
}
