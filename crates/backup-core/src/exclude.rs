//! Exclusion matching on full paths.
//!
//! Patterns are globs matched case-sensitively against the full path of each
//! entry (e.g. `/volume1/photo/2024/@eaDir`). `*` matches across `/`, so
//! `*.iso` excludes ISO files anywhere and `/volume1/video/*` excludes the
//! contents of one folder. A pattern ending in `/` only matches directories.

use anyhow::{Context, Result};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};

use agent_common::config::{BackupConfig, DEFAULT_EXCLUDES};

pub struct Excluder {
    any: GlobSet,
    dirs: GlobSet,
}

fn glob(pattern: &str) -> Result<globset::Glob> {
    GlobBuilder::new(pattern)
        .case_insensitive(false)
        .literal_separator(false)
        .backslash_escape(true)
        .build()
        .with_context(|| format!("invalid exclude pattern '{pattern}'"))
}

impl Excluder {
    pub fn new(cfg: &BackupConfig) -> Result<Self> {
        let mut any = GlobSetBuilder::new();
        let mut dirs = GlobSetBuilder::new();
        let mut add = |pattern: &str| -> Result<()> {
            let p = pattern.trim();
            if p.is_empty() {
                return Ok(());
            }
            // Bare names like "node_modules" match anywhere.
            let p = if p.starts_with('/') || p.starts_with('*') { p.to_string() } else { format!("**/{p}") };
            match p.strip_suffix('/') {
                Some(d) if !d.is_empty() => dirs.add(glob(d)?),
                _ => any.add(glob(&p)?),
            };
            Ok(())
        };
        if cfg.default_excludes {
            for p in DEFAULT_EXCLUDES {
                add(p)?;
            }
        }
        for p in &cfg.exclude {
            add(p)?;
        }
        Ok(Self { any: any.build()?, dirs: dirs.build()? })
    }

    pub fn is_excluded(&self, path: &str, is_dir: bool) -> bool {
        self.any.is_match(path) || (is_dir && self.dirs.is_match(path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_custom() {
        let cfg = BackupConfig {
            exclude: vec!["/volume1/video/*".into(), "*.iso".into(), "node_modules/".into()],
            ..Default::default()
        };
        let ex = Excluder::new(&cfg).unwrap();
        assert!(ex.is_excluded("/volume1/photo/2024/@eaDir", true));
        assert!(ex.is_excluded("/volume1/homes/#recycle", true));
        assert!(ex.is_excluded("/volume1/homes/jan/.DS_Store", false));
        assert!(ex.is_excluded("/volume1/video/film.mkv", false));
        assert!(ex.is_excluded("/volume1/data/win11.iso", false));
        assert!(!ex.is_excluded("/volume1/data/win11.ISO", false), "case-sensitive");
        assert!(ex.is_excluded("/volume1/src/app/node_modules", true));
        assert!(!ex.is_excluded("/volume1/src/app/node_modules", false));
        assert!(!ex.is_excluded("/volume1/homes/jan/Documents/report.docx", false));
        assert!(!ex.is_excluded("/volume1/video", true));
    }
}
