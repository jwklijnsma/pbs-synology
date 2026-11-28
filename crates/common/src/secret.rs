//! API token secret storage.
//!
//! DSM has no DPAPI equivalent for packages, so the secret is stored in a
//! separate file readable only by the package user (mode 0600). It is never
//! returned by the web API.

use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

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
    let path = paths::secret_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)
            .with_context(|| format!("unable to create {}", tmp.display()))?;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        f.write_all(secret.as_bytes())?;
        f.write_all(b"\n")?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, &path).with_context(|| format!("unable to replace {}", path.display()))?;
    Ok(())
}
