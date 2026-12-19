//! Local API between the daemon, the CLI and the DSM web UI CGI.
//!
//! Transport: one JSON [`Envelope`] per line over the unix socket
//! [`crate::paths::socket_path`], answered by one JSON [`Response`] line.
//! Requests that arrive through the web UI carry the caller's DSM session in
//! [`Envelope::auth`]; the daemon verifies it (administrators only). Requests
//! without a session are only accepted from root or the package user.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::config::{Config, KeyStatus, ServerConfig};
use crate::state::{Progress, RunRecord};

/// Upper bound for one message in either direction.
pub const MAX_MESSAGE: usize = 4 * 1024 * 1024;

/// DSM login session of a web UI caller, copied from the CGI environment.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct DsmAuth {
    pub cookie: String,
    pub syno_token: String,
    pub remote_addr: String,
    pub host: String,
    /// Other CGI variables of the original request (`HTTP_*`, `SERVER_*`, ...),
    /// replayed when DSM's `authenticate.cgi` checks the session.
    pub env: Vec<(String, String)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Envelope {
    #[serde(default)]
    pub auth: Option<DsmAuth>,
    pub request: Request,
}

/// Requests, JSON-encoded as `{"cmd": "get_status"}`, `{"cmd": "set_config", "config": {...}}`, ...
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Request {
    GetStatus,
    RunNow,
    Cancel,
    GetConfig,
    SetConfig {
        config: Config,
        /// New API token secret; `None`/empty keeps the stored one.
        #[serde(default)]
        new_secret: Option<String>,
    },
    GetLogs {
        #[serde(default = "default_log_lines")]
        lines: usize,
    },
    TestConnection {
        server: ServerConfig,
        #[serde(default)]
        new_secret: Option<String>,
    },
    FetchFingerprint {
        host: String,
        #[serde(default)]
        port: u16,
    },
    ListShares,
    ListSnapshots,
    GetEncryption,
    /// Create a new random key (stored without passphrase, mode 0600).
    CreateKey {
        #[serde(default)]
        replace: bool,
    },
    /// Install a key file made elsewhere (`proxmox-backup-client key create` works too).
    ImportKey {
        key_json: String,
        #[serde(default)]
        passphrase: Option<String>,
        #[serde(default)]
        replace: bool,
    },
    /// The key file for download, protected with `passphrase`.
    ExportKey {
        #[serde(default)]
        passphrase: Option<String>,
    },
}

fn default_log_lines() -> usize {
    400
}

/// Responses, JSON-encoded as `{"type": "ok"}`, `{"type": "error", "message": "..."}`, ...
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    Ok,
    Error { message: String },
    AccessDenied { message: String },
    Status(Box<Status>),
    Config { config: Config, has_secret: bool, hostname: String },
    Logs { lines: Vec<String> },
    TestResult { ok: bool, message: String, datastores: Vec<String> },
    Fingerprint { fingerprint: String, subject: String },
    Shares { shares: Vec<ShareInfo> },
    Snapshots { snapshots: Vec<SnapshotEntry> },
    Encryption { enabled: bool, key: KeyStatus },
    KeyFile { key_json: String, key: KeyStatus },
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Status {
    pub version: String,
    pub hostname: String,
    pub arch: String,
    /// Root is needed for btrfs snapshots and for reading every share.
    pub running_as_root: bool,
    pub configured: bool,
    /// Why a backup can't run yet (missing server, sources, ...).
    pub config_error: Option<String>,
    pub running: bool,
    pub progress: Option<Progress>,
    pub last_run: Option<RunRecord>,
    pub last_success: Option<RunRecord>,
    pub next_run: Option<DateTime<Utc>>,
    /// Human readable schedule, e.g. `Daily at 02:00`.
    pub schedule: String,
    /// `datastore on host[:port]`, empty when not configured.
    pub server: String,
    pub history: Vec<RunRecord>,
    /// Backups are encrypted on the NAS before upload.
    pub encryption: bool,
    /// Short fingerprint of the key in use.
    pub key_fingerprint: String,
}

/// One shared folder (`/volumeN/<share>`).
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(default)]
pub struct ShareInfo {
    pub name: String,
    pub path: String,
    pub volume: String,
    /// The agent's user can list the folder.
    pub readable: bool,
    /// The folder is a btrfs subvolume (snapshot capable).
    pub btrfs: bool,
}

/// One snapshot of this NAS's backup group on the server.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SnapshotEntry {
    /// Backup time (unix seconds).
    pub time: i64,
    pub size: Option<u64>,
    pub protected: bool,
    pub comment: Option<String>,
}

/// Send one request to the daemon and wait for the answer.
pub fn call(envelope: &Envelope) -> Result<Response> {
    let path = crate::paths::socket_path();
    let mut stream = UnixStream::connect(&path)
        .with_context(|| format!("the PBS Agent service is not running ({} unreachable)", path.display()))?;
    // Connection tests and snapshot listings talk to the server: allow some time.
    stream.set_read_timeout(Some(Duration::from_secs(150)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    let mut data = serde_json::to_vec(envelope)?;
    data.push(b'\n');
    if data.len() > MAX_MESSAGE {
        bail!("request too large");
    }
    stream.write_all(&data)?;
    stream.flush()?;
    let mut line = String::new();
    BufReader::new(stream).take_line(&mut line)?;
    if line.trim().is_empty() {
        bail!("no answer from the PBS Agent service");
    }
    serde_json::from_str(line.trim()).context("invalid answer from the PBS Agent service")
}

/// [`call`] without a DSM session (CLI as root / package user).
pub fn call_local(request: Request) -> Result<Response> {
    call(&Envelope { auth: None, request })
}

trait TakeLine {
    fn take_line(&mut self, out: &mut String) -> std::io::Result<usize>;
}

impl<R: std::io::Read> TakeLine for BufReader<R> {
    fn take_line(&mut self, out: &mut String) -> std::io::Result<usize> {
        let mut limited = std::io::Read::take(self, MAX_MESSAGE as u64);
        let mut buf = BufReader::new(&mut limited);
        buf.read_line(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_format() {
        let r: Request = serde_json::from_str(r#"{"cmd":"get_logs"}"#).unwrap();
        assert!(matches!(r, Request::GetLogs { lines: 400 }));
        let r: Request = serde_json::from_str(r#"{"cmd":"fetch_fingerprint","host":"pbs"}"#).unwrap();
        assert!(matches!(r, Request::FetchFingerprint { port: 0, .. }));
        let s = serde_json::to_string(&Response::Status(Box::default())).unwrap();
        assert!(s.starts_with(r#"{"type":"status""#), "{s}");
        let e = serde_json::to_string(&Response::Error { message: "x".into() }).unwrap();
        assert_eq!(e, r#"{"type":"error","message":"x"}"#);
        let env: Envelope = serde_json::from_str(r#"{"request":{"cmd":"run_now"}}"#).unwrap();
        assert!(env.auth.is_none());
    }
}
