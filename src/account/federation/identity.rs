use crate::{
    AppState, Error, account,
    storage::{
        self,
        entities::{entry, viewer},
    },
};
use axum::response::Response;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sea_orm::{
    ActiveValue::Set, ColumnTrait, EntityTrait, QueryFilter, TransactionTrait,
    sea_query::OnConflict,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

// A private library kind travels with its viewer through deletion and encrypted backup/restore.
const KIND: &str = "federation_identity";

pub(super) async fn sign_in(
    state: &AppState,
    identity: [&str; 3],
    registration: impl Fn(&Value) -> Result<bool, Error>,
) -> Result<Response, Error> {
    let binding = json!(identity);
    let name = format!(
        "ext-{}",
        URL_SAFE_NO_PAD.encode(Sha256::digest(binding.to_string().as_bytes()))
    );
    if name == state.owner {
        return Err(Error::forbidden());
    }
    let hash = if viewer::Entity::find_by_id(&name)
        .one(&state.db)
        .await?
        .is_none()
    {
        if !registration(&state.config().await?)? {
            return Err(Error::forbidden());
        }
        Some(account::hash_secret(super::random()).await?)
    } else {
        None
    };

    let tx = state.db.begin().await?;
    let created = if let Some(hash) = hash {
        // A simultaneous registration may win. Only the successful insert may establish a binding.
        viewer::Entity::insert(viewer::ActiveModel {
            username: Set(name.clone()),
            hash: Set(hash),
            admin: Set(false),
            banned: Set(false),
            created: Set(account::now()),
        })
        .on_conflict(
            OnConflict::column(viewer::Column::Username)
                .do_nothing()
                .to_owned(),
        )
        .exec_without_returning(&tx)
        .await?
            == 1
    } else {
        false
    };
    storage::lock_viewer(&tx, &name).await?;
    // Serialize session issuance with owner changes, including provider disable and invite policy.
    let cfg = storage::locked_config(&tx).await?;
    let can_register = registration(&cfg)?;
    if created {
        if !can_register
            || cfg
                .pointer("/UserConfig/Users")
                .and_then(Value::as_array)
                .is_some_and(|users| users.iter().any(|u| u["username"] == name))
            || entry::Entity::find()
                .filter(entry::Column::Username.eq(&name))
                .one(&tx)
                .await?
                .is_some()
        {
            return Err(Error::forbidden());
        }
        storage::put(&tx, &name, KIND, "subject", binding.clone()).await?;
        account::permissions::new_viewer(&tx, &name, None).await?;
    }
    let viewer = viewer::Entity::find_by_id(&name)
        .one(&tx)
        .await?
        .ok_or_else(Error::unauthorized)?;
    if viewer.banned || storage::item(&tx, &name, KIND, "subject").await?.as_ref() != Some(&binding)
    {
        return Err(Error::forbidden());
    }
    let token = account::issue(&tx, &name).await?;
    account::stats::note_login(&tx, &name, account::now()).await?;
    tx.commit().await?;
    account::with_cookie(json!({"ok":true}), &token, account::SESSION_SECONDS)
}
