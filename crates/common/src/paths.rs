//! Well-known file system locations.
//!
//! On DSM 7 the package framework gives every package a writable
//! `/var/packages/<pkg>/var` directory owned by the package user. It is kept
//! across upgrades. `PBS_AGENT_DATA_DIR` overrides it (tests, other distros).

use std::path::PathBuf;

pub fn data_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("PBS_AGENT_DATA_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }
    // DSM 7: $SYNOPKG_PKGVAR. DSM 6: the persistent package etc directory.
    for sub in ["var", "etc"] {
        let dsm = PathBuf::from(format!("/var/packages/{}/{sub}", crate::PACKAGE_NAME));
        if dsm.is_dir() {
            return dsm;
        }
    }
    PathBuf::from("/var/lib/pbs-agent")
}

pub fn config_path() -> PathBuf {
    data_dir().join("config.toml")
}

pub fn secret_path() -> PathBuf {
    data_dir().join("token.secret")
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
