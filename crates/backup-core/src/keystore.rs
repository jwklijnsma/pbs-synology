//! Encryption key handling: where the key lives and how it is loaded.
//!
//! The key is a PBS key file (`proxmox-backup-client key create` makes the same
//! thing), so backups can also be restored with `proxmox-backup-client
//! --keyfile`. A key file may be protected by a passphrase; for unattended runs
//! the passphrase comes from `PBS_ENCRYPTION_PASSWORD` or from `key.passphrase`
//! (mode 0600) in the data directory. A key stored without passphrase is kept
//! in a 0600 file instead, like the API token secret.

use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result, bail};

use agent_common::config::{EncryptionConfig, KeyStatus};
use agent_common::paths;
use agent_common::secret::write_private;
use pbs_client::crypt::{CryptConfig, KeyConfig};

/// The passphrase for unattended runs: `PBS_ENCRYPTION_PASSWORD`, else `key.passphrase`.
pub fn stored_passphrase() -> Option<String> {
    if let Ok(p) = std::env::var("PBS_ENCRYPTION_PASSWORD") {
        if !p.is_empty() {
            return Some(p);
        }
    }
    let text = std::fs::read_to_string(paths::passphrase_path()).ok()?;
    let t = text.trim_end_matches(['\r', '\n']).to_string();
    (!t.is_empty()).then_some(t)
}

pub fn read_keyfile(path: &Path) -> Result<KeyConfig> {
    let text = std::fs::read_to_string(path).with_context(|| format!("unable to read key file {}", path.display()))?;
    KeyConfig::from_json(&text)
}

pub fn status(enc: &EncryptionConfig) -> KeyStatus {
    let path = enc.keyfile_path();
    let mut st = KeyStatus { path: path.display().to_string(), passphrase_available: stored_passphrase().is_some(), ..Default::default() };
    if !path.is_file() {
        return st;
    }
    st.exists = true;
    match read_keyfile(&path) {
        Ok(kf) => {
            st.protected = kf.is_protected();
            st.created = kf.created.clone();
            st.fingerprint = kf.stored_fingerprint().map(|f| f.short()).unwrap_or_default();
            if st.fingerprint.is_empty() && !kf.is_protected() {
                if let Ok(c) = kf.decrypt(None) {
                    st.fingerprint = c.fingerprint().short();
                }
            }
        }
        Err(err) => st.error = format!("{err:#}"),
    }
    st
}

/// Load the key for a backup run. `None` when encryption is off.
pub fn load_crypt(enc: &EncryptionConfig) -> Result<Option<Arc<CryptConfig>>> {
    if !enc.enabled {
        return Ok(None);
    }
    Ok(Some(Arc::new(load_key(&enc.keyfile_path(), None)?)))
}

/// Load a key file; `passphrase` overrides the stored one.
pub fn load_key(path: &Path, passphrase: Option<&str>) -> Result<CryptConfig> {
    let kf = read_keyfile(path)?;
    if !kf.is_protected() {
        return kf.decrypt(None);
    }
    let stored = stored_passphrase();
    let pw = passphrase.or(stored.as_deref());
    match pw {
        Some(pw) => kf.decrypt(Some(pw)),
        None => bail!(
            "the key file {} is protected by a passphrase: set PBS_ENCRYPTION_PASSWORD or put it in {}",
            path.display(),
            paths::passphrase_path().display()
        ),
    }
}

fn guard_replace(path: &Path, replace: bool) -> Result<()> {
    if path.exists() && !replace {
        bail!(
            "a key already exists at {}; replacing it makes backups made with it unreadable unless you keep a copy of that key",
            path.display()
        );
    }
    Ok(())
}

/// Create a new random key at the configured path and return the key file text.
/// With `passphrase` the file is protected and the passphrase is stored for
/// unattended runs when `store_passphrase` is set.
pub fn create_key(enc: &EncryptionConfig, passphrase: Option<&str>, store_passphrase: bool, replace: bool) -> Result<String> {
    let path = enc.keyfile_path();
    guard_replace(&path, replace)?;
    let (kf, _crypt) = KeyConfig::generate(passphrase, None)?;
    let json = kf.to_json()?;
    write_private(&path, json.as_bytes())?;
    sync_passphrase_file(passphrase, store_passphrase)?;
    Ok(json)
}

