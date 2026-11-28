//! Discover DSM shared folders (`/volumeN/<share>`).

use std::path::Path;

use agent_common::ipc::ShareInfo;

use crate::snapshot::is_subvolume;

/// System folders on a DSM volume that are not shared folders.
fn is_system(name: &str) -> bool {
    name.starts_with('@') || name.starts_with('.') || name.starts_with('#') || name == "lost+found" || name == "aquota.group" || name == "aquota.user"
}

pub fn list_shares() -> Vec<ShareInfo> {
    list_shares_in(Path::new("/"))
}

pub fn list_shares_in(root: &Path) -> Vec<ShareInfo> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(root) else { return out };
    let mut vols: Vec<_> = rd
        .flatten()
        .filter(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n.starts_with("volume") && n.len() > 6
        })
        .map(|e| e.path())
        .collect();
    vols.sort();
    for vol in vols {
        let Ok(entries) = std::fs::read_dir(&vol) else { continue };
        let mut shares: Vec<_> = entries
            .flatten()
            .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
            .filter(|e| !is_system(&e.file_name().to_string_lossy()))
            .collect();
        shares.sort_by_key(|e| e.file_name());
        for e in shares {
            let path = e.path();
            out.push(ShareInfo {
                name: e.file_name().to_string_lossy().into_owned(),
                readable: std::fs::read_dir(&path).is_ok(),
                btrfs: is_subvolume(&path),
                volume: vol.file_name().unwrap().to_string_lossy().into_owned(),
                path: path.to_string_lossy().into_owned(),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_shares() {
        let root = std::env::temp_dir().join(format!("pbs-shares-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["volume1/homes", "volume1/photo", "volume1/@appstore", "volume2/backup", "volumeUSB1/usbshare"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        let s = list_shares_in(&root);
        let names: Vec<_> = s.iter().map(|s| format!("{}/{}", s.volume, s.name)).collect();
        assert_eq!(names, vec!["volume1/homes", "volume1/photo", "volume2/backup", "volumeUSB1/usbshare"]);
        assert!(s[0].readable);
        let _ = std::fs::remove_dir_all(&root);
    }
}
