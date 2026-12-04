use std::collections::{HashMap, HashSet};

use super::{AppState, Source, SourceAccess, Value};
use crate::{
    Error,
    plugins::{Entry, Runtime},
};

#[derive(Default, Clone)]
pub(crate) struct CmsProviders;

#[derive(Default, Clone)]
pub(crate) struct IptvProviders;

fn visible(sources: Vec<Source>, permitted: impl Fn(&Source) -> bool) -> Vec<Source> {
    let mut seen = HashSet::new();
    sources
        .into_iter()
        .filter(|s| {
            // The first definition owns the key, including its site-wide restrictions.
            seen.insert(s.key.clone()) && !s.disabled && permitted(s)
        })
        .collect()
}

impl CmsProviders {
    pub(super) fn visible(&self, config: &Value, access: &SourceAccess<'_>) -> Vec<Source> {
        visible(
            Source::load(config, &["SourceConfig", "api_site"], "api"),
            |s| access.permits(&s.key, s.adult),
        )
    }
    pub(super) fn enabled(
        &self,
        config: &Value,
        access: &SourceAccess<'_>,
        disabled: &HashSet<String>,
    ) -> Vec<Source> {
        self.visible(config, access)
            .into_iter()
            .filter(|s| !disabled.contains(&format!("cms:{}", s.key)))
            .collect()
    }
}

impl IptvProviders {
    pub(super) fn visible(&self, config: &Value, access: &SourceAccess<'_>) -> Vec<Source> {
        visible(
            Source::load(config, &["LiveConfig", "live_sources", "lives"], "url"),
            // Legacy enabledApis lists CMS keys only, even when a live service shares a key.
            |s| !s.adult || access.adults,
        )
    }
    pub(super) fn enabled(
        &self,
        config: &Value,
        access: &SourceAccess<'_>,
        disabled: &HashSet<String>,
    ) -> Vec<Source> {
        self.visible(config, access)
            .into_iter()
            .filter(|s| !disabled.contains(&format!("iptv:{}", s.key)))
            .collect()
    }
}

pub(crate) fn plugin_entries(
    runtime: &Runtime,
    config: &Value,
    user: &str,
) -> Result<Vec<Entry>, Error> {
    let access = SourceAccess::new(config, user);
    let cms = runtime.service::<CmsProviders>()?.visible(config, &access);
    let iptv = runtime.service::<IptvProviders>()?.visible(config, &access);
    Ok(cms
        .iter()
        .map(|s| Entry::cms(&s.key, &s.name, s.adult))
        .chain(iptv.iter().map(|s| Entry::iptv(&s.key, &s.name, s.adult)))
        .collect())
}

pub(crate) async fn cms_for_user(
    state: &AppState,
    config: &Value,
    user: &str,
) -> Result<Vec<Source>, Error> {
    let disabled = crate::plugins::disabled(state, user).await?;
    Ok(state.plugins.service::<CmsProviders>()?.enabled(
        config,
        &SourceAccess::new(config, user),
        &disabled,
    ))
}

pub(crate) async fn device_sites(
    state: &AppState,
    config: &Value,
    bound_user: Option<&str>,
) -> Result<Vec<Source>, Error> {
    let device = &config["tvbox"];
    let access = SourceAccess {
        adults: device["showAdultContent"].as_bool().unwrap_or_else(|| {
            bound_user.is_some()
                || config["SiteConfig"]["ShowAdultContent"]
                    .as_bool()
                    .unwrap_or(false)
        }),
        enabled: device["enabledApis"]
            .as_array()
            .filter(|keys| !keys.is_empty())
            .map(|keys| keys.iter().collect()),
        emby: None,
    };
    if let Some(user) = bound_user {
        let sources = cms_for_user(state, config, user).await?;
        return Ok(sources
            .into_iter()
            .filter(|s| access.permits(&s.key, s.adult))
            .collect());
    }
    // A shared device is its own principal, without any account preferences or group memberships.
    Ok(state
        .plugins
        .service::<CmsProviders>()?
        .visible(config, &access))
}

pub(crate) fn weights(sites: &[Source]) -> HashMap<String, u64> {
    sites.iter().map(|s| (s.key.clone(), s.weight)).collect()
}

pub(crate) async fn smart_weights(
    state: &AppState,
    user: &str,
) -> Result<HashMap<String, u64>, Error> {
    Ok(weights(
        &cms_for_user(state, &state.config().await?, user).await?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn legacy_cms_allowlist_keeps_unrelated_live_stations_and_respects_adult_policy() {
        let config = json!({
            "UserConfig": {"Users":[{"username":"old","tags":["family"]}],
                           "Tags":[{"name":"family","enabledApis":["archive"],"showAdultContent":false}]},
            "api_site": {"archive":{"api":"https://cms.test/"},"hidden":{"api":"https://other.test/"}},
            "LiveConfig": [{"key":"news","url":"https://iptv.test/feed"},
                           {"key":"adult","url":"https://iptv.test/adult","is_adult":true},
                           {"key":"off","url":"https://iptv.test/off","disabled":true}]
        });
        let access = SourceAccess::new(&config, "old");
        let keys = |sources: Vec<Source>| sources.into_iter().map(|s| s.key).collect::<Vec<_>>();
        assert_eq!(keys(CmsProviders.visible(&config, &access)), ["archive"]);
        assert_eq!(keys(IptvProviders.visible(&config, &access)), ["news"]);
        let disabled = HashSet::from(["iptv:news".to_owned()]);
        assert!(
            IptvProviders
                .enabled(&config, &access, &disabled)
                .is_empty()
        );
        assert_eq!(
            keys(CmsProviders.enabled(&config, &access, &disabled)),
            ["archive"]
        );
    }
}
