//! `pbs-backup`: back up folders from macOS, Windows, Linux and Android to a
//! Proxmox Backup Server, with optional client-side encryption.
//!
//! ```text
//! pbs-backup init ...          write the configuration (server, folders, schedule, encryption)
//! pbs-backup config            show the configuration and where it lives
//! pbs-backup test              test the connection to the server
//! pbs-backup backup            run one backup now
//! pbs-backup run               stay in the foreground and back up on the configured schedule
//! pbs-backup snapshots         list the snapshots of this machine on the server
//! pbs-backup fingerprint HOST [PORT]   show the certificate fingerprint of a server
//! pbs-backup set-secret        store the API token secret
//! pbs-backup key ...           manage the encryption key (status, create, export, import, passwd)
//! ```

mod args;
mod schedule_arg;

use std::io::{BufRead, IsTerminal};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use chrono::{Local, Utc};

use agent_common::config::{Config, Source};
use agent_common::paths;
use agent_common::schedule::{self, Due};
use agent_common::state::{AgentState, Outcome, Progress, RunRecord, RunStats, Trigger};
use agent_common::util::format_bytes;

use crate::args::Args;

const NAME: &str = "PBS Backup Client";

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let cmd = argv.first().map(String::as_str).unwrap_or("");
    let rest = if argv.is_empty() { &[][..] } else { &argv[1..] };
    let result = match cmd {
        "init" => init(rest),
        "config" => show_config(),
        "test" => test(),
        "backup" => backup(),
        "run" => run_scheduler(),
        "snapshots" => snapshots(),
        "fingerprint" => fingerprint(rest),
        "set-secret" => set_secret(rest),
        "key" => load_config().and_then(|cfg| backup_core::keycli::run(rest, &cfg.encryption)),
        "version" | "--version" | "-V" => {
            println!("{NAME} {} ({}-{})", agent_common::VERSION, std::env::consts::OS, std::env::consts::ARCH);
            Ok(())
        }
        "" | "help" | "--help" | "-h" => {
            print_help();
            Ok(())
        }
        other => {
            print_help();
            Err(anyhow::anyhow!("unknown command '{other}'"))
        }
    };
    if let Err(err) = result {
        eprintln!("error: {err:#}");
        std::process::exit(1);
    }
}

fn print_help() {
    println!(
        "{NAME} {version} ({os}-{arch})\n\n\
         USAGE: pbs-backup <command>\n\n\
         COMMANDS:\n  \
         init [options]           Write the configuration (see below)\n  \
         config                   Show the configuration\n  \
         test                     Test the connection to the server\n  \
         backup                   Run one backup now\n  \
         run                      Keep running and back up on the configured schedule\n  \
         snapshots                List the snapshots of this machine\n  \
         fingerprint HOST [PORT]  Show the server certificate fingerprint\n  \
         set-secret               Store the API token secret (prompt, or first line of stdin)\n  \
         key status|create|export|import|passwd   Manage the encryption key\n  \
         version\n\n\
         INIT OPTIONS:\n  \
         --host HOST  --port 8007  --datastore NAME  --namespace NS  --auth-id 'user@pbs!token'\n  \
         --fingerprint AA:BB:..   or  --pin-fingerprint  (fetch and pin the server certificate)\n  \
         --source PATH[=archive]  (repeatable)   --exclude GLOB (repeatable)   --backup-id ID\n  \
         --schedule daily@02:00 | weekly@03:30:mon,thu | every@6 | off\n  \
         --encrypt | --no-encrypt   --secret-stdin\n\n\
         The API token secret can also be given in PBS_PASSWORD. A passphrase-protected key\n\
         file needs PBS_ENCRYPTION_PASSWORD at backup time.\n\n\
         Data directory: {dir}",
        version = agent_common::VERSION,
        os = std::env::consts::OS,
        arch = std::env::consts::ARCH,
        dir = paths::data_dir().display()
    );
}

fn load_config() -> Result<Config> {
    Config::load(&paths::config_path())
}

fn runtime() -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_current_thread().enable_all().build()?)
}

