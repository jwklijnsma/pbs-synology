//! `pbs-agent cgi`: the DSM web UI backend (`ui/api.cgi` execs this).
//!
//! Reads one JSON request from the POST body, attaches the caller's DSM
//! session (cookie + SynoToken) and forwards it to the daemon, which verifies
//! the session before doing anything. This process itself trusts nothing.

use std::io::{Read, Write};

use agent_common::ipc::{DsmAuth, Envelope, Request, Response};

const MAX_BODY: usize = 2 * 1024 * 1024;

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_default()
}

fn query_param(query: &str, key: &str) -> Option<String> {
    query.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        (k == key).then(|| v.to_string())
    })
}

fn reply(status: &str, body: &[u8]) {
    let mut out = std::io::stdout().lock();
    let _ = write!(
        out,
        "Status: {status}\r\nContent-Type: application/json; charset=utf-8\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n\r\n"
    );
    let _ = out.write_all(body);
    let _ = out.flush();
}

fn error(status: &str, message: &str) {
    let body = serde_json::to_vec(&Response::Error { message: message.to_string() }).unwrap_or_default();
    reply(status, &body);
}

/// CGI variables worth forwarding to `authenticate.cgi` (never the body).
fn cgi_env() -> Vec<(String, String)> {
    const PREFIXES: [&str; 4] = ["HTTP_", "SERVER_", "REMOTE_", "SCRIPT_"];
    const EXACT: [&str; 4] = ["HTTPS", "DOCUMENT_ROOT", "REQUEST_URI", "GATEWAY_INTERFACE"];
    std::env::vars()
        .filter(|(k, _)| PREFIXES.iter().any(|p| k.starts_with(p)) || EXACT.contains(&k.as_str()))
        .filter(|(k, v)| k.len() < 64 && v.len() < 8192)
        .collect()
}

pub fn run() -> anyhow::Result<()> {
    if env("REQUEST_METHOD") != "POST" {
        error("405 Method Not Allowed", "POST a JSON request");
        return Ok(());
    }
    let len: usize = env("CONTENT_LENGTH").parse().unwrap_or(0);
    if len == 0 || len > MAX_BODY {
        error("400 Bad Request", "missing or too large request body");
        return Ok(());
    }
    let mut body = vec![0u8; len];
    if std::io::stdin().read_exact(&mut body).is_err() {
        error("400 Bad Request", "incomplete request body");
        return Ok(());
    }
    let request: Request = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(err) => {
            error("400 Bad Request", &format!("invalid request: {err}"));
            return Ok(());
        }
    };
    let query = env("QUERY_STRING");
    let token = {
        let h = env("HTTP_X_SYNO_TOKEN");
        if h.is_empty() { query_param(&query, "SynoToken").unwrap_or_default() } else { h }
    };
    let auth = DsmAuth {
        cookie: env("HTTP_COOKIE"),
        syno_token: token,
        remote_addr: env("REMOTE_ADDR"),
        host: env("HTTP_HOST"),
        env: cgi_env(),
    };
    match agent_common::ipc::call(&Envelope { auth: Some(auth), request }) {
        Ok(resp) => {
            let status = match resp {
                Response::AccessDenied { .. } => "403 Forbidden",
                _ => "200 OK",
            };
            reply(status, &serde_json::to_vec(&resp)?);
        }
        Err(err) => error("503 Service Unavailable", &format!("{err:#}")),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query() {
        assert_eq!(query_param("a=1&SynoToken=xyz", "SynoToken").as_deref(), Some("xyz"));
        assert_eq!(query_param("a=1", "SynoToken"), None);
    }
}
