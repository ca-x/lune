//! Include the last published directory and its manual matches in owner-encrypted backups.
//! Scan tickets are installation-local and are never restored.
use super::*;
use std::collections::{HashMap, HashSet};

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Archive {
    sources: Vec<SavedSource>,
    items: Vec<file::Model>,
}
#[derive(Serialize, Deserialize)]
struct SavedSource {
    id: String,
    name: String,
    kind: String,
    address: String,
    username: String,
    secret: String,
    namespace: String,
}
impl Archive {
    pub(crate) fn is_empty(&self) -> bool {
        self.sources.is_empty() && self.items.is_empty()
    }
}
pub(crate) async fn export(tx: &DatabaseTransaction) -> Result<Archive, Error> {
    let sources = origin::Entity::find()
        .all(tx)
        .await?
        .into_iter()
        .map(|r| SavedSource {
            id: r.id,
            name: r.name,
            kind: r.kind,
            address: r.address,
            username: r.username,
            secret: r.secret,
            namespace: r.namespace,
        })
        .collect();
    Ok(Archive {
        sources,
        items: file::Entity::find().all(tx).await?,
    })
}
pub(crate) async fn restore(tx: &DatabaseTransaction, mut archive: Archive) -> Result<(), Error> {
    let invalid = || Error::bad("Invalid NAS backup");
    let mut sources = Vec::new();
    let mut namespaces = HashMap::new();
    let mut unique = HashSet::new();
    for row in archive.sources {
        let source = Source {
            id: row.id,
            name: row.name,
            kind: row.kind,
            address: row.address,
            username: row.username,
            password: row.secret,
        };
        validate_source(&source)?;
        if row.namespace.len() != 32
            || !row.namespace.bytes().all(|b| b.is_ascii_hexdigit())
            || !unique.insert(row.namespace.clone())
            || namespaces
                .insert(source.id.clone(), row.namespace.clone())
                .is_some()
        {
            return Err(invalid());
        }
        let mut fresh = empty_row(&source);
        fresh.namespace = row.namespace;
        sources.push(fresh.into_active_model().reset_all());
    }
    let mut folders = HashSet::new();
    let mut ids = HashSet::new();
    for item in &mut archive.items {
        item.search_name = item.name.to_lowercase();
        let ns = namespaces.get(&item.source_id).ok_or_else(invalid)?;
        let (parent, name) = item.path.rsplit_once('/').unwrap_or(("", &item.path));
        let dir = item.kind == "folder";
        if !valid_path(&item.path)
            || item.id != opaque(ns, &item.path)
            || !ids.insert(item.id.clone())
            || item.name != name
            || item.parent_id != (!parent.is_empty()).then(|| opaque(ns, parent))
            || kind(name, dir) != Some(&item.kind)
            || item.size < -1
            || item.modified.len() > 256
            || item
                .manual_match
                .as_ref()
                .is_some_and(|s| item.kind != "video" || !(s.is_empty() || valid_match(s)))
        {
            return Err(invalid());
        }
        if dir {
            folders.insert(item.id.clone());
        }
    }
    if archive
        .items
        .iter()
        .any(|i| i.parent_id.as_ref().is_some_and(|id| !folders.contains(id)))
    {
        return Err(invalid());
    }
    crate::storage::nas::rebuild_browse_projection(&mut archive.items);
    origin::Entity::delete_many().exec(tx).await?; // FK cascades old entries, even when restoring an older snapshot without NAS.
    for batch in sources.chunks(32) {
        origin::Entity::insert_many(batch.iter().cloned())
            .exec_without_returning(tx)
            .await?;
    }
    for batch in archive.items.chunks(64) {
        file::Entity::insert_many(
            batch
                .iter()
                .cloned()
                .map(|i| i.into_active_model().reset_all()),
        )
        .exec_without_returning(tx)
        .await?;
    }
    Ok(())
}