fn init_logging(console: bool) -> Option<tracing_appender::non_blocking::WorkerGuard> {
    use tracing_subscriber::fmt::time::ChronoLocal;
    use tracing_subscriber::prelude::*;
    use tracing_subscriber::{EnvFilter, fmt};

    let filter = EnvFilter::try_from_env("PBS_AGENT_LOG").unwrap_or_else(|_| EnvFilter::new("info,h2=warn,hyper=warn,rustls=warn"));
    let timer = ChronoLocal::new("%Y-%m-%d %H:%M:%S".to_string());
    let _ = std::fs::create_dir_all(paths::logs_dir());
    let file = tracing_appender::rolling::RollingFileAppender::builder()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix(paths::LOG_FILE_PREFIX)
        .filename_suffix(paths::LOG_FILE_SUFFIX)
        .max_log_files(14)
        .build(paths::logs_dir());
    let (file_layer, guard) = match file {
        Ok(appender) => {
            let (nb, guard) = tracing_appender::non_blocking(appender);
            (Some(fmt::layer().with_writer(nb).with_ansi(false).with_target(false).with_timer(timer.clone())), Some(guard))
        }
        Err(_) => (None, None),
    };
    let console_layer = console.then(|| fmt::layer().with_writer(std::io::stderr).with_target(false).with_timer(timer));
    let _ = tracing_subscriber::registry().with(filter).with(file_layer).with(console_layer).try_init();
    guard
}

/// A flag that turns true on Ctrl-C (or SIGTERM / console close where available).
fn cancel_on_signal() -> Arc<AtomicBool> {
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    if let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() {
        std::thread::spawn(move || {
            rt.block_on(async {
                #[cfg(unix)]
                {
                    if let Ok(mut term) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
                        tokio::select! {
                            _ = tokio::signal::ctrl_c() => {}
                            _ = term.recv() => {}
                        }
                        return;
                    }
                }
                let _ = tokio::signal::ctrl_c().await;
            });
            eprintln!("stopping...");
            flag.store(true, Ordering::Relaxed);
        });
    }
    cancel
}

// ---------------------------------------------------------------------------
// init / config
// ---------------------------------------------------------------------------

fn read_secret_line(prompt: &str) -> Result<String> {
    if std::io::stdin().is_terminal() {
        Ok(rpassword::prompt_password(prompt)?)
    } else {
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line)?;
        Ok(line.trim_end_matches(['\r', '\n']).to_string())
    }
}

fn init(argv: &[String]) -> Result<()> {
    let mut a = Args::new(argv);
    let mut cfg = load_config()?;

    if let Some(v) = a.value("--host")? {
        cfg.server.host = v;
    }
    if let Some(v) = a.value("--port")? {
        cfg.server.port = v.parse().context("--port must be a number")?;
    }
    if let Some(v) = a.value("--datastore")? {
        cfg.server.datastore = v;
    }
    if let Some(v) = a.value("--namespace")? {
        cfg.server.namespace = v;
    }
    if let Some(v) = a.value("--auth-id")? {
        cfg.server.auth_id = v;
    }
    if let Some(v) = a.value("--fingerprint")? {
        cfg.server.fingerprint = v;
    }
    if let Some(v) = a.value("--backup-id")? {
        cfg.backup.backup_id = v;
    }
    let sources = a.values("--source")?;
    if !sources.is_empty() {
        cfg.backup.sources = sources
            .iter()
            .map(|s| match s.split_once('=') {
                Some((p, name)) => Source { path: p.to_string(), archive: name.to_string() },
                None => Source { path: s.clone(), archive: String::new() },
            })
            .collect();
    }
    let excludes = a.values("--exclude")?;
    if !excludes.is_empty() {
        cfg.backup.exclude = excludes;
    }
    if let Some(v) = a.value("--schedule")? {
        cfg.schedule = schedule_arg::parse(&v)?;
    }
    let pin = a.flag("--pin-fingerprint");
    let encrypt = a.flag("--encrypt");
    let no_encrypt = a.flag("--no-encrypt");
    let secret_stdin = a.flag("--secret-stdin");
    a.rest()?;

    cfg.server.normalize();
    // Snapshots are a Linux/DSM feature; elsewhere the setting would only confuse.
    cfg.backup.use_snapshot = false;

    if pin {
        if cfg.server.host.is_empty() {
            bail!("--pin-fingerprint needs --host");
        }
        let (fp, subject) = runtime()?.block_on(pbs_client::fetch_fingerprint(&cfg.server.host, cfg.server.port))?;
        println!("Server certificate: {subject}\nSHA-256 fingerprint: {fp}\nCompare it with the fingerprint on the PBS dashboard; it is pinned now.");
        cfg.server.fingerprint = fp;
    }

    let secret = if secret_stdin {
        Some(read_secret_line("")?)
    } else if let Ok(s) = std::env::var("PBS_PASSWORD") {
        Some(s)
    } else if !cfg.server.has_secret() && std::io::stdin().is_terminal() {
        Some(read_secret_line("API token secret: ")?)
    } else {
        None
    };
    if let Some(s) = secret.filter(|s| !s.trim().is_empty()) {
        agent_common::secret::store(&s)?;
    }

    if encrypt && no_encrypt {
        bail!("choose either --encrypt or --no-encrypt");
    }
    if encrypt {
        cfg.encryption.enabled = true;
        if !cfg.encryption.keyfile_path().exists() {
            backup_core::keystore::create_key(&cfg.encryption, None, false, false)?;
            println!("Created a new encryption key. Keep a copy: pbs-backup key export my-key.json");
        }
    }
    if no_encrypt {
        cfg.encryption.enabled = false;
    }

    cfg.save(&paths::config_path())?;
    println!("Saved {}", paths::config_path().display());
    show_summary(&cfg);
    println!("\nNext: `pbs-backup test`, then `pbs-backup backup`.");
    Ok(())
}

