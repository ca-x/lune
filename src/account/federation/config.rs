mod lazycat;

use std::collections::HashSet;

use serde::Deserialize;
use serde_json::Value;
use url::Url;

pub(super) fn https_url(value: &str) -> Option<Url> {
    let url = Url::parse(value).ok()?;
    (value.starts_with("https://")
        && !value.bytes().any(|c| c.is_ascii_whitespace() || c == b'\\')
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none())
    .then_some(url)
}

pub(super) fn site_base(value: &str) -> Option<String> {
    let url = https_url(value)?;
    (url.path() == "/" && url.query().is_none()).then(|| url.origin().ascii_serialization())
}

#[derive(Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) struct Provider {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub button_text: String,
    pub enabled: bool,
    #[serde(default)]
    pub protocol: Protocol,
    pub issuer: String,
    pub client_id: String,
    #[serde(default)]
    pub client_secret: String,
    #[serde(default)]
    pub enable_registration: bool,
    #[serde(default)]
    min_trust_level: u64,
    #[serde(skip)]
    pub legacy: bool,
    #[serde(skip)]
    pub auto_login: bool,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(super) enum Protocol {
    #[default]
    Oidc,
    Github,
}

impl Provider {
    pub(super) fn parse(value: &Value, legacy: bool) -> Option<Self> {
        Self::details(value, legacy).filter(|p| p.enabled)
    }
    pub(super) fn details(value: &Value, legacy: bool) -> Option<Self> {
        let mut p: Self = serde_json::from_value(value.clone()).ok()?;
        if legacy {
            p.id = "oidc".into();
        }
        p.legacy = p.id == "oidc" && (legacy || value["legacyCallback"] == true);
        p.validate()
    }
    fn validate(self) -> Option<Self> {
        let issuer = https_url(&self.issuer)?;
        (self.min_trust_level == 0
            && issuer.query().is_none()
            && !self.client_id.trim().is_empty()
            && (1..=64).contains(&self.id.len())
            && self.id.bytes().all(url_char)
            && (self.protocol != Protocol::Github
                || (!self.legacy
                    && self.issuer == super::github::ISSUER
                    && !self.client_secret.trim().is_empty())))
        .then_some(self)
    }
    pub(super) fn method(&self) -> &'static str {
        match self.protocol {
            Protocol::Oidc => "oidc",
            Protocol::Github => "github",
        }
    }
    pub fn label(&self) -> &str {
        [&self.name, &self.button_text, &self.id]
            .into_iter()
            .find(|s| !s.trim().is_empty())
            .unwrap_or(&self.id)
    }
    pub fn callback_path(&self) -> String {
        let path = "/api/auth/oidc/callback";
        if self.legacy {
            path.into()
        } else {
            format!("{path}/{}", self.id)
        }
    }
}

pub(super) fn saved_rows(cfg: &Value) -> Vec<Value> {
    match cfg.get("OIDCProviders") {
        Some(rows) => rows.as_array().cloned().unwrap_or_default(),
        None if cfg["OIDCAuthConfig"].is_object() => {
            let mut legacy = cfg["OIDCAuthConfig"].clone();
            legacy["id"] = "oidc".into();
            legacy["legacyCallback"] = true.into();
            vec![legacy]
        }
        _ => Vec::new(),
    }
}

pub(super) fn providers(cfg: &Value) -> Vec<Provider> {
    let mut result = match cfg.get("OIDCProviders") {
        None => Provider::parse(&cfg["OIDCAuthConfig"], true)
            .into_iter()
            .collect(),
        Some(Value::Array(rows)) => {
            let mut ids = HashSet::new();
            let mut duplicates = HashSet::new();
            for id in rows.iter().filter_map(|r| r["id"].as_str()) {
                if !ids.insert(id) {
                    duplicates.insert(id);
                }
            }
            rows.iter()
                .filter_map(|r| Provider::parse(r, false))
                .filter(|p| !duplicates.contains(p.id.as_str()))
                .collect()
        }
        Some(_) => Vec::new(),
    };
    lazycat::merge(&mut result, |key| std::env::var(key).ok());
    result
}

pub(super) fn url_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Telegram {
    enabled: bool,
    pub bot_token: String,
    pub bot_username: String,
    pub webhook_secret: String,
    #[serde(default)]
    pub auto_register: bool,
}
impl Telegram {
    pub fn parse(cfg: &Value) -> Option<Self> {
        let tg: Self = serde_json::from_value(cfg["TelegramAuthConfig"].clone()).ok()?;
        let (id, key) = tg.bot_token.split_once(':')?;
        (tg.enabled
            && id
                .parse::<u64>()
                .ok()
                .is_some_and(|n| n != 0 && n.to_string() == id)
            && (20..=128).contains(&key.len())
            && key.bytes().all(url_char)
            && (5..=32).contains(&tg.bot_username.len())
            && tg.bot_username.to_ascii_lowercase().ends_with("bot")
            && tg
                .bot_username
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            && (32..=256).contains(&tg.webhook_secret.len())
            && tg.webhook_secret.bytes().all(url_char)
            && tg.webhook_secret != key)
            .then_some(tg)
    }
    pub fn bot_id(&self) -> &str {
        self.bot_token.split(':').next().unwrap_or_default()
    }
}

pub(super) fn registration(cfg: &Value, enabled: bool) -> bool {
    enabled
        && cfg
            .pointer("/UserConfig/AllowRegister")
            .is_none_or(|v| v == true)
        && cfg
            .pointer("/UserConfig/RequireInviteCode")
            .is_none_or(|v| v == false)
}
