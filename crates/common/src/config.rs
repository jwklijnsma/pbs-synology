//! Agent configuration (`/var/packages/PBSAgent/var/config.toml`).

use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::schedule::Schedule;
use crate::util::{hostname, sanitize_name};

/// Agent configuration.
///
/// There is deliberately no retention/prune setting: agents never delete
/// snapshots. Retention is a PBS prune job on the datastore. (Old config
/// files with a `[retention]` table still load; serde ignores the table.)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Config {
    pub server: ServerConfig,
    pub backup: BackupConfig,
    pub schedule: Schedule,
    pub encryption: EncryptionConfig,
}

/// Client-side encryption. With it on, every chunk is encrypted with AES-256-GCM
/// before it leaves this machine; the server and anyone with access to its
/// disks see only ciphertext. Backups can be read back only with the key.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct EncryptionConfig {
    pub enabled: bool,
    /// Key file in the Proxmox Backup key format. Empty = `encryption-key.json`
    /// in the data directory. A passphrase-protected key needs the passphrase in
    /// `PBS_ENCRYPTION_PASSWORD` or in `key.passphrase` next to the config.
    pub keyfile: String,
}

/// What may be shown about the key. Never contains key material.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeyStatus {
    pub path: String,
    pub exists: bool,
    /// The key file is protected by a passphrase.
    pub protected: bool,
    /// A passphrase is available for unattended runs (env var or file).
    pub passphrase_available: bool,
    /// Short fingerprint as the PBS web UI shows it.
    pub fingerprint: String,
    pub created: String,
    pub error: String,
}

impl EncryptionConfig {
    pub fn keyfile_path(&self) -> std::path::PathBuf {
        let k = self.keyfile.trim();
        if k.is_empty() { crate::paths::keyfile_path() } else { std::path::PathBuf::from(k) }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ServerConfig {
    /// Host name or IP address of the Proxmox Backup Server.
    pub host: String,
    pub port: u16,
    /// Datastore name.
    pub datastore: String,
    /// Optional namespace inside the datastore (e.g. `nas/office`).
    pub namespace: String,
    /// API token id, e.g. `backup@pbs!synology`.
    pub auth_id: String,
    /// Pinned SHA-256 certificate fingerprint (`aa:bb:...`). Empty = use system trust store.
    pub fingerprint: String,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            host: String::new(),
            port: 8007,
            datastore: String::new(),
            namespace: String::new(),
            auth_id: String::new(),
            fingerprint: String::new(),
        }
    }
}

impl ServerConfig {
    /// The API token secret lives in its own file (mode 0600), never in config.toml.
    pub fn has_secret(&self) -> bool {
        crate::secret::load().map(|s| !s.is_empty()).unwrap_or(false)
    }

    pub fn secret(&self) -> Result<String> {
        crate::secret::load().context("no API token secret configured")
    }

    pub fn set_secret(&mut self, secret: &str) -> Result<()> {
        crate::secret::store(secret)
    }

    pub fn is_configured(&self) -> bool {
        !self.host.is_empty() && !self.datastore.is_empty() && !self.auth_id.is_empty() && self.has_secret()
    }

    /// Clean up values people commonly paste from the PBS web UI:
    /// `https://host:8007/`, the ACL path `/datastore/NAME`, `/` around namespaces.
    pub fn normalize(&mut self) {
        self.host = normalize_host(&self.host);
        self.datastore = normalize_datastore(&self.datastore);
        self.namespace = self.namespace.trim().trim_matches('/').to_string();
        self.auth_id = self.auth_id.trim().to_string();
        self.fingerprint = self.fingerprint.trim().to_string();
    }
}

