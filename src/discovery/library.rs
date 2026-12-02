//! Account permission for browsing Douban or using it as a source of library metadata.
use super::settings::Provider;
use crate::{AppState, Error, plugins};
use serde_json::Value;

#[derive(Clone, Default)]
pub(crate) struct DoubanCatalog {
    pub(super) cache: super::provider_routes::DoubanCache,
}

impl DoubanCatalog {
    pub(crate) fn configured(&self, config: &Value) -> bool {
        Provider::Douban.reason(config).is_none()
    }

    pub(crate) async fn require(
        &self,
        state: &AppState,
        user: &str,
        config: &Value,
    ) -> Result<(), Error> {
        if self.configured(config) && plugins::enabled(state, user, "douban-catalog").await? {
            Ok(())
        } else {
            Err(Error::forbidden())
        }
    }
}
