use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::security::random_hex;

const KEYCHAIN_SERVICE: &str = "evolutio";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SecretBackend {
    Keychain,
    File,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BoundSecret {
    base_url: String,
    key: String,
}

pub struct SecretStore {
    file_path: PathBuf,
    allow_keychain: bool,
    backend: Mutex<SecretBackend>,
    file_lock: Mutex<()>,
}

impl SecretStore {
    pub fn new(data_dir: PathBuf, allow_keychain: bool) -> Self {
        let initial = if allow_keychain && probe_keychain_available() {
            SecretBackend::Keychain
        } else {
            SecretBackend::File
        };
        Self {
            file_path: data_dir.join("secrets.json"),
            allow_keychain,
            backend: Mutex::new(initial),
            file_lock: Mutex::new(()),
        }
    }

    pub fn backend(&self) -> SecretBackend {
        *self.backend.lock().unwrap()
    }

    /// Stores a key bound to `base_url`. Never logs or returns the key.
    pub fn set_key(
        &self,
        mind_id: &str,
        base_url: &str,
        key: &str,
    ) -> Result<SecretBackend, String> {
        let bound = BoundSecret {
            base_url: normalize_url_key(base_url),
            key: key.to_string(),
        };
        let encoded = serde_json::to_string(&bound).map_err(|e| e.to_string())?;

        if self.allow_keychain {
            let account = account_name(mind_id);
            if let Ok(entry) = keyring::Entry::new(KEYCHAIN_SERVICE, &account)
                && entry.set_password(&encoded).is_ok()
            {
                let _ = self.delete_from_file(mind_id);
                *self.backend.lock().unwrap() = SecretBackend::Keychain;
                return Ok(SecretBackend::Keychain);
            }
        }

        self.write_to_file(mind_id, &bound)?;
        *self.backend.lock().unwrap() = SecretBackend::File;
        Ok(SecretBackend::File)
    }

    /// Retrieves the key ONLY if it is bound to `expected_base_url`.
    /// If the URL no longer matches, deletes the stale key and returns `None`.
    pub fn get_key(&self, mind_id: &str, expected_base_url: &str) -> Option<String> {
        let expected = normalize_url_key(expected_base_url);

        if self.allow_keychain {
            let account = account_name(mind_id);
            if let Ok(entry) = keyring::Entry::new(KEYCHAIN_SERVICE, &account)
                && let Ok(raw) = entry.get_password()
                && let Ok(bound) = serde_json::from_str::<BoundSecret>(&raw)
            {
                if bound.base_url == expected {
                    return Some(bound.key);
                } else {
                    let _ = entry.delete_credential();
                    return None;
                }
            }
        }

        let bound = self.read_from_file(mind_id)?;
        if bound.base_url == expected {
            Some(bound.key)
        } else {
            let _ = self.delete_from_file(mind_id);
            None
        }
    }

    pub fn has_key(&self, mind_id: &str, expected_base_url: &str) -> bool {
        self.get_key(mind_id, expected_base_url)
            .is_some_and(|k| !k.is_empty())
    }

    pub fn delete_key(&self, mind_id: &str) {
        if self.allow_keychain {
            let account = account_name(mind_id);
            if let Ok(entry) = keyring::Entry::new(KEYCHAIN_SERVICE, &account) {
                let _ = entry.delete_credential();
            }
        }
        let _ = self.delete_from_file(mind_id);
    }

    fn read_file_map(&self) -> BTreeMap<String, BoundSecret> {
        let Ok(bytes) = fs::read(&self.file_path) else {
            return BTreeMap::new();
        };
        serde_json::from_slice(&bytes).unwrap_or_default()
    }

    fn read_from_file(&self, mind_id: &str) -> Option<BoundSecret> {
        let _g = self.file_lock.lock().unwrap();
        self.read_file_map().remove(mind_id)
    }

    fn write_to_file(&self, mind_id: &str, bound: &BoundSecret) -> Result<(), String> {
        let _g = self.file_lock.lock().unwrap();
        let mut map = self.read_file_map();
        map.insert(mind_id.to_string(), bound.clone());
        let bytes = serde_json::to_vec_pretty(&map).map_err(|e| e.to_string())?;
        atomic_write_private(&self.file_path, &bytes)
    }

    fn delete_from_file(&self, mind_id: &str) -> Result<(), String> {
        let _g = self.file_lock.lock().unwrap();
        if !self.file_path.exists() {
            return Ok(());
        }
        let mut map = self.read_file_map();
        if map.remove(mind_id).is_some() {
            let bytes = serde_json::to_vec_pretty(&map).map_err(|e| e.to_string())?;
            atomic_write_private(&self.file_path, &bytes)?;
        }
        Ok(())
    }
}

/// Atomically writes a secret file with `0600` permissions set at creation time on Unix,
/// so it is never briefly world-readable.
fn atomic_write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("path has no parent: {}", path.display()))?;
    fs::create_dir_all(parent).map_err(|e| format!("create parent dir: {e}"))?;

    let tmp_path = parent.join(format!(".secrets.tmp.{}", random_hex(6)));
    let write_res: Result<(), String> = (|| {
        let mut opts = OpenOptions::new();
        opts.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts
            .open(&tmp_path)
            .map_err(|e| format!("create private temp file: {e}"))?;
        f.write_all(bytes)
            .map_err(|e| format!("write private temp file: {e}"))?;
        f.sync_all()
            .map_err(|e| format!("sync private temp file: {e}"))?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(e) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("rename private file: {e}"));
    }
    Ok(())
}

fn account_name(mind_id: &str) -> String {
    format!("mind:{mind_id}")
}

fn normalize_url_key(url: &str) -> String {
    url.trim().trim_end_matches('/').to_string()
}

fn probe_keychain_available() -> bool {
    if std::env::var_os("EVOLUTIO_NO_KEYCHAIN").is_some() {
        return false;
    }
    let Ok(entry) = keyring::Entry::new(KEYCHAIN_SERVICE, "__probe__") else {
        return false;
    };
    match entry.get_password() {
        Ok(_) | Err(keyring::Error::NoEntry) => true,
        Err(_) => false,
    }
}