/// `https://pbs.lan:8007/` -> `pbs.lan` (the port lives in its own field).
pub fn normalize_host(host: &str) -> String {
    let h = host.trim();
    let h = h.strip_prefix("https://").or_else(|| h.strip_prefix("http://")).unwrap_or(h);
    let h = h.split('/').next().unwrap_or("");
    // Strip a trailing :port, but leave bare IPv6 addresses alone.
    match h.rsplit_once(':') {
        Some((name, port)) if port.chars().all(|c| c.is_ascii_digit()) && !name.contains(':') => name.to_string(),
        _ => h.to_string(),
    }
}

/// `/datastore/BackupStore` (the ACL path) or `BackupStore/` -> `BackupStore`.
pub fn normalize_datastore(store: &str) -> String {
    let s = store.trim().trim_matches('/');
    s.strip_prefix("datastore/").unwrap_or(s).trim_matches('/').to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct BackupConfig {
    /// PBS backup id (group name). Empty = lower-case computer name.
    pub backup_id: String,
    /// Folders to back up. Each becomes one `.pxar.didx` archive.
    pub sources: Vec<Source>,
    /// Glob patterns (matched against the full path, case-sensitive) to skip.
    pub exclude: Vec<String>,
    /// Apply the built-in Synology exclusion list (`@eaDir`, `#recycle`, ...).
    pub default_excludes: bool,
    /// Take a read-only btrfs snapshot of each shared folder first for a
    /// consistent point-in-time copy (needs root, falls back to live files).
    pub use_snapshot: bool,
    /// Store uid/gid and the full permission bits (restores to another Linux
    /// host keep ownership). Off = files stored as 0644/0755, owner 0.
    pub preserve_owner: bool,
    /// Store symbolic links as links (otherwise they are skipped).
    pub symlinks: bool,
    /// Upload chunks in parallel (HTTP/2 streams in flight).
    pub upload_concurrency: usize,
}

impl Default for BackupConfig {
    fn default() -> Self {
        Self {
            backup_id: String::new(),
            sources: Vec::new(),
            exclude: Vec::new(),
            default_excludes: true,
            use_snapshot: true,
            preserve_owner: true,
            symlinks: true,
            upload_concurrency: 8,
        }
    }
}

impl BackupConfig {
    pub fn effective_backup_id(&self) -> String {
        if self.backup_id.trim().is_empty() {
            sanitize_name(&hostname())
        } else {
            sanitize_name(self.backup_id.trim())
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Source {
    /// Absolute path of a folder, e.g. `/volume1/homes` or `/volume1/photo`.
    pub path: String,
    /// Archive name (without `.pxar.didx`). Empty = derived from the path.
    pub archive: String,
}

impl Source {
    pub fn effective_archive(&self) -> String {
        if self.archive.trim().is_empty() {
            sanitize_name(&self.path).to_lowercase()
        } else {
            sanitize_name(self.archive.trim())
        }
    }
}

/// Built-in exclusions (glob syntax, case-insensitive, matched on the full path).
pub const DEFAULT_EXCLUDES: &[&str] = &[
    // Synology metadata: thumbnails, indexes, recycle bins, snapshots.
    "**/@eaDir",
    "**/#recycle",
    "**/#snapshot",
    "**/@tmp",
    "**/@sharebin",
    "**/@SynoDrive",
    "**/@SynologyDrive*",
    "**/.SynologyWorkingDirectory",
    "**/@Recently-Snapshot",
    "**/.@__thumb",
    "**/@__thumb",
    // macOS / Windows clutter that lands on SMB shares.
    "**/.DS_Store",
    "**/._*",
    "**/.AppleDouble",
    "**/.TemporaryItems",
    "**/Thumbs.db",
    "**/desktop.ini",
    "**/$RECYCLE.BIN",
    "**/~$*",
    "**/*.tmp",
    // Windows and macOS system files that can not or should not be backed up.
    "**/$Recycle.Bin",
    "**/System Volume Information",
    "**/pagefile.sys",
    "**/hiberfil.sys",
    "**/swapfile.sys",
    "**/.Trash",
    "**/.Trashes",
    "**/.fseventsd",
    "**/.Spotlight-V100",
    "**/.DocumentRevisions-V100",
];

impl Config {
    pub fn load(path: &Path) -> Result<Config> {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                // Tolerate a UTF-8 BOM from Windows editors.
                let mut cfg: Config = toml::from_str(text.trim_start_matches('\u{feff}'))
                    .with_context(|| format!("invalid config file {path:?}"))?;
                cfg.server.normalize();
                Ok(cfg)
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(err) => Err(err).with_context(|| format!("unable to read {path:?}")),
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let text = toml::to_string_pretty(self)?;
        crate::util_fs::atomic_write(path, text.as_bytes())
    }

    /// Validate the parts needed to run a backup.
    pub fn validate(&self) -> Result<()> {
        let s = &self.server;
        if s.host.trim().is_empty() {
            bail!("no server configured");
        }
        if s.datastore.trim().is_empty() {
            bail!("no datastore configured");
        }
        if !s.auth_id.contains('!') {
            bail!("auth id must be an API token id like 'user@pbs!tokenname'");
        }
        if !s.has_secret() {
            bail!("no API token secret configured");
        }
        if self.backup.sources.is_empty() {
            bail!("no backup sources configured");
        }
        if self.encryption.enabled && !self.encryption.keyfile_path().is_file() {
            bail!(
                "encryption is on but there is no key at {} - create or import a key first",
                self.encryption.keyfile_path().display()
            );
        }
        let mut names = std::collections::HashSet::new();
        for src in &self.backup.sources {
            let p = Path::new(&src.path);
            if !p.is_absolute() {
                bail!("source path '{}' is not absolute", src.path);
            }
            if !names.insert(src.effective_archive()) {
                bail!("duplicate archive name '{}' - set distinct archive names", src.effective_archive());
            }
        }
        if !s.fingerprint.is_empty() {
            crate::util_fs::parse_fingerprint(&s.fingerprint)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_toml() {
        let mut c = Config::default();
        c.server.host = "pbs.lan".into();
        c.backup.sources.push(Source { path: "/volume1/homes".into(), archive: String::new() });
        let text = toml::to_string_pretty(&c).unwrap();
        let back: Config = toml::from_str(&text).unwrap();
        assert_eq!(c, back);
        assert_eq!(back.backup.sources[0].effective_archive(), "volume1-homes");
    }

    #[test]
    fn normalizes_pasted_values() {
        assert_eq!(normalize_datastore("/datastore/BackupStore"), "BackupStore");
        assert_eq!(normalize_datastore("datastore/BackupStore/"), "BackupStore");
        assert_eq!(normalize_datastore(" BackupStore "), "BackupStore");
        assert_eq!(normalize_host("https://backup.lan:8007/"), "backup.lan");
        assert_eq!(normalize_host("192.168.1.5"), "192.168.1.5");
        assert_eq!(normalize_host("fe80::1"), "fe80::1");
    }

    #[test]
    fn load_tolerates_bom() {
        let path = std::env::temp_dir().join(format!("pbs-agent-bom-{}.toml", std::process::id()));
        std::fs::write(&path, "\u{feff}[server]\ndatastore = \"/datastore/X\"\n").unwrap();
        let c = Config::load(&path).unwrap();
        assert_eq!(c.server.datastore, "X");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn encryption_defaults_off() {
        let c: Config = toml::from_str("[server]\nhost = \"x\"\n").unwrap();
        assert!(!c.encryption.enabled);
        let c: Config = toml::from_str("[encryption]\nenabled = true\nkeyfile = \"/k.json\"\n").unwrap();
        assert!(c.encryption.enabled);
        assert_eq!(c.encryption.keyfile_path(), std::path::PathBuf::from("/k.json"));
    }

    #[test]
    fn partial_toml_uses_defaults() {
        let c: Config = toml::from_str("[server]\nhost = \"x\"\n").unwrap();
        assert_eq!(c.server.port, 8007);
        assert!(c.backup.use_snapshot);
    }
}
