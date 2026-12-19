//! One complete backup run.
//!
//! Runs on a dedicated OS thread and drives its own tokio runtime for the
//! uploads:
//!
//! ```text
//!  [blocking walker thread]                [async upload task]
//!  files -> pxar encoder -> chunker ==mpsc==> digest/known? -> compress -> POST chunk
//!                                                        \-> PUT append (in order)
//! ```

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, bail};
use chrono::{TimeZone, Utc};
use tracing::{info, warn};

use agent_common::config::Config;
use agent_common::state::{Progress, RunStats};
use pbs_client::backup::{ARCHIVE_CHUNK_SIZE, CATALOG_CHUNK_SIZE};
use pbs_client::chunker::ChunkingWriter;
use pbs_client::crypt::CryptConfig;
use pbs_client::manifest::CATALOG_NAME;
use pbs_client::{BackupSession, Manifest, PbsClient, ServerParams, UploadStats};

use crate::catalog::CatalogWriter;
use crate::encode::{EncodeOptions, WalkContext, WalkStats, encode_archive};
use crate::exclude::Excluder;
use crate::snapshot::ShareSnapshots;

pub const BACKUP_TYPE: &str = "host";

/// Result of a successful run.
#[derive(Debug, Clone)]
pub struct JobOutcome {
    pub snapshot: String,
    pub stats: RunStats,
    pub warnings: Vec<String>,
    pub used_snapshot: bool,
    /// The backup was encrypted on this machine.
    pub encrypted: bool,
}

struct SourcePlan {
    archive: String,
    live: PathBuf,
    real: PathBuf,
}

fn set_phase(progress: &Mutex<Progress>, phase: &str) {
    info!("{phase}");
    progress.lock().unwrap().phase = phase.to_string();
}

/// Normalise a configured source path: no trailing separators (except a bare root).
fn source_path(path: &str) -> PathBuf {
    let p = path.trim();
    let trimmed = if cfg!(windows) { p.trim_end_matches(['/', '\\']) } else { p.trim_end_matches('/') };
    if trimmed.is_empty() {
        return PathBuf::from(if cfg!(windows) { "\\" } else { "/" });
    }
    if cfg!(windows) && trimmed.len() == 2 && trimmed.ends_with(':') {
        return PathBuf::from(format!("{trimmed}\\"));
    }
    PathBuf::from(trimmed)
}

