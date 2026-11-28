//! Read-only btrfs snapshots of DSM shared folders (the Linux counterpart of
//! VSS in the Windows agent).
//!
//! On a btrfs volume every DSM shared folder (`/volumeN/<share>`) is its own
//! subvolume. Before the backup we create `btrfs subvolume snapshot -r` of the
//! share into `/volumeN/@pbsagent-snapshots/`, read the files from there, and
//! delete the snapshot afterwards. This needs root: when the agent runs as
//! the (default) package user, or the volume is ext4, live files are used.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use tracing::{info, warn};

use agent_common::paths::SNAPSHOT_DIR_NAME;

const BTRFS_SUPER_MAGIC: i64 = 0x9123_683E;
const BTRFS_FIRST_FREE_OBJECTID: u64 = 256;

pub fn is_root() -> bool {
    unsafe { libc::geteuid() == 0 }
}

fn btrfs_bin() -> Option<PathBuf> {
    for p in ["/sbin/btrfs", "/usr/sbin/btrfs", "/bin/btrfs", "/usr/bin/btrfs"] {
        if Path::new(p).exists() {
            return Some(PathBuf::from(p));
        }
    }
    None
}

pub fn is_btrfs(path: &Path) -> bool {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = CString::new(path.as_os_str().as_bytes()) else { return false };
    let mut st: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statfs(c.as_ptr(), &mut st) } != 0 {
        return false;
    }
    #[allow(clippy::unnecessary_cast)]
    let magic = st.f_type as i64;
    magic == BTRFS_SUPER_MAGIC
}

/// A btrfs subvolume root has inode 256.
pub fn is_subvolume(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    is_btrfs(path) && std::fs::metadata(path).map(|m| m.ino() == BTRFS_FIRST_FREE_OBJECTID).unwrap_or(false)
}

/// `/volume1/photo/2024` -> (`/volume1`, `/volume1/photo`, `2024`).
pub fn split_share(path: &Path) -> Option<(PathBuf, PathBuf, PathBuf)> {
    let mut comps = path.components();
    if comps.next() != Some(Component::RootDir) {
        return None;
    }
    let vol = match comps.next() {
        Some(Component::Normal(v)) if v.to_string_lossy().starts_with("volume") => v.to_owned(),
        _ => return None,
    };
    let share = match comps.next() {
        Some(Component::Normal(s)) => s.to_owned(),
        _ => return None,
    };
    let volume = Path::new("/").join(vol);
    let share_root = volume.join(share);
    Some((volume, share_root, comps.as_path().to_path_buf()))
}

struct Snap {
    path: PathBuf,
}

/// Snapshots of all shares touched by one backup run. Deleted on drop.
pub struct ShareSnapshots {
    btrfs: PathBuf,
    /// share root -> snapshot
    snaps: BTreeMap<PathBuf, Snap>,
}

impl ShareSnapshots {
    /// Snapshot every share that contains one of `paths`.
    pub fn create(paths: &[PathBuf]) -> Result<ShareSnapshots> {
        if !is_root() {
            bail!("btrfs snapshots need root (the package runs as its own user; see README 'Run as root')");
        }
        let btrfs = btrfs_bin().context("btrfs tool not found")?;
        let mut out = ShareSnapshots { btrfs, snaps: BTreeMap::new() };
        let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%S");
        for p in paths {
            let (volume, share_root, _) =
                split_share(p).with_context(|| format!("{} is not inside a /volumeN shared folder", p.display()))?;
            if out.snaps.contains_key(&share_root) {
                continue;
            }
            if !is_subvolume(&share_root) {
                bail!("{} is not a btrfs subvolume (ext4 volume?)", share_root.display());
            }
            let dir = volume.join(SNAPSHOT_DIR_NAME);
            std::fs::create_dir_all(&dir).with_context(|| format!("unable to create {}", dir.display()))?;
            let name = format!("{}-{stamp}", share_root.file_name().unwrap().to_string_lossy());
            let target = dir.join(name);
            let status = Command::new(&out.btrfs)
                .args(["subvolume", "snapshot", "-r"])
                .arg(&share_root)
                .arg(&target)
                .output()
                .context("unable to run btrfs")?;
            if !status.status.success() {
                bail!(
                    "btrfs snapshot of {} failed: {}",
                    share_root.display(),
                    String::from_utf8_lossy(&status.stderr).trim()
                );
            }
            info!("snapshot {} -> {}", share_root.display(), target.display());
            out.snaps.insert(share_root, Snap { path: target });
        }
        Ok(out)
    }

    /// Path of `live` inside its snapshot.
    pub fn map_path(&self, live: &Path) -> Result<PathBuf> {
        let (_, share_root, rest) = split_share(live).context("not a share path")?;
        let snap = self.snaps.get(&share_root).context("share was not snapshotted")?;
        Ok(snap.path.join(rest))
    }
}

impl Drop for ShareSnapshots {
    fn drop(&mut self) {
        for (share, snap) in std::mem::take(&mut self.snaps) {
            match Command::new(&self.btrfs).args(["subvolume", "delete"]).arg(&snap.path).output() {
                Ok(o) if o.status.success() => info!("snapshot of {} deleted", share.display()),
                Ok(o) => warn!("unable to delete snapshot {}: {}", snap.path.display(), String::from_utf8_lossy(&o.stderr).trim()),
                Err(err) => warn!("unable to delete snapshot {}: {err}", snap.path.display()),
            }
        }
    }
}

/// Remove snapshots left behind by a crash or power loss.
pub fn cleanup_stale() {
    if !is_root() {
        return;
    }
    let Some(btrfs) = btrfs_bin() else { return };
    let Ok(rd) = std::fs::read_dir("/") else { return };
    for vol in rd.flatten() {
        if !vol.file_name().to_string_lossy().starts_with("volume") {
            continue;
        }
        let dir = vol.path().join(SNAPSHOT_DIR_NAME);
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let p = e.path();
            if is_subvolume(&p) {
                warn!("removing stale snapshot {}", p.display());
                let _ = Command::new(&btrfs).args(["subvolume", "delete"]).arg(&p).output();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split() {
        let (v, s, r) = split_share(Path::new("/volume1/photo/2024/jan")).unwrap();
        assert_eq!(v, Path::new("/volume1"));
        assert_eq!(s, Path::new("/volume1/photo"));
        assert_eq!(r, Path::new("2024/jan"));
        let (_, s, r) = split_share(Path::new("/volume12/homes")).unwrap();
        assert_eq!(s, Path::new("/volume12/homes"));
        assert_eq!(r, Path::new(""));
        assert!(split_share(Path::new("/volume1")).is_none());
        assert!(split_share(Path::new("/home/x")).is_none());
    }
}