fn show_summary(cfg: &Config) {
    let s = &cfg.server;
    println!(
        "Server:      {}:{}, datastore '{}'{}, token {}",
        if s.host.is_empty() { "(no host)" } else { &s.host },
        s.port,
        s.datastore,
        if s.namespace.is_empty() { String::new() } else { format!(" namespace '{}'", s.namespace) },
        if s.auth_id.is_empty() { "(none)" } else { &s.auth_id }
    );
    println!("Certificate: {}", if s.fingerprint.is_empty() { "system trust store".to_string() } else { format!("pinned {}", s.fingerprint) });
    println!("Secret:      {}", if s.has_secret() { "stored" } else { "NOT SET (pbs-backup set-secret)" });
    println!("Backup id:   host/{}", cfg.backup.effective_backup_id());
    if cfg.backup.sources.is_empty() {
        println!("Folders:     none (pbs-backup init --source /path/to/folder)");
    }
    for src in &cfg.backup.sources {
        println!("Folder:      {}  ->  {}.pxar", src.path, src.effective_archive());
    }
    println!("Schedule:    {} (used by `pbs-backup run`)", schedule::describe(&cfg.schedule));
    let key = backup_core::keystore::status(&cfg.encryption);
    println!(
        "Encryption:  {}{}",
        if cfg.encryption.enabled { "ON" } else { "off" },
        if key.exists { format!(", key {}", key.fingerprint) } else { String::new() }
    );
}

fn show_config() -> Result<()> {
    let cfg = load_config()?;
    println!("Config file: {}", paths::config_path().display());
    println!("Data dir:    {}\n", paths::data_dir().display());
    show_summary(&cfg);
    Ok(())
}

fn set_secret(argv: &[String]) -> Result<()> {
    Args::new(argv).rest()?;
    let secret = std::env::var("PBS_PASSWORD").ok().filter(|s| !s.is_empty()).map(Ok).unwrap_or_else(|| read_secret_line("API token secret: "))?;
    agent_common::secret::store(&secret)?;
    println!("Secret stored in {}.", paths::secret_path().display());
    Ok(())
}

fn fingerprint(argv: &[String]) -> Result<()> {
    let host = argv.first().context("usage: fingerprint HOST [PORT]")?;
    let port: u16 = argv.get(1).map(|p| p.parse()).transpose()?.unwrap_or(8007);
    let (fp, subject) = runtime()?.block_on(pbs_client::fetch_fingerprint(&agent_common::config::normalize_host(host), port))?;
    println!("{subject}\n{fp}");
    Ok(())
}

// ---------------------------------------------------------------------------
// test / snapshots
// ---------------------------------------------------------------------------