/// Install a key file (checking it opens with `passphrase`). With
/// `keep_protected` false the key is stored without passphrase, which is what
/// unattended backups on a NAS need.
pub fn import_key(enc: &EncryptionConfig, key_json: &str, passphrase: Option<&str>, keep_protected: bool, replace: bool) -> Result<KeyStatus> {
    let path = enc.keyfile_path();
    guard_replace(&path, replace)?;
    let kf = KeyConfig::from_json(key_json)?;
    let crypt = kf.decrypt(passphrase)?;
    let stored = if keep_protected { kf } else { KeyConfig::from_crypt(&crypt, None, None)? };
    write_private(&path, stored.to_json()?.as_bytes())?;
    sync_passphrase_file(passphrase.filter(|_| keep_protected), keep_protected)?;
    Ok(status(enc))
}

/// The key file for download, protected with `passphrase` (or unprotected if `None`).
pub fn export_key(enc: &EncryptionConfig, passphrase: Option<&str>) -> Result<String> {
    let crypt = load_key(&enc.keyfile_path(), None)?;
    let kf = KeyConfig::from_crypt(&crypt, passphrase, None)?;
    kf.to_json()
}

/// Change the passphrase of the stored key file.
pub fn change_passphrase(enc: &EncryptionConfig, old: Option<&str>, new: Option<&str>, store_passphrase: bool) -> Result<()> {
    let path = enc.keyfile_path();
    let kf = read_keyfile(&path)?;
    let old_stored = stored_passphrase();
    let updated = kf.change_passphrase(old.or(old_stored.as_deref()), new)?;
    write_private(&path, updated.to_json()?.as_bytes())?;
    sync_passphrase_file(new, store_passphrase)?;
    Ok(())
}

fn sync_passphrase_file(passphrase: Option<&str>, store: bool) -> Result<()> {
    let path = paths::passphrase_path();
    match passphrase {
        Some(pw) if store => write_private(&path, format!("{pw}\n").as_bytes()),
        _ => {
            let _ = std::fs::remove_file(&path);
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A different value on every call, so the tests carry no fixed secrets.
    fn nonce() -> String {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        format!("{t:x}{:x}", N.fetch_add(1, Ordering::Relaxed))
    }

    fn with_dir<T>(name: &str, f: impl FnOnce(&EncryptionConfig) -> T) -> T {
        let dir = std::env::temp_dir().join(format!("pbs-keystore-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let enc = EncryptionConfig { enabled: true, keyfile: dir.join("key.json").display().to_string() };
        let out = f(&enc);
        let _ = std::fs::remove_dir_all(&dir);
        out
    }

    #[test]
    fn create_status_export_import() {
        with_dir("flow", |enc| {
            assert!(!status(enc).exists);
            assert!(load_crypt(enc).is_err());
            create_key(enc, None, false, false).unwrap();
            let st = status(enc);
            assert!(st.exists && !st.protected);
            assert_eq!(st.fingerprint.split(':').count(), 8);
            let crypt = load_crypt(enc).unwrap().unwrap();
            assert!(create_key(enc, None, false, false).is_err(), "must not overwrite silently");

            // a protected export opens only with its passphrase and has the same key
            let pass = nonce();
            let export = export_key(enc, Some(&pass)).unwrap();
            let kf = KeyConfig::from_json(&export).unwrap();
            assert!(kf.is_protected());
            assert_eq!(kf.decrypt(Some(&pass)).unwrap().fingerprint(), crypt.fingerprint());
            assert!(kf.decrypt(Some(&nonce())).is_err());

            // restoring it into a fresh place yields the same key
            let other = EncryptionConfig { enabled: true, keyfile: format!("{}.2", enc.keyfile) };
            let st2 = import_key(&other, &export, Some(&pass), false, false).unwrap();
            assert!(!st2.protected);
            assert_eq!(st2.fingerprint, st.fingerprint);
            assert!(import_key(&other, &export, Some(&nonce()), false, true).is_err());
        });
    }

    #[test]
    fn disabled_means_no_key() {
        let enc = EncryptionConfig::default();
        assert!(load_crypt(&enc).unwrap().is_none());
    }
}
