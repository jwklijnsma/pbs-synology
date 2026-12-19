//! Unix-socket API used by the CLI and by the DSM web UI (through `api.cgi`).

use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;

use anyhow::{Context, Result};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::watch;
use tracing::{debug, error, info, warn};

use agent_common::config::ServerConfig;
use agent_common::ipc::{Envelope, MAX_MESSAGE, Request, Response, SnapshotEntry};
use agent_common::paths;
use agent_common::state::Trigger;

use crate::agent::Agent;
use crate::dsm_auth::AuthCache;

pub async fn serve(agent: Arc<Agent>, mut shutdown: watch::Receiver<bool>) -> Result<()> {
    let path = paths::socket_path();
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).with_context(|| format!("unable to bind {}", path.display()))?;
    // Anyone may connect (the CGI's uid is decided by DSM); every request is
    // authorised individually below.
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o666))?;
    info!("API listening on {}", path.display());
    let auth = Arc::new(AuthCache::default());
    loop {
        tokio::select! {
            res = listener.accept() => {
                match res {
                    Ok((stream, _)) => {
                        let agent = agent.clone();
                        let auth = auth.clone();
                        tokio::spawn(async move {
                            if let Err(err) = handle(stream, agent, auth).await {
                                debug!("API client error: {err:#}");
                            }
                        });
                    }
                    Err(err) => warn!("accept failed: {err}"),
                }
            }
            _ = shutdown.changed() => break,
        }
    }
    let _ = std::fs::remove_file(&path);
    Ok(())
}

/// Local callers that need no DSM session: root and the package user.
fn trusted_peer(stream: &UnixStream) -> bool {
    match stream.peer_cred() {
        Ok(cred) => {
            let me = unsafe { libc::geteuid() };
            cred.uid() == 0 || cred.uid() == me
        }
        Err(_) => false,
    }
}

async fn handle(stream: UnixStream, agent: Arc<Agent>, auth: Arc<AuthCache>) -> Result<()> {
    let trusted = trusted_peer(&stream);
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    (&mut reader).take(MAX_MESSAGE as u64).read_line(&mut line).await?;
    if line.trim().is_empty() {
        return Ok(());
    }
    let response = match serde_json::from_str::<Envelope>(line.trim()) {
        Ok(env) => {
            let allowed = match &env.auth {
                // Requests that came in over HTTP always carry a session and
                // are always verified, whatever uid the CGI runs as.
                Some(a) => match auth.verify_admin(a).await {
                    Ok(user) => {
                        if is_mutating(&env.request) {
                            info!("{} by DSM user {user}", request_name(&env.request));
                        }
                        Ok(())
                    }
                    Err(err) => Err(format!("{err:#}")),
                },
                None if trusted => Ok(()),
                None => Err("permission denied: run as root or use the DSM web UI".to_string()),
            };
            match allowed {
                Ok(()) => dispatch(env.request, &agent).await,
                Err(message) => Response::AccessDenied { message },
            }
        }
        Err(err) => Response::Error { message: format!("invalid request: {err}") },
    };
    let mut stream = reader.into_inner();
    let mut out = serde_json::to_vec(&response)?;
    out.push(b'\n');
    stream.write_all(&out).await?;
    stream.flush().await?;
    let _ = stream.shutdown().await;
    Ok(())
}

fn is_mutating(r: &Request) -> bool {
    matches!(
        r,
        Request::RunNow
            | Request::Cancel
            | Request::SetConfig { .. }
            | Request::CreateKey { .. }
            | Request::ImportKey { .. }
            | Request::ExportKey { .. }
    )
}

fn request_name(r: &Request) -> &'static str {
    match r {
        Request::RunNow => "backup started",
        Request::Cancel => "backup cancelled",
        Request::SetConfig { .. } => "configuration changed",
        Request::CreateKey { .. } => "encryption key created",
        Request::ImportKey { .. } => "encryption key imported",
        Request::ExportKey { .. } => "encryption key exported",
        _ => "request",
    }
}

