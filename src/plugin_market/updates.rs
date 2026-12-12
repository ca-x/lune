use super::*;
use crate::storage::{save_setting, setting_value};

const KEY: &str = "plugin_market_updates";

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Schedule {
    hours: u32,
    selected: BTreeMap<String, String>,
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Settings {
    schedule: Schedule,
    checked: i64,
    results: BTreeMap<String, String>,
}

impl Settings {
    async fn load(state: &AppState) -> Result<Self, Error> {
        setting_value(&state.db, KEY)
            .await?
            .map(serde_json::from_value)
            .transpose()
            .map(|value| value.unwrap_or_default())
            .map_err(Error::internal)
    }

    async fn save(&self, state: &AppState) -> Result<(), Error> {
        save_setting(
            &state.db,
            KEY,
            &serde_json::to_value(self).map_err(Error::internal)?,
        )
        .await?;
        Ok(())
    }

    fn due(&self, now: i64) -> bool {
        self.schedule.hours != 0
            && !self.schedule.selected.is_empty()
            && (self.checked == 0
                || now < self.checked
                || now - self.checked >= i64::from(self.schedule.hours) * 3600)
    }
}

impl Schedule {
    fn includes(&self, row: &Listing) -> bool {
        self.hours != 0 && self.selected.get(&row.id) == Some(&row.repository)
    }
}

pub(super) async fn read(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(check): Query<ViewerCheck>,
) -> Result<Json<Settings>, Error> {
    manage(&user, &check)?;
    Ok(Json(Settings::load(&state).await?))
}

pub(super) async fn write(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(check): Query<ViewerCheck>,
    Json(schedule): Json<Schedule>,
) -> Result<Json<Settings>, Error> {
    manage(&user, &check)?;
    let market = state.plugins.market();
    let _change = market.change().await;
    let installed = market.list();
    if !matches!(schedule.hours, 0 | 6 | 12 | 24)
        || (schedule.hours != 0 && schedule.selected.is_empty())
        || schedule.selected.iter().any(|(id, repo)| {
            !installed
                .iter()
                .any(|row| row.id == *id && row.repository == *repo)
        })
    {
        return Err(Error::bad("Invalid plugin update schedule"));
    }
    let mut settings = Settings::load(&state).await?;
    settings.schedule = schedule;
    settings.checked = 0;
    settings.results.clear();
    settings.save(&state).await?;
    Ok(Json(settings))
}

pub(super) async fn forget(state: &AppState, id: &str) -> Result<(), Error> {
    let mut settings = Settings::load(state).await?;
    if settings.schedule.selected.remove(id).is_some() {
        settings.results.remove(id);
        if settings.schedule.selected.is_empty() {
            settings.schedule.hours = 0;
        }
        settings.save(state).await?;
    }
    Ok(())
}

pub(super) async fn check_current(state: &AppState, old: &Listing) -> Result<(), Error> {
    if Settings::load(state).await?.schedule.includes(old)
        && state.plugins.market().list().iter().any(|row| {
            row.id == old.id && row.repository == old.repository && row.version == old.version
        })
    {
        return Ok(());
    }
    Err(Error::bad("Plugin or update preference changed"))
}

async fn upgrade(
    state: &AppState,
    network: &Network,
    old: &Listing,
    catalog: &Catalog,
    proof: &Proof,
) -> Result<String, Error> {
    let plugin = catalog
        .plugins
        .iter()
        .find(|item| item.id == old.id)
        .ok_or_else(invalid)?;
    let next = catalog.listing(plugin);
    if !next.supported
        || !next
            .license
            .available(state.licenses.professional_plugins())
    {
        return Ok("unsupported".into());
    }
    if version(&next.version) <= version(&old.version) {
        return Ok("current".into());
    }
    let bytes = download(network, catalog, plugin, None).await?;
    let _ = apply_install(
        state,
        old.id.clone(),
        Capability::supported(&old.id).ok_or_else(invalid)?,
        next.license,
        proof.clone(),
        bytes,
        Origin::Automatic(old),
    )
    .await?;
    Ok(format!("{} → {}", old.version, next.version))
}

async fn check(state: &AppState) -> Result<(), Error> {
    let settings = Settings::load(state).await?;
    let now = chrono::Utc::now().timestamp();
    if !settings.due(now) {
        return Ok(());
    }
    let network = Network::load(state).await?;
    let market = state.plugins.market();
    let mut results = BTreeMap::new();
    let mut catalogs = BTreeMap::new();
    for old in market
        .list()
        .iter()
        .filter(|row| settings.schedule.includes(row))
    {
        if !catalogs.contains_key(&old.repository) {
            catalogs.insert(
                old.repository.clone(),
                latest(&network, &old.repository).await,
            );
        }
        let result = match &catalogs[&old.repository] {
            Ok((catalog, proof)) => upgrade(state, &network, old, catalog, proof)
                .await
                .unwrap_or_else(|_| "install_failed".into()),
            Err(_) => "catalog_failed".into(),
        };
        results.insert(old.id.clone(), result);
    }
    let _change = market.change().await;
    let mut current = Settings::load(state).await?;
    if current.schedule.hours == settings.schedule.hours
        && current.schedule.selected == settings.schedule.selected
    {
        current.checked = now;
        current.results = results;
        current.save(state).await?;
    }
    Ok(())
}

pub(crate) async fn run(state: AppState) {
    loop {
        if let Err(error) = check(&state).await {
            tracing::warn!(error = %error.1, "Plugin update check failed");
        }
        tokio::time::sleep(Duration::from_secs(60)).await;
    }
}

#[test]
fn schedule_is_opt_in_and_survives_restart() {
    let mut settings = Settings::default();
    assert!(!settings.due(100_000));
    settings.schedule.hours = 6;
    assert!(!settings.due(100_000));
    settings
        .schedule
        .selected
        .insert(PARENTAL.into(), REPOSITORY.into());
    assert!(settings.due(100_000));
    settings.checked = 100_000;
    let restored: Settings =
        serde_json::from_value(serde_json::to_value(settings).unwrap()).unwrap();
    assert!(!restored.due(121_599));
    assert!(restored.due(121_600));
}
