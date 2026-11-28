//! Walk a directory tree on the NAS and encode it as a pxar archive.
//!
//! Stores regular files, directories and (optionally) symbolic links with
//! their Unix permission bits, uid/gid and mtime. Device nodes, FIFOs and
//! sockets are skipped (none of them belong in a shared folder). Hard links
//! are stored as independent files; their content dedups at chunk level.
//! The walk never crosses into another file system (USB disks, mounted
//! remote folders inside a share).

use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use pxar::encoder::sync::{Encoder, StandardWriter};
use pxar::format::mode;
use pxar::{Metadata, MetadataBuilder};
use tracing::{debug, warn};

use agent_common::state::Progress;

use crate::catalog::CatalogWriter;
use crate::exclude::Excluder;

const READ_BUF: usize = 1024 * 1024;
const MAX_WARNINGS: usize = 200;

#[derive(Debug, Default, Clone)]
pub struct WalkStats {
    pub files: u64,
    pub dirs: u64,
    pub symlinks: u64,
    pub skipped: u64,
    pub errors: u64,
    pub bytes: u64,
}

/// How file metadata is recorded.
#[derive(Debug, Clone, Copy)]
pub struct EncodeOptions {
    pub preserve_owner: bool,
    pub symlinks: bool,
}

impl Default for EncodeOptions {
    fn default() -> Self {
        Self { preserve_owner: true, symlinks: true }
    }
}

pub struct WalkContext<'a> {
    pub excluder: &'a Excluder,
    pub cancel: &'a AtomicBool,
    pub progress: &'a Mutex<Progress>,
    pub catalog: CatalogWriter,
    pub stats: WalkStats,
    pub warnings: Vec<String>,
    pub options: EncodeOptions,
    root_dev: u64,
    buf: Vec<u8>,
    last_progress: Instant,
}

impl<'a> WalkContext<'a> {
    pub fn new(
        excluder: &'a Excluder,
        cancel: &'a AtomicBool,
        progress: &'a Mutex<Progress>,
        catalog: CatalogWriter,
        options: EncodeOptions,
    ) -> Self {
        Self {
            excluder,
            cancel,
            progress,
            catalog,
            stats: WalkStats::default(),
            warnings: Vec::new(),
            options,
            root_dev: 0,
            buf: vec![0u8; READ_BUF],
            last_progress: Instant::now(),
        }
    }

    fn warn(&mut self, msg: String) {
        warn!("{msg}");
        self.stats.errors += 1;
        if self.warnings.len() < MAX_WARNINGS {
            self.warnings.push(msg);
        }
    }

    fn check_cancel(&self) -> Result<()> {
        if self.cancel.load(Ordering::Relaxed) {
            bail!("backup cancelled");
        }
        Ok(())
    }

    fn report(&mut self, logical: &str, force: bool) {
        if force || self.last_progress.elapsed().as_millis() >= 250 {
            self.last_progress = Instant::now();
            let mut p = self.progress.lock().unwrap();
            p.current_path = logical.to_string();
            p.stats.files = self.stats.files;
            p.stats.dirs = self.stats.dirs;
            p.stats.skipped = self.stats.skipped;
            p.stats.errors = self.stats.errors;
        }
    }
}

fn mtime_of(md: &std::fs::Metadata) -> Duration {
    let secs = md.mtime().max(0) as u64;
    let nsec = md.mtime_nsec().clamp(0, 999_999_999) as u32;
    Duration::new(secs, nsec)
}

fn build_metadata(kind: u64, md: Option<&std::fs::Metadata>, opts: &EncodeOptions) -> Metadata {
    let default_perm = if kind == mode::IFDIR { 0o755 } else if kind == mode::IFLNK { 0o777 } else { 0o644 };
    match md {
        Some(md) => {
            let perm = if opts.preserve_owner { (md.mode() as u64) & 0o7777 } else { default_perm };
            let mut b = MetadataBuilder::new(kind | perm).mtime_unix(mtime_of(md));
            if opts.preserve_owner {
                b = b.owner(md.uid(), md.gid());
            }
            b.build()
        }
        None => MetadataBuilder::new(kind | default_perm).mtime(std::time::SystemTime::now()).build(),
    }
}

/// Encode `real_root` (possibly a btrfs snapshot path) into `out` as one pxar
/// archive. `logical_root` is the live path used for exclusions and progress.
/// Catalog entries are written below the current catalog directory.
pub fn encode_archive<W: Write>(out: W, real_root: &Path, logical_root: &str, ctx: &mut WalkContext) -> Result<()> {
    let root_md = std::fs::metadata(real_root).ok();
    ctx.root_dev = root_md.as_ref().map(|m| m.dev()).unwrap_or(0);
    let entries = read_dir_sorted(real_root).with_context(|| format!("unable to read {logical_root}"))?;

    let opts = ctx.options;
    let mut encoder = Encoder::from_std(out, &build_metadata(mode::IFDIR, root_md.as_ref(), &opts))?;
    encode_entries(&mut encoder, real_root, logical_root, entries, ctx)?;
    encoder.finish()?;
    encoder.close()?;
    ctx.report(logical_root, true);
    Ok(())
}

