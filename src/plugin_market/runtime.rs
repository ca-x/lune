use std::{
    collections::HashMap,
    ffi::{CStr, CString, c_char},
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, RwLock},
};

use libloading::Library;
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex, MutexGuard};

use super::{BINARY_LIMIT, Capability, HLS, Listing, PARENTAL, Proof, invalid, platform, version};
use crate::Error;

type Transform = unsafe extern "C" fn(*const c_char) -> *mut c_char;
type Clean = unsafe extern "C" fn(*const c_char, *const c_char) -> *mut c_char;
type Free = unsafe extern "C" fn(*mut c_char);

enum Function {
    Hls(Clean),
    Parental(Transform),
    #[cfg(test)]
    Fixture(fn(&str) -> String),
}

pub(crate) struct Module {
    _library: Option<Library>,
    function: Function,
    free: Free,
}

impl Module {
    fn load(folder: &Path, bytes: &[u8], capability: Capability) -> Result<Self, Error> {
        let mut temp = tempfile::NamedTempFile::new_in(folder).map_err(Error::internal)?;
        temp.write_all(bytes).map_err(Error::internal)?;
        let path = temp.into_temp_path();
        // SAFETY: bytes were verified against the author-certified catalog. ABI v2 fixes
        // the signatures and ownership rules. Function pointers cannot outlive the library.
        unsafe {
            let library = Library::new(&*path).map_err(|_| invalid())?;
            let api = library
                .get::<unsafe extern "C" fn() -> u32>(b"plugin_api_version\0")
                .map_err(|_| invalid())?;
            if api() != 2 {
                return Err(invalid());
            }
            let function = match capability {
                Capability::Hls => Function::Hls(
                    *library
                        .get(b"plugin_clean_playlist\0")
                        .map_err(|_| invalid())?,
                ),
                Capability::Parental => Function::Parental(
                    *library
                        .get(b"plugin_parental_normalize\0")
                        .map_err(|_| invalid())?,
                ),
            };
            let free = *library.get(b"plugin_free\0").map_err(|_| invalid())?;
            Ok(Self {
                _library: Some(library),
                function,
                free,
            })
        }
    }

    fn output(&self, result: *mut c_char) -> Option<String> {
        if result.is_null() {
            return None;
        }
        // SAFETY: the module returned a NUL-terminated allocation owned by that module.
        unsafe {
            let value = CStr::from_ptr(result).to_str().ok().map(str::to_owned);
            (self.free)(result);
            value
        }
    }

    pub(crate) fn clean(&self, playlist: &str, url: &str) -> Option<String> {
        let Function::Hls(clean) = self.function else {
            return None;
        };
        let playlist = CString::new(playlist).ok()?;
        let url = CString::new(url).ok()?;
        // SAFETY: both inputs remain valid NUL-terminated strings during the call.
        self.output(unsafe { clean(playlist.as_ptr(), url.as_ptr()) })
    }

    pub(crate) fn normalize(&self, value: &str) -> Option<String> {
        match self.function {
            Function::Parental(normalize) => {
                let value = CString::new(value).ok()?;
                // SAFETY: the input remains a valid NUL-terminated string during the call.
                self.output(unsafe { normalize(value.as_ptr()) })
            }
            #[cfg(test)]
            Function::Fixture(normalize) => Some(normalize(value)),
            Function::Hls(_) => None,
        }
    }
}

struct Installed {
    row: Listing,
    module: Arc<Module>,
}

#[derive(Clone)]
pub(crate) struct Runtime {
    dir: Arc<PathBuf>,
    installed: Arc<RwLock<HashMap<String, Installed>>>,
    change: Arc<Mutex<()>>,
}

impl Runtime {
    pub(crate) fn load() -> Self {
        let dir = PathBuf::from(std::env::var_os("DATA_DIR").unwrap_or_else(|| "data".into()))
            .join("plugins");
        Self::load_dir(dir)
    }

    pub(crate) fn load_dir(dir: PathBuf) -> Self {
        let mut installed = HashMap::new();
        for id in [HLS, PARENTAL] {
            match File::open(dir.join(id)) {
                Ok(file) => match Self::restore(&dir, id, file) {
                    Ok(entry) => {
                        installed.insert(id.to_owned(), entry);
                    }
                    Err(_) => tracing::warn!(plugin = id, "Ignoring an invalid installed plugin"),
                },
                Err(error) if error.kind() != io::ErrorKind::NotFound => {
                    tracing::warn!(plugin = id, %error, "Cannot read installed plugin")
                }
                Err(_) => {}
            }
        }
        Self {
            dir: Arc::new(dir),
            installed: Arc::new(RwLock::new(installed)),
            change: Arc::new(Mutex::new(())),
        }
    }