fn client(cfg: &Config) -> Result<pbs_client::PbsClient> {
    if cfg.server.host.is_empty() {
        bail!("no server configured: run `pbs-backup init --host ... --datastore ... --auth-id ...`");
    }
    let secret = cfg.server.secret()?;
    pbs_client::PbsClient::new(pbs_client::ServerParams::from_config(&cfg.server, secret)?)
}

fn test() -> Result<()> {
    let cfg = load_config()?;
    let client = client(&cfg)?;
    runtime()?.block_on(async {
        let version = client.version().await?;
        println!("Connected: Proxmox Backup Server {version}");
        let stores = client.list_datastores().await?;
        println!("Datastores visible to this token: {}", if stores.is_empty() { "(none)".into() } else { stores.join(", ") });
        if !cfg.server.datastore.is_empty() {
            if stores.iter().any(|s| s == &cfg.server.datastore) {
                let id = cfg.backup.effective_backup_id();
                let snaps = client.list_snapshots(backup_core::BACKUP_TYPE, &id).await.unwrap_or_default();
                println!("Datastore '{}' OK - {} snapshot(s) for host/{id}", cfg.server.datastore, snaps.len());
            } else {
                println!("WARNING: datastore '{}' is not visible to this token", cfg.server.datastore);
            }
        }
        anyhow::Ok(())
    })?;
    let key = backup_core::keystore::status(&cfg.encryption);
    if cfg.encryption.enabled {
        match backup_core::keystore::load_crypt(&cfg.encryption) {
            Ok(_) => println!("Encryption: key {} loaded", key.fingerprint),
            Err(err) => bail!("encryption is on but the key can not be used: {err:#}"),
        }
    }
    Ok(())
}

