//! Verify a DSM login session forwarded by the web UI's CGI.
//!
//! DSM ships `authenticate.cgi`, which validates the session cookie and the
//! `SynoToken` (DSM's CSRF token) and prints the logged-in user name. We run
//! it with the caller's CGI environment and then require that the user is a
//! member of the `administrators` group. Successful checks are cached for a
//! short time because the UI polls the status every few seconds.

use std::collections::HashMap;
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};
use tracing::{debug, warn};

use agent_common::ipc::DsmAuth;

const AUTHENTICATE_CGI: &str = "/usr/syno/synoman/webman/modules/authenticate.cgi";
const CACHE_TTL: Duration = Duration::from_secs(60);
const ADMIN_GROUP: &str = "administrators";

#[derive(Default)]
pub struct AuthCache {
    entries: Mutex<HashMap<String, (String, Instant)>>,
}

fn cache_key(a: &DsmAuth) -> String {
    let mut h = Sha256::new();
    h.update(a.cookie.as_bytes());
    h.update([0]);
    h.update(a.syno_token.as_bytes());
    h.update([0]);
    h.update(a.remote_addr.as_bytes());
    hex::encode(h.finalize())
}

impl AuthCache {
    /// Returns the DSM user name of an authenticated administrator.
    pub async fn verify_admin(&self, auth: &DsmAuth) -> Result<String> {
        if auth.cookie.is_empty() {
            bail!("not logged in to DSM");
        }
        let key = cache_key(auth);
        {
            let mut map = self.entries.lock().unwrap();
            map.retain(|_, (_, t)| t.elapsed() < CACHE_TTL);
            if let Some((user, _)) = map.get(&key) {
                return Ok(user.clone());
            }
        }
        let user = authenticate(auth).await?;
        if !is_admin(&user) {
            bail!("DSM user '{user}' is not a member of the administrators group");
        }
        self.entries.lock().unwrap().insert(key, (user.clone(), Instant::now()));
        Ok(user)
    }
}

async fn authenticate(auth: &DsmAuth) -> Result<String> {
    if !std::path::Path::new(AUTHENTICATE_CGI).exists() {
        if std::env::var("PBS_AGENT_INSECURE_DEV").as_deref() == Ok("1") {
            warn!("authenticate.cgi not found - PBS_AGENT_INSECURE_DEV=1, accepting request as 'root'");
            return Ok("root".into());
        }
        bail!("this is not a DSM system ({AUTHENTICATE_CGI} missing)");
    }
    let mut cmd = tokio::process::Command::new(AUTHENTICATE_CGI);
    cmd.env_clear();
    for (k, v) in &auth.env {
        // Only replay CGI request variables, never anything that changes how
        // the program itself runs (PATH, LD_*, ...).
        let allowed = ["HTTP_", "SERVER_", "REMOTE_", "SCRIPT_"].iter().any(|p| k.starts_with(p))
            || ["HTTPS", "DOCUMENT_ROOT", "REQUEST_URI", "GATEWAY_INTERFACE"].contains(&k.as_str());
        if allowed && !k.starts_with("HTTP_PROXY") {
            cmd.env(k, v);
        }
    }
    cmd.env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("REQUEST_METHOD", "GET")
        .env("GATEWAY_INTERFACE", "CGI/1.1")
        .env("HTTP_COOKIE", &auth.cookie)
        .env("REMOTE_ADDR", &auth.remote_addr)
        .env("HTTP_HOST", &auth.host)
        .env("SERVER_NAME", auth.host.split(':').next().unwrap_or(""))
        .env("HTTP_X_SYNO_TOKEN", &auth.syno_token)
        .env("QUERY_STRING", format!("SynoToken={}", urlencode(&auth.syno_token)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(10), cmd.output())
        .await
        .context("authenticate.cgi timed out")?
        .context("unable to run authenticate.cgi")?;
    let text = String::from_utf8_lossy(&out.stdout);
    debug!("authenticate.cgi exit {:?}", out.status.code());
    // Output is the bare user name; be tolerant of CGI headers before it.
    let user = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.contains(':'))
        .last()
        .unwrap_or("")
        .to_string();
    if !out.status.success() || user.is_empty() || user.contains(char::is_whitespace) {
        bail!("DSM session is not valid - log in to DSM again");
    }
    Ok(user)
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Membership of `administrators` in `/etc/group` (DSM keeps local and
/// directory-service admins there).
pub fn is_admin(user: &str) -> bool {
    is_admin_in(user, &std::fs::read_to_string("/etc/group").unwrap_or_default())
}

fn is_admin_in(user: &str, group_file: &str) -> bool {
    if user == "root" {
        return true;
    }
    group_file.lines().any(|line| {
        let mut parts = line.split(':');
        parts.next() == Some(ADMIN_GROUP)
            && parts.nth(2).map(|members| members.split(',').any(|m| m.trim() == user)).unwrap_or(false)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admin_group() {
        let g = "users:x:100:\nadministrators:x:101:admin,jan\nhttp:x:1023:\n";
        assert!(is_admin_in("jan", g));
        assert!(is_admin_in("admin", g));
        assert!(!is_admin_in("guest", g));
        assert!(!is_admin_in("ja", g));
    }
}