struct DirEntryInfo {
    name: OsString,
    md: std::fs::Metadata,
}

fn read_dir_sorted(dir: &Path) -> std::io::Result<Vec<DirEntryInfo>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        // DirEntry::metadata is lstat: symlinks are not followed.
        match entry.metadata() {
            Ok(md) => out.push(DirEntryInfo { name, md }),
            Err(err) => debug!("metadata of {:?} failed: {err}", name),
        }
    }
    // Deterministic order keeps archives similar between runs (better dedup).
    out.sort_by(|a, b| a.name.as_bytes().cmp(b.name.as_bytes()));
    Ok(out)
}

fn lossy(name: &OsStr) -> String {
    name.to_string_lossy().into_owned()
}

fn encode_entries<T: pxar::encoder::SeqWrite>(
    encoder: &mut Encoder<'_, T>,
    real_dir: &Path,
    logical_dir: &str,
    entries: Vec<DirEntryInfo>,
    ctx: &mut WalkContext,
) -> Result<()> {
    let opts = ctx.options;
    for DirEntryInfo { name, md } in entries {
        ctx.check_cancel()?;
        let logical = format!("{}/{}", logical_dir.trim_end_matches('/'), lossy(&name));
        let real = real_dir.join(&name);
        let ft = md.file_type();

        if ctx.excluder.is_excluded(&logical, ft.is_dir()) {
            debug!("excluded {logical}");
            ctx.stats.skipped += 1;
            continue;
        }

        if ft.is_symlink() {
            if !opts.symlinks {
                ctx.stats.skipped += 1;
                continue;
            }
            match std::fs::read_link(&real) {
                Ok(target) => {
                    encoder.add_symlink(&build_metadata(mode::IFLNK, Some(&md), &opts), &name, &target)?;
                    ctx.catalog.add_symlink(name.as_bytes());
                    ctx.stats.symlinks += 1;
                }
                Err(err) => ctx.warn(format!("unable to read symlink {logical}: {err}")),
            }
        } else if ft.is_dir() {
            if md.dev() != ctx.root_dev {
                debug!("not crossing file system boundary at {logical}");
                ctx.stats.skipped += 1;
                continue;
            }
            let children = match read_dir_sorted(&real) {
                Ok(c) => c,
                Err(err) => {
                    ctx.warn(format!("unable to read directory {logical}: {err}"));
                    continue;
                }
            };
            encoder.create_directory(&name, &build_metadata(mode::IFDIR, Some(&md), &opts))?;
            ctx.catalog.start_directory(name.as_bytes());
            ctx.stats.dirs += 1;
            encode_entries(encoder, &real, &logical, children, ctx)?;
            encoder.finish()?;
            ctx.catalog.end_directory()?;
        } else if ft.is_file() {
            encode_file(encoder, &real, &logical, &name, &md, ctx)?;
        } else {
            debug!("skipping special file {logical}");
            ctx.stats.skipped += 1;
        }
        ctx.report(&logical, false);
    }
    Ok(())
}

fn encode_file<T: pxar::encoder::SeqWrite>(
    encoder: &mut Encoder<'_, T>,
    real: &Path,
    logical: &str,
    name: &OsStr,
    md: &std::fs::Metadata,
    ctx: &mut WalkContext,
) -> Result<()> {
    let mut file = match std::fs::File::open(real) {
        Ok(f) => f,
        Err(err) => {
            ctx.warn(format!("unable to open {logical}: {err}"));
            return Ok(());
        }
    };
    let size = file.metadata().map(|m| m.len()).unwrap_or(md.len());
    let meta = build_metadata(mode::IFREG, Some(md), &ctx.options);

    let mut out = encoder.create_file(&meta, name, size)?;
    let mut remaining = size;
    let mut read_error = None;
    while remaining > 0 {
        if ctx.cancel.load(Ordering::Relaxed) {
            bail!("backup cancelled");
        }
        let want = remaining.min(ctx.buf.len() as u64) as usize;
        let n = match file.read(&mut ctx.buf[..want]) {
            Ok(0) => break,
            Ok(n) => n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => {
                read_error = Some(err);
                break;
            }
        };
        out.write_all(&ctx.buf[..n])?;
        remaining -= n as u64;
        ctx.stats.bytes += n as u64;
    }
    if remaining > 0 {
        // File shrank or failed mid-read: pad so the archive stays valid.
        let zeros = vec![0u8; READ_BUF.min(remaining as usize)];
        while remaining > 0 {
            let n = remaining.min(zeros.len() as u64) as usize;
            out.write_all(&zeros[..n])?;
            remaining -= n as u64;
        }
        match read_error {
            Some(err) => ctx.warn(format!("read error in {logical}: {err} (content incomplete)")),
            None => ctx.warn(format!("{logical} shrank while reading (content padded)")),
        }
    }
    drop(out);

    ctx.catalog.add_file(name.as_bytes(), size, md.mtime());
    ctx.stats.files += 1;
    Ok(())
}

