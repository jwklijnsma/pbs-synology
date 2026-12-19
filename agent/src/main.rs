//! PBS Agent for Synology: back up DSM shared folders to a Proxmox Backup Server.
//!
//! ```text
//! pbs-agent daemon                 run the scheduler + API (started by DSM)
//! pbs-agent backup                 run one backup now, in this process
//! pbs-agent run-now | cancel       ask the running daemon to start / stop a backup
//! pbs-agent status                 show the daemon's status
//! pbs-agent test                   test the configured server connection
//! pbs-agent fingerprint HOST [PORT]  show a server's certificate fingerprint
//! pbs-agent set-secret SECRET      store the API token secret
//! pbs-agent config                 print the config file path and contents
//! pbs-agent key <status|create|export|import|passwd>   manage the encryption key
//! pbs-agent shares                 list shared folders and whether they are readable
//! pbs-agent cgi                    DSM web UI backend (used by api.cgi)
//! ```

mod agent;
mod cgi;
mod dsm_auth;
mod logging;
mod server;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail};

use agent_common::config::Config;
use agent_common::ipc::{Request, Response, call_local};
use agent_common::paths;
use agent_common::state::Progress;
use agent_common::util::format_bytes;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("");
    let result = match cmd {
        "daemon" => daemon(),
        "backup" => console_backup(),
        "run-now" => simple(Request::RunNow, "Backup started."),
        "cancel" => simple(Request::Cancel, "Cancel requested."),
        "status" => status(),
        "test" => console_test(),
        "fingerprint" => console_fingerprint(&args[1..]),
        "set-secret" => set_secret(&args[1..]),
        "config" => show_config(),
        "key" => load_config().and_then(|cfg| backup_core::keycli::run(&args[1..], &cfg.encryption)),
        "shares" => shares(),
        "cgi" => cgi::run(),
        "version" | "--version" | "-V" => {
            println!("{} {} ({})", agent_common::APP_NAME, agent_common::VERSION, std::env::consts::ARCH);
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
        "{} {}\n\nUSAGE: pbs-agent <command>\n\n\
         COMMANDS:\n  \
         daemon                   Run the scheduler and API (started by DSM Package Center)\n  \
         backup                   Run one backup now in this process\n  \
         run-now | cancel         Start / cancel a backup in the running daemon\n  \
         status                   Show the daemon status and recent runs\n  \
         test                     Test the connection to the configured server\n  \
         fingerprint HOST [PORT]  Show the server certificate fingerprint\n  \
         set-secret SECRET        Store the API token secret\n  \
         config                   Show the configuration file\n  \
         key status|create|export|import|passwd   Manage the encryption key\n  \
         shares                   List shared folders and whether the agent can read them\n\n\
         Data directory: {}",
        agent_common::APP_NAME,
        agent_common::VERSION,
        paths::data_dir().display()
    );
}

fn daemon() -> Result<()> {
    let _guard = logging::init(std::env::var("PBS_AGENT_CONSOLE").is_ok());
    tracing::info!(
        "{} {} starting ({}, uid {}, data {})",
        agent_common::APP_NAME,
        agent_common::VERSION,
        std::env::consts::ARCH,
        unsafe { libc::geteuid() },
        paths::data_dir().display()
    );
    std::fs::create_dir_all(paths::data_dir())?;
    backup_core::snapshot::cleanup_stale();

    let agent = agent::Agent::load();
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
    let (tx, rx) = tokio::sync::watch::channel(false);
    rt.block_on(async {
        let sched = tokio::spawn(agent.clone().scheduler(rx.clone()));
        let api = tokio::spawn(server::serve(agent.clone(), rx.clone()));
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        tokio::select! {
            _ = term.recv() => tracing::info!("SIGTERM received, stopping"),
            _ = tokio::signal::ctrl_c() => tracing::info!("interrupted, stopping"),
            res = api => {
                match res {
                    Ok(Err(err)) => tracing::error!("API server failed: {err:#}"),
                    _ => tracing::error!("API server stopped"),
                }
            }
        }
        let _ = tx.send(true);
        let _ = sched.await;
        anyhow::Ok(())
    })?;
    agent.shutdown();
    tracing::info!("stopped");
    Ok(())
}

fn load_config() -> Result<Config> {
    Config::load(&paths::config_path())
}

fn simple(req: Request, ok: &str) -> Result<()> {
    match call_local(req)? {
        Response::Ok => {
            println!("{ok}");
            Ok(())
        }
        Response::Error { message } | Response::AccessDenied { message } => bail!(message),
        other => bail!("unexpected response: {other:?}"),
    }
}

