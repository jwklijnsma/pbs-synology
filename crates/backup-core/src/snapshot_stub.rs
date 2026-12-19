//! Placeholder for systems without btrfs snapshots (macOS, Windows, Android):
//! backups always read the live files.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

/// Whether the process may read every file (administrator / root).
pub fn is_root() -> bool {
    #[cfg(unix)]
    {
        unsafe { libc::geteuid() == 0 }
    }
    #[cfg(not(unix))]
    {
        false
    }
}

pub fn is_btrfs(_path: &Path) -> bool {
    false
}

/// Nothing to clean up without snapshots.
pub fn cleanup_stale() {}

pub struct ShareSnapshots;

impl ShareSnapshots {
    pub fn create(_paths: &[PathBuf]) -> Result<Self> {
        bail!("file system snapshots are not supported on this platform");
    }

    pub fn map_path(&self, live: &Path) -> Result<PathBuf> {
        Ok(live.to_path_buf())
    }
}