/// Run a backup with the given configuration. Blocking; call from a dedicated thread.
pub fn run_backup(cfg: &Config, progress: Arc<Mutex<Progress>>, cancel: Arc<AtomicBool>) -> Result<JobOutcome> {
    cfg.validate()?;
    let secret = cfg.server.secret()?;
    let crypt = crate::keystore::load_crypt(&cfg.encryption)?;
    let client = PbsClient::new(ServerParams::from_config(&cfg.server, secret)?)?;
    let excluder = Arc::new(Excluder::new(&cfg.backup)?);
    let mut warnings = Vec::new();

    {
        let mut p = progress.lock().unwrap();
        *p = Progress { started: Some(Utc::now()), ..Default::default() };
    }

    // Resolve sources.
    let mut live_paths = Vec::new();
    let mut plans = Vec::new();
    for src in &cfg.backup.sources {
        let live = source_path(&src.path);
        if std::fs::read_dir(&live).is_err() {
            let msg = if live.is_dir() {
                if cfg!(target_os = "linux") {
                    format!(
                        "source {} is not readable - on DSM grant the PBSAgent user Read access (Control Panel > Shared Folder > Edit > Permissions > System internal user), elsewhere check the folder permissions - skipped",
                        src.path
                    )
                } else {
                    format!("source {} is not readable - check the folder permissions - skipped", src.path)
                }
            } else {
                format!("source {} does not exist or is not a folder - skipped", src.path)
            };
            warn!("{msg}");
            warnings.push(msg);
            continue;
        }
        live_paths.push(live.clone());
        plans.push(SourcePlan { archive: src.effective_archive(), real: live.clone(), live });
    }
    if plans.is_empty() {
        bail!("none of the configured source folders can be read: {}", warnings.join("; "));
    }

    // btrfs snapshots (fall back to live files).
    let mut snapshot = None;
    if cfg.backup.use_snapshot {
        set_phase(&progress, "Creating btrfs snapshots");
        match ShareSnapshots::create(&live_paths) {
            Ok(snap) => {
                for plan in &mut plans {
                    plan.real = snap.map_path(&plan.live)?;
                }
                snapshot = Some(snap);
            }
            Err(err) => {
                // Expected when running as the package user: info, not a warning.
                info!("snapshot not used, backing up live files: {err:#}");
            }
        }
    }
    let used_snapshot = snapshot.is_some();

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .thread_name("pbs-upload")
        .enable_all()
        .build()?;

    let backup_id = cfg.backup.effective_backup_id();
    let encrypted = crypt.is_some();
    let options = EncodeOptions { preserve_owner: cfg.backup.preserve_owner, symlinks: cfg.backup.symlinks };
    let result = rt.block_on(upload_all(
        &client,
        &backup_id,
        crypt,
        plans,
        cfg.backup.upload_concurrency,
        options,
        excluder,
        progress.clone(),
        cancel.clone(),
    ));
    drop(snapshot); // deletes the btrfs snapshots

    // No pruning here by design: agents never delete snapshots. Retention is a
    // PBS prune job on the datastore, so the token only needs DatastoreBackup.
    let (backup_time, upload, walk, walk_warnings) = result?;
    warnings.extend(walk_warnings);

    let time = Utc.timestamp_opt(backup_time, 0).single().unwrap_or_else(Utc::now);
    let stats = RunStats {
        files: walk.files,
        dirs: walk.dirs,
        skipped: walk.skipped,
        errors: walk.errors,
        total_bytes: upload.total_bytes,
        new_bytes: upload.new_bytes,
        uploaded_bytes: upload.uploaded_bytes,
        reused_bytes: upload.reused_bytes,
    };
    Ok(JobOutcome {
        snapshot: format!("{BACKUP_TYPE}/{backup_id}/{}", time.format("%Y-%m-%dT%H:%M:%SZ")),
        stats,
        warnings,
        used_snapshot,
        encrypted,
    })
}

type UploadAllResult = (i64, UploadStats, WalkStats, Vec<String>);