/// Encoder output type used by the job (pxar over a chunking writer).
pub type ArchiveWriter<'a, W> = StandardWriter<&'a mut W>;

#[cfg(test)]
mod tests {
    use super::*;
    use agent_common::config::BackupConfig;
    use pbs_client::chunker::ChunkingWriter;
    use std::io::Read;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn encode_and_decode_tree() {
        let root = std::env::temp_dir().join(format!("pbs-agent-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("sub/deeper")).unwrap();
        std::fs::create_dir_all(root.join("sub/@eaDir/thumb")).unwrap();
        std::fs::write(root.join("sub/@eaDir/thumb/x.jpg"), b"thumb").unwrap();
        std::fs::write(root.join("a.txt"), b"hello").unwrap();
        std::fs::set_permissions(root.join("a.txt"), std::fs::Permissions::from_mode(0o640)).unwrap();
        std::fs::write(root.join("sub/b.bin"), vec![42u8; 3 * 1024 * 1024 + 17]).unwrap();
        std::fs::write(root.join("sub/deeper/c.txt"), b"").unwrap();
        std::fs::write(root.join("skip.tmp"), b"excluded").unwrap();
        std::os::unix::fs::symlink("a.txt", root.join("link")).unwrap();

        let excluder = Excluder::new(&BackupConfig::default()).unwrap();
        let cancel = AtomicBool::new(false);
        let progress = Mutex::new(Progress::default());
        let mut catalog = CatalogWriter::new();
        catalog.start_directory(b"test.pxar.didx");
        let mut ctx = WalkContext::new(&excluder, &cancel, &progress, catalog, EncodeOptions::default());

        let mut chunks: Vec<Vec<u8>> = Vec::new();
        {
            let mut writer = ChunkingWriter::new(64 * 1024, |c| {
                chunks.push(c);
                Ok(())
            });
            let logical = root.to_string_lossy().into_owned();
            encode_archive(&mut writer, &root, &logical, &mut ctx).unwrap();
            writer.finish().unwrap();
        }
        assert_eq!(ctx.stats.files, 3);
        assert_eq!(ctx.stats.dirs, 2);
        assert_eq!(ctx.stats.symlinks, 1);
        assert_eq!(ctx.stats.skipped, 2, "@eaDir and skip.tmp");
        assert_eq!(ctx.stats.errors, 0);
        ctx.catalog.end_directory().unwrap();
        assert!(ctx.catalog.finish().unwrap().len() > 16);

        let data = chunks.concat();
        let mut dec = pxar::decoder::Decoder::from_std(pxar::PxarVariant::Unified(&data[..])).unwrap();
        let mut seen = Vec::new();
        while let Some(entry) = dec.next() {
            let entry = entry.unwrap();
            let path = entry.path().to_string_lossy().into_owned();
            match entry.kind() {
                pxar::EntryKind::File { size, .. } => {
                    let mut content = Vec::new();
                    dec.contents().unwrap().unwrap().read_to_end(&mut content).unwrap();
                    assert_eq!(content.len() as u64, *size);
                    if path.ends_with("b.bin") {
                        assert!(content.iter().all(|&b| b == 42));
                    }
                    if path.ends_with("a.txt") {
                        assert_eq!(content, b"hello");
                        assert_eq!(entry.metadata().stat.mode & 0o7777, 0o640);
                    }
                }
                pxar::EntryKind::Symlink(link) => {
                    assert_eq!(link.as_os_str(), "a.txt");
                }
                _ => {}
            }
            seen.push(path);
        }
        assert!(seen.iter().any(|p| p.ends_with("/a.txt")), "{seen:?}");
        assert!(seen.iter().any(|p| p.ends_with("/link")), "{seen:?}");
        assert!(seen.iter().any(|p| p.ends_with("sub/deeper/c.txt")), "{seen:?}");
        assert!(!seen.iter().any(|p| p.contains("skip.tmp")), "{seen:?}");
        assert!(!seen.iter().any(|p| p.contains("@eaDir")), "{seen:?}");
        let _ = std::fs::remove_dir_all(&root);
    }
}