fn snapshots() -> Result<()> {
    let cfg = load_config()?;
    let client = client(&cfg)?;
    let id = cfg.backup.effective_backup_id();
    let list = runtime()?.block_on(client.list_snapshots(backup_core::BACKUP_TYPE, &id))?;
    if list.is_empty() {
        println!("No snapshots for host/{id} yet.");
    }
    for s in list {
        let when = chrono::DateTime::from_timestamp(s.backup_time, 0).map(|t| t.with_timezone(&Local).format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default();
        println!("{when}  {:>10}  {}", s.size.map(format_bytes).unwrap_or_else(|| "-".into()), if s.protected { "protected" } else { "" });
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// backup / run
// ---------------------------------------------------------------------------

fn backup() -> Result<()> {
    let _guard = init_logging(true);
    let cfg = load_config()?;
    let cancel = cancel_on_signal();
    let outcome = run_with_progress(&cfg, cancel)?;
    println!("\nSnapshot:  {}", outcome.snapshot);
    println!(
        "Files:     {} ({} dirs, {} skipped, {} errors)",
        outcome.stats.files, outcome.stats.dirs, outcome.stats.skipped, outcome.stats.errors
    );
    println!("Size:      {}", format_bytes(outcome.stats.total_bytes));
    println!(
        "New data:  {} ({} after compression{})",
        format_bytes(outcome.stats.new_bytes),
        format_bytes(outcome.stats.uploaded_bytes),
        if outcome.encrypted { ", encrypted" } else { "" }
    );
    println!("Reused:    {}", format_bytes(outcome.stats.reused_bytes));
    println!("Encrypted: {}", if outcome.encrypted { "yes (client-side, AES-256-GCM)" } else { "no" });
    for w in outcome.warnings.iter().take(20) {
        println!("warning:   {w}");
    }
    Ok(())
}

fn run_with_progress(cfg: &Config, cancel: Arc<AtomicBool>) -> Result<backup_core::JobOutcome> {
    let progress = Arc::new(Mutex::new(Progress::default()));
    let done = Arc::new(AtomicBool::new(false));
    let reporter = {
        let (p, d) = (progress.clone(), done.clone());
        std::thread::spawn(move || {
            let mut waited = 0;
            while !d.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(250));
                waited += 250;
                if waited < 5000 {
                    continue;
                }
                waited = 0;
                let p = p.lock().unwrap();
                if p.stats.total_bytes > 0 {
                    eprintln!(
                        "  {} files | {} processed | {} uploaded | {}",
                        p.stats.files,
                        format_bytes(p.stats.total_bytes),
                        format_bytes(p.stats.uploaded_bytes),
                        p.current_path
                    );
                }
            }
        })
    };
    let result = backup_core::run_backup(cfg, progress, cancel);
    done.store(true, Ordering::Relaxed);
    let _ = reporter.join();
    result
}

/// Foreground scheduler: wakes every 30 seconds and runs a backup when one is due.
fn run_scheduler() -> Result<()> {
    let _guard = init_logging(true);
    let cancel = cancel_on_signal();
    tracing::info!("{NAME} {} started, data dir {}", agent_common::VERSION, paths::data_dir().display());
    let started = std::time::Instant::now();
    while !cancel.load(Ordering::Relaxed) {
        // Re-read both files each round: `init` and other runs may change them.
        let cfg = load_config()?;
        let mut state = AgentState::load(&paths::state_path());
        let now = Local::now();
        let handled = state.last_handled_slot.map(|t| t.with_timezone(&Local));
        let last_start = state.last_run().map(|r| r.started.with_timezone(&Local));
        match schedule::due(&cfg.schedule, now, handled, last_start) {
            Due::No => {}
            Due::Skip { slot } => {
                tracing::info!("schedule slot {slot} skipped (missed or first start)");
                state.last_handled_slot = Some(slot.with_timezone(&Utc));
                let _ = state.save(&paths::state_path());
            }
            Due::Run { slot, catch_up } => {
                if catch_up && started.elapsed() < Duration::from_secs(120) {
                    // let the network come up after boot/login
                } else if let Err(err) = cfg.validate() {
                    tracing::warn!("scheduled backup not started: {err:#}");
                    if let Some(slot) = slot {
                        state.last_handled_slot = Some(slot.with_timezone(&Utc));
                        let _ = state.save(&paths::state_path());
                    }
                } else {
                    let trigger = if catch_up { Trigger::CatchUp } else { Trigger::Scheduled };
                    if let Some(slot) = slot {
                        state.last_handled_slot = Some(slot.with_timezone(&Utc));
                    }
                    let record = run_recorded(&cfg, trigger, cancel.clone());
                    state.push(record);
                    let _ = state.save(&paths::state_path());
                }
            }
        }
        for _ in 0..30 {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    }
    tracing::info!("stopped");
    Ok(())
}

fn run_recorded(cfg: &Config, trigger: Trigger, cancel: Arc<AtomicBool>) -> RunRecord {
    let started = Utc::now();
    tracing::info!("backup started ({trigger:?})");
    let progress = Arc::new(Mutex::new(Progress::default()));
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| backup_core::run_backup(cfg, progress.clone(), cancel.clone())));
    let finished = Utc::now();
    match result {
        Ok(Ok(o)) => {
            let (outcome, message) = if o.warnings.is_empty() {
                (Outcome::Success, format!("Backup completed{}", if o.encrypted { ", encrypted" } else { "" }))
            } else {
                (Outcome::Warning, format!("Completed with {} warning(s): {}", o.warnings.len(), o.warnings[0]))
            };
            tracing::info!("backup finished: {} files, {} total, {} uploaded", o.stats.files, format_bytes(o.stats.total_bytes), format_bytes(o.stats.uploaded_bytes));
            RunRecord { started, finished, trigger, outcome, message, snapshot: o.snapshot, stats: o.stats }
        }
        Ok(Err(err)) => {
            let cancelled = cancel.load(Ordering::Relaxed);
            if cancelled {
                tracing::warn!("backup cancelled");
            } else {
                tracing::error!("backup failed: {err:#}");
            }
            RunRecord {
                started,
                finished,
                trigger,
                outcome: if cancelled { Outcome::Cancelled } else { Outcome::Failed },
                message: if cancelled { "Cancelled".into() } else { format!("{err:#}") },
                snapshot: String::new(),
                stats: progress.lock().unwrap().stats.clone(),
            }
        }
        Err(_) => {
            tracing::error!("backup job panicked");
            RunRecord {
                started,
                finished,
                trigger,
                outcome: Outcome::Failed,
                message: "internal error (panic) - see log".into(),
                snapshot: String::new(),
                stats: RunStats::default(),
            }
        }
    }
}