async fn upload_all(
    client: &PbsClient,
    backup_id: &str,
    crypt: Option<Arc<CryptConfig>>,
    plans: Vec<SourcePlan>,
    concurrency: usize,
    options: EncodeOptions,
    excluder: Arc<Excluder>,
    progress: Arc<Mutex<Progress>>,
    cancel: Arc<AtomicBool>,
) -> Result<UploadAllResult> {
    set_phase(&progress, "Connecting to backup server");
    let backup_time = Utc::now().timestamp();
    let mut session = BackupSession::start(client, BACKUP_TYPE, backup_id, backup_time, crypt).await?;
    let previous = session.previous_manifest().await.unwrap_or(None);
    if let Some(prev) = &previous {
        info!("previous snapshot from {} found - incremental upload", prev.backup_time);
    }

    let mut manifest = Manifest::new(BACKUP_TYPE, backup_id, backup_time);
    let mut catalog = CatalogWriter::new();
    let mut total = UploadStats::default();
    let mut walk_total = WalkStats::default();
    let mut warnings = Vec::new();

    for plan in plans {
        if cancel.load(Ordering::Relaxed) {
            bail!("backup cancelled");
        }
        let name = format!("{}.pxar.didx", plan.archive);
        if let Some(prev) = &previous {
            match session.register_previous_index(&name, prev).await {
                Ok(n) if n > 0 => info!("{name}: {n} chunks known from previous snapshot"),
                Ok(_) => {}
                Err(err) => warn!("{name}: unable to use previous index: {err:#}"),
            }
        }

        // Exclude patterns and progress use `/` separators on every system.
        let logical = plan.live.to_string_lossy().replace('\\', "/");
        set_phase(&progress, &format!("Backing up {}", plan.live.display()));
        progress.lock().unwrap().current_archive = name.clone();

        let mut upload = session.create_archive(&name, concurrency).await?;
        let (tx, mut rx) = tokio::sync::mpsc::channel::<Vec<u8>>(4);

        catalog.start_directory(name.as_bytes());
        let encoder = {
            let excluder = excluder.clone();
            let cancel = cancel.clone();
            let progress = progress.clone();
            let real = plan.real.clone();
            let logical = logical.clone();
            let catalog = std::mem::take(&mut catalog);
            tokio::task::spawn_blocking(move || {
                let mut ctx = WalkContext::new(&excluder, &cancel, &progress, catalog, options);
                let mut writer = ChunkingWriter::new(ARCHIVE_CHUNK_SIZE, |chunk| {
                    tx.blocking_send(chunk).map_err(|_| std::io::Error::other("upload stopped"))
                });
                let res = encode_archive(&mut writer, &real, &logical, &mut ctx)
                    .and_then(|_| writer.finish().map(|_| ()).context("flushing last chunk"));
                (res, ctx.catalog, ctx.stats, ctx.warnings)
            })
        };

        let base = total.clone();
        let upload_result: Result<()> = async {
            while let Some(chunk) = rx.recv().await {
                upload.add_chunk(chunk).await?;
                let mut cur = base.clone();
                cur.add(&upload.stats);
                let mut p = progress.lock().unwrap();
                p.stats.total_bytes = cur.total_bytes;
                p.stats.new_bytes = cur.new_bytes;
                p.stats.uploaded_bytes = cur.uploaded_bytes;
                p.stats.reused_bytes = cur.reused_bytes;
            }
            Ok(())
        }
        .await;
        drop(rx); // unblocks the encoder if the upload failed

        let (enc_res, cat, stats, warns) = encoder.await.context("encoder thread panicked")?;
        upload_result?;
        enc_res.with_context(|| format!("encoding {} failed", plan.live.display()))?;
        catalog = cat;
        catalog.end_directory()?;

        let result = upload.close().await?;
        info!(
            "{name}: {} files, {} in stream, {} new, {} uploaded",
            stats.files,
            agent_common::util::format_bytes(result.size),
            agent_common::util::format_bytes(result.stats.new_bytes),
            agent_common::util::format_bytes(result.stats.uploaded_bytes),
        );
        manifest.add_file_mode(&result.name, result.size, result.csum, result.encrypted);
        total.add(&result.stats);
        walk_total.files += stats.files;
        walk_total.dirs += stats.dirs;
        walk_total.skipped += stats.skipped;
        walk_total.errors += stats.errors;
        walk_total.bytes += stats.bytes;
        warnings.extend(warns);
    }

    // Catalog (for browsing/restoring single files in the PBS web UI).
    set_phase(&progress, "Uploading catalog");
    let data = catalog.finish()?;
    if let Some(prev) = &previous {
        let _ = session.register_previous_index(CATALOG_NAME, prev).await;
    }
    let mut chunks = Vec::new();
    {
        let mut w = ChunkingWriter::new(CATALOG_CHUNK_SIZE, |c| {
            chunks.push(c);
            Ok(())
        });
        std::io::Write::write_all(&mut w, &data)?;
        w.finish()?;
    }
    let mut cat_upload = session.create_archive(CATALOG_NAME, concurrency).await?;
    for c in chunks {
        cat_upload.add_chunk(c).await?;
    }
    let cat = cat_upload.close().await?;
    manifest.add_file_mode(&cat.name, cat.size, cat.csum, cat.encrypted);

    if cancel.load(Ordering::Relaxed) {
        bail!("backup cancelled");
    }
    set_phase(&progress, "Finishing snapshot");
    session.finish(&manifest).await?;
    Ok((backup_time, total, walk_total, warnings))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_paths_are_trimmed() {
        assert_eq!(source_path(" /volume1/homes/ "), PathBuf::from("/volume1/homes"));
        assert_eq!(source_path("/"), PathBuf::from("/"));
    }
}