fn status() -> Result<()> {
    let Response::Status(s) = call_local(Request::GetStatus)? else { bail!("unexpected response") };
    println!("{} {} on {} ({})", agent_common::APP_NAME, s.version, s.hostname, s.arch);
    println!("Server:    {}", if s.server.is_empty() { "(not configured)" } else { &s.server });
    println!("Schedule:  {}", s.schedule);
    if let Some(e) = &s.config_error {
        println!("Config:    {e}");
    }
    if let Some(n) = s.next_run {
        println!("Next run:  {}", n.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M"));
    }
    if let Some(p) = &s.progress {
        println!("RUNNING:   {} | {} files | {} | {}", p.phase, p.stats.files, format_bytes(p.stats.total_bytes), p.current_path);
    }
    for r in s.history.iter().take(10) {
        println!(
            "  {}  {:<9} {}",
            r.started.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M"),
            format!("{:?}", r.outcome),
            r.message
        );
    }
    Ok(())
}

fn console_backup() -> Result<()> {
    let _guard = logging::init(true);
    let cfg = load_config()?;
    let progress = Arc::new(Mutex::new(Progress::default()));
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let cancel = cancel.clone();
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
        std::thread::spawn(move || {
            rt.block_on(async {
                let _ = tokio::signal::ctrl_c().await;
            });
            eprintln!("cancelling...");
            cancel.store(true, Ordering::Relaxed);
        });
    }
    if !backup_core::snapshot::is_root() && cfg.backup.use_snapshot {
        eprintln!("note: not running as root - btrfs snapshots are not available, live files are read");
    }
    let p = progress.clone();
    let done = Arc::new(AtomicBool::new(false));
    let d = done.clone();
    let reporter = std::thread::spawn(move || {
        while !d.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_secs(5));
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
    });
    let result = backup_core::run_backup(&cfg, progress, cancel);
    done.store(true, Ordering::Relaxed);
    let _ = reporter.join();
    let outcome = result?;
    println!("\nSnapshot:  {}", outcome.snapshot);
    println!(
        "Files:     {} ({} dirs, {} skipped, {} errors)",
        outcome.stats.files, outcome.stats.dirs, outcome.stats.skipped, outcome.stats.errors
    );
    println!("Size:      {}", format_bytes(outcome.stats.total_bytes));
    println!(
        "New data:  {} ({} after compression)",
        format_bytes(outcome.stats.new_bytes),
        format_bytes(outcome.stats.uploaded_bytes)
    );
    println!("Reused:    {}", format_bytes(outcome.stats.reused_bytes));
    println!("Snapshot:  {}", if outcome.used_snapshot { "btrfs (consistent)" } else { "live files" });
    for w in outcome.warnings.iter().take(20) {
        println!("warning:   {w}");
    }
    Ok(())
}

fn console_test() -> Result<()> {
    let cfg = load_config()?;
    if cfg.server.host.is_empty() {
        bail!("no server configured in {}", paths::config_path().display());
    }
    let secret = cfg.server.secret()?;
    let client = pbs_client::PbsClient::new(pbs_client::ServerParams::from_config(&cfg.server, secret)?)?;
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    rt.block_on(async {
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
    })
}

fn console_fingerprint(args: &[String]) -> Result<()> {
    let host = args.first().context("usage: fingerprint HOST [PORT]")?;
    let port: u16 = args.get(1).map(|p| p.parse()).transpose()?.unwrap_or(8007);
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let (fp, subject) = rt.block_on(pbs_client::fetch_fingerprint(host, port))?;
    println!("{subject}\n{fp}");
    Ok(())
}

fn set_secret(args: &[String]) -> Result<()> {
    let secret = args.first().context("usage: set-secret SECRET")?;
    agent_common::secret::store(secret)?;
    println!("Secret stored in {}.", paths::secret_path().display());
    Ok(())
}

fn show_config() -> Result<()> {
    let path = paths::config_path();
    let cfg = load_config()?;
    let text = toml_text(&cfg)?;
    println!("# {}\n# token secret: {}\n{}", path.display(), if cfg.server.has_secret() { "stored" } else { "not set" }, text);
    Ok(())
}

fn toml_text(cfg: &Config) -> Result<String> {
    let tmp = std::env::temp_dir().join(format!("pbs-agent-cfg-{}.toml", std::process::id()));
    cfg.save(&tmp)?;
    let s = std::fs::read_to_string(&tmp)?;
    let _ = std::fs::remove_file(&tmp);
    Ok(s)
}

fn shares() -> Result<()> {
    for s in backup_core::shares::list_shares() {
        println!(
            "{:<40} {:<10} {}",
            s.path,
            if s.readable { "readable" } else { "NO ACCESS" },
            if s.btrfs { "btrfs" } else { "" }
        );
    }
    Ok(())
}