    fn restore(dir: &Path, id: &str, mut file: File) -> Result<Installed, Error> {
        let mut len = [0; 4];
        file.read_exact(&mut len).map_err(|_| invalid())?;
        let len = u32::from_be_bytes(len) as usize;
        if len > 2 * 1024 * 1024 {
            return Err(invalid());
        }
        let mut metadata = vec![0; len];
        file.read_exact(&mut metadata).map_err(|_| invalid())?;
        let proof: Proof = serde_json::from_slice(&metadata).map_err(|_| invalid())?;
        let mut bytes = Vec::new();
        file.take((BINARY_LIMIT + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| invalid())?;
        let row = Self::verified(id, &proof, &bytes)?;
        let capability = Capability::supported(id).ok_or_else(invalid)?;
        Ok(Installed {
            row,
            module: Arc::new(Module::load(dir, &bytes, capability)?),
        })
    }

    fn verified(id: &str, proof: &Proof, bytes: &[u8]) -> Result<Listing, Error> {
        let catalog = proof.verify()?;
        let plugin = catalog
            .plugins
            .iter()
            .find(|plugin| plugin.id == id)
            .ok_or_else(invalid)?;
        let binary = plugin.binaries.get(&platform()).ok_or_else(invalid)?;
        if bytes.len() > BINARY_LIMIT
            || !binary
                .sha256
                .eq_ignore_ascii_case(&format!("{:x}", Sha256::digest(bytes)))
        {
            return Err(invalid());
        }
        Ok(catalog.listing(plugin))
    }

    pub(super) async fn change(&self) -> MutexGuard<'_, ()> {
        self.change.lock().await
    }

    pub(super) fn installed(&self, id: &str) -> bool {
        self.installed
            .read()
            .expect("plugin registry")
            .contains_key(id)
    }

    pub(super) fn install(
        &self,
        id: &str,
        capability: Capability,
        proof: Proof,
        bytes: &[u8],
    ) -> Result<Listing, Error> {
        let row = Self::verified(id, &proof, bytes)?;
        let mut installed = self.installed.write().map_err(Error::internal)?;
        if let Some(item) = installed.get(id)
            && (item.row.repository != row.repository
                || version(&row.version) < version(&item.row.version))
        {
            return Err(Error::bad(
                "Plugin updates must come from the installed repository and cannot downgrade",
            ));
        }
        fs::create_dir_all(&*self.dir).map_err(Error::internal)?;
        let module = Arc::new(Module::load(&self.dir, bytes, capability)?);
        let metadata = serde_json::to_vec(&proof).map_err(Error::internal)?;
        let mut file = tempfile::NamedTempFile::new_in(&*self.dir).map_err(Error::internal)?;
        file.write_all(&(metadata.len() as u32).to_be_bytes())
            .map_err(Error::internal)?;
        file.write_all(&metadata).map_err(Error::internal)?;
        file.write_all(bytes).map_err(Error::internal)?;
        file.as_file().sync_all().map_err(Error::internal)?;
        file.persist(self.dir.join(id)).map_err(Error::internal)?;
        installed.insert(
            id.to_owned(),
            Installed {
                row: row.clone(),
                module,
            },
        );
        Ok(row)
    }

    pub(super) fn remove(&self, id: &str) -> Result<(), Error> {
        if Capability::supported(id).is_none() {
            return Err(Error::bad("Unknown plugin"));
        }
        let mut installed = self.installed.write().map_err(Error::internal)?;
        match fs::remove_file(self.dir.join(id)) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(Error::internal(error)),
        }
        installed.remove(id);
        Ok(())
    }

    pub(super) fn list(&self) -> Vec<Listing> {
        let mut rows = self
            .installed
            .read()
            .expect("plugin registry")
            .values()
            .map(|entry| entry.row.clone())
            .collect::<Vec<_>>();
        rows.sort_by(|a, b| a.id.cmp(&b.id));
        rows
    }

    pub(super) fn module(&self, id: &str, professional: bool) -> Option<Arc<Module>> {
        let installed = self.installed.read().ok()?;
        let entry = installed.get(id)?;
        entry
            .row
            .license
            .available(professional)
            .then(|| entry.module.clone())
    }

    #[cfg(test)]
    pub(crate) fn parental_fixture(&self, normalize: fn(&str) -> String) {
        use super::Requirement;
        unsafe extern "C" fn unused_free(_: *mut c_char) {
            unreachable!("fixture owns its strings")
        }
        let module = Arc::new(Module {
            _library: None,
            function: Function::Fixture(normalize),
            free: unused_free,
        });
        let row = Listing {
            id: PARENTAL.into(),
            name: "Parental controls".into(),
            description: String::new(),
            repository: String::new(),
            release: "v0.0.0".into(),
            version: "v0.0.0".into(),
            supported: true,
            license: Requirement::Professional,
            update_available: false,
        };
        self.installed
            .write()
            .unwrap()
            .insert(PARENTAL.into(), Installed { row, module });
    }
}
