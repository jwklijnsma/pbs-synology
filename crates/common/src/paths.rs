//! Well-known file system locations.
//!
//! On DSM 7 the package framework gives every package a writable
//! `/var/packages/<pkg>/var` directory owned by the package user. It is kept
//! across upgrades. `PBS_AGENT_DATA_DIR` overrides it (tests, other distros).

use std::path::PathBuf;

pub fn data_dir() -> PathBuf {
    for var in ["PBS_AGENT_DATA_DIR", "PBS_BACKUP_DATA_DIR"] {
        if let Ok(dir) = std::env::var(var) {
            if !dir.is_empty() {
                return PathBuf::from(dir);
            }
        }
    }
    // DSM 7: $SYNOPKG_PKGVAR. DSM 6: the persistent package etc directory.
    for sub in ["var", "etc"] {
        let dsm = PathBuf::from(format!("/var/packages/{}/{sub}", crate::PACKAGE_NAME));
        if dsm.is_dir() {
            return dsm;
        }
    }
    portable_data_dir()
}

/// Per-user data directory of the `pbs-backup` client on other systems.
fn portable_data_dir() -> PathBuf {
    let env_dir = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    if cfg!(windows) {
        if let Some(appdata) = env_dir("APPDATA") {
            return appdata.join("pbs-backup");
        }
    } else if cfg!(target_os = "macos") {
        if let Some(home) = env_dir("HOME") {
            return home.join("Library").join("Application Support").join("pbs-backup");
        }
    } else {
        #[cfg(unix)]
        let is_root = unsafe { libc::geteuid() } == 0;
        #[cfg(not(unix))]
        let is_root = false;
        // root keeps the historic location (also used by tests and plain Linux installs)
        if !is_root || cfg!(target_os = "android") {
            if let Some(xdg) = env_dir("XDG_CONFIG_HOME") {
                return xdg.join("pbs-backup");
            }
            if let Some(home) = env_dir("HOME") {
                return home.join(".config").join("pbs-backup");
            }
        }
    }
    if cfg!(target_os = "android") {
        // `adb shell` has no HOME; this directory is writable for the shell user.
        return PathBuf::from("/data/local/tmp/pbs-backup");
    }
    PathBuf::from(if cfg!(windows) { "pbs-backup-data" } else { "/var/lib/pbs-agent" })
}

pub fn config_path() -> PathBuf {
    data_dir().join("config.toml")
}

pub fn secret_path() -> PathBuf {
    data_dir().join("token.secret")
}

/// The encryption key file (PBS key file format).
pub fn keyfile_path() -> PathBuf {
    data_dir().join("encryption-key.json")
}

/// Optional file with the passphrase of a protected key file (unattended runs).
pub fn passphrase_path() -> PathBuf {
    data_dir().join("key.passphrase")
}

pub fn state_path() -> PathBuf {
    data_dir().join("state.json")
}

pub fn socket_path() -> PathBuf {
    if let Ok(p) = std::env::var("PBS_AGENT_SOCKET") {
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    data_dir().join("agent.sock")
}

pub fn logs_dir() -> PathBuf {
    data_dir().join("logs")
}

/// Directory below each volume where btrfs snapshots are created temporarily.
pub const SNAPSHOT_DIR_NAME: &str = "@pbsagent-snapshots";

/// Daily rolling log files are named `agent.YYYY-MM-DD.log`.
pub const LOG_FILE_PREFIX: &str = "agent";
pub const LOG_FILE_SUFFIX: &str = "log";

/// Log files, newest first.
pub fn log_files() -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(logs_dir())
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| {
                    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                    name.starts_with(&format!("{LOG_FILE_PREFIX}.")) && name.ends_with(&format!(".{LOG_FILE_SUFFIX}"))
                })
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    files.reverse();
    files
}
