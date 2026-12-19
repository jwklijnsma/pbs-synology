//! API token secret storage.
//!
//! DSM has no DPAPI equivalent for packages, so the secret is stored in a
//! separate file readable only by the package user (mode 0600 on unix; on
//! Windows the file inherits the permissions of the user's profile folder).
//! It is never returned by the web API.

use std::io::Write;

use anyhow::{Context, Result, bail};

use crate::paths;

pub fn load() -> Result<String> {
    let path = paths::secret_path();
    let text = std::fs::read_to_string(&path).with_context(|| format!("unable to read {}", path.display()))?;
    let s = text.trim().to_string();
    if s.is_empty() {
        bail!("{} is empty", path.display());
    }
    Ok(s)
}

pub fn store(secret: &str) -> Result<()> {
    let secret = secret.trim();
    if secret.is_empty() {
        bail!("empty secret");
    }
    write_private(&paths::secret_path(), format!("{secret}\n").as_bytes())
}

/// Write `data` to `path` so that only the owner can read it, replacing any
/// existing file atomically.
pub fn write_private(path: &std::path::Path, data: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp).with_context(|| format!("unable to create {}", tmp.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        f.write_all(data)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path).with_context(|| format!("unable to replace {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn private_file_roundtrip() {
        let dir = std::env::temp_dir().join(format!("pbs-secret-test-{}", std::process::id()));
        let path = dir.join("x.secret");
        super::write_private(&path, b"abc").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"abc");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        super::write_private(&path, b"def").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"def");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