async fn dispatch(req: Request, agent: &Arc<Agent>) -> Response {
    match req {
        Request::GetStatus => Response::Status(Box::new(agent.status())),
        Request::RunNow => match agent.start_job(Trigger::Manual) {
            Ok(()) => Response::Ok,
            Err(err) => Response::Error { message: format!("{err:#}") },
        },
        Request::Cancel => {
            if agent.cancel() {
                Response::Ok
            } else {
                Response::Error { message: "no backup is running".into() }
            }
        }
        Request::GetConfig => {
            let config = agent.config();
            Response::Config { has_secret: config.server.has_secret(), config, hostname: agent_common::util::hostname() }
        }
        Request::SetConfig { config, new_secret } => match agent.set_config(config, new_secret) {
            Ok(()) => Response::Ok,
            Err(err) => Response::Error { message: format!("{err:#}") },
        },
        Request::GetLogs { lines } => Response::Logs { lines: crate::logging::tail(lines) },
        Request::TestConnection { server, new_secret } => test_connection(agent, server, new_secret).await,
        Request::FetchFingerprint { host, port } => {
            let host = agent_common::config::normalize_host(&host);
            match pbs_client::fetch_fingerprint(&host, if port == 0 { 8007 } else { port }).await {
                Ok((fingerprint, subject)) => Response::Fingerprint { fingerprint, subject },
                Err(err) => Response::Error { message: format!("{err:#}") },
            }
        }
        Request::ListShares => {
            match tokio::task::spawn_blocking(backup_core::shares::list_shares).await {
                Ok(shares) => Response::Shares { shares },
                Err(err) => Response::Error { message: format!("{err}") },
            }
        }
        Request::ListSnapshots => list_snapshots(agent).await,
        Request::GetEncryption => encryption_status(agent),
        Request::CreateKey { replace } => {
            let enc = agent.config().encryption;
            match backup_core::keystore::create_key(&enc, None, false, replace) {
                Ok(_) => encryption_status(agent),
                Err(err) => Response::Error { message: format!("{err:#}") },
            }
        }
        Request::ImportKey { key_json, passphrase, replace } => {
            let enc = agent.config().encryption;
            let pw = passphrase.filter(|p| !p.is_empty());
            match backup_core::keystore::import_key(&enc, &key_json, pw.as_deref(), false, replace) {
                Ok(_) => encryption_status(agent),
                Err(err) => Response::Error { message: format!("{err:#}") },
            }
        }
        Request::ExportKey { passphrase } => {
            let enc = agent.config().encryption;
            let pw = passphrase.filter(|p| !p.is_empty());
            match backup_core::keystore::export_key(&enc, pw.as_deref()) {
                Ok(key_json) => Response::KeyFile { key_json, key: backup_core::keystore::status(&enc) },
                Err(err) => Response::Error { message: format!("{err:#}") },
            }
        }
    }
}

fn encryption_status(agent: &Agent) -> Response {
    let enc = agent.config().encryption;
    Response::Encryption { enabled: enc.enabled, key: backup_core::keystore::status(&enc) }
}

async fn list_snapshots(agent: &Agent) -> Response {
    let cfg = agent.config();
    let res = async {
        let secret = cfg.server.secret()?;
        let client = pbs_client::PbsClient::new(pbs_client::ServerParams::from_config(&cfg.server, secret)?)?;
        let list = client.list_snapshots(backup_core::BACKUP_TYPE, &cfg.backup.effective_backup_id()).await?;
        anyhow::Ok(list)
    }
    .await;
    match res {
        Ok(list) => Response::Snapshots {
            snapshots: list
                .into_iter()
                .map(|s| SnapshotEntry { time: s.backup_time, size: s.size, protected: s.protected, ..Default::default() })
                .collect(),
        },
        Err(err) => Response::Error { message: format!("{err:#}") },
    }
}

/// Test a server configuration (callers are already verified administrators).
async fn test_connection(agent: &Agent, server: ServerConfig, new_secret: Option<String>) -> Response {
    let saved = agent.config().server;
    let secret = match new_secret.filter(|s| !s.trim().is_empty()) {
        Some(s) => s.trim().to_string(),
        None => match saved.secret() {
            Ok(s) => s,
            Err(_) => return Response::Error { message: "No token secret stored - enter it first.".into() },
        },
    };
    let result = async {
        let params = pbs_client::ServerParams::from_config(&server, secret)?;
        let client = pbs_client::PbsClient::new(params)?;
        let version = client.version().await?;
        let stores = client.list_datastores().await.unwrap_or_default();
        anyhow::Ok((version, stores))
    }
    .await;
    match result {
        Ok((version, datastores)) => {
            let wanted = agent_common::config::normalize_datastore(&server.datastore);
            let ds_ok = wanted.is_empty() || datastores.iter().any(|d| *d == wanted);
            let user = server.auth_id.trim().split('!').next().unwrap_or("").to_string();
            let message = if ds_ok {
                format!("Connected to Proxmox Backup Server {version}")
            } else if datastores.is_empty() {
                format!(
                    "Connected to PBS {version}, but this token can't see any datastore. In PBS, give \
                     DatastoreBackup on /datastore/{wanted} to both the user {user} and the token {}, \
                     or turn off Privilege Separation on the token.",
                    server.auth_id.trim()
                )
            } else {
                format!(
                    "Connected to PBS {version}, but datastore '{wanted}' isn't visible to this token. \
                     It can see: {}.",
                    datastores.join(", ")
                )
            };
            Response::TestResult { ok: ds_ok, message, datastores }
        }
        Err(err) => {
            error!("connection test failed: {err:#}");
            Response::TestResult { ok: false, message: format!("{err:#}"), datastores: vec![] }
        }
    }
}
