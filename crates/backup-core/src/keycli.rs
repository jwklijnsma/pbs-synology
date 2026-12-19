//! `key` sub-commands shared by `pbs-agent` and `pbs-backup`.
//!
//! ```text
//! key status                         show the key in use and its fingerprint
//! key create [--passphrase] [--store-passphrase] [--force]
//! key export FILE|- [--no-passphrase]   key file for safekeeping (asks for a passphrase)
//! key import FILE [--keep-protected] [--force]
//! key passwd [--store-passphrase]    change the passphrase of the key file
//! ```
//! Passphrases are read from the terminal (hidden) or, when stdin is not a
//! terminal, from the first line of stdin.

use std::io::{BufRead, IsTerminal, Write};

use anyhow::{Context, Result, bail};

use agent_common::config::EncryptionConfig;
use pbs_client::crypt::check_passphrase;

use crate::keystore;

fn read_line_stdin() -> Result<String> {
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    Ok(line.trim_end_matches(['\r', '\n']).to_string())
}

fn prompt(text: &str) -> Result<String> {
    if std::io::stdin().is_terminal() {
        Ok(rpassword::prompt_password(text)?)
    } else {
        read_line_stdin()
    }
}

fn new_passphrase(what: &str) -> Result<String> {
    let first = prompt(&format!("{what}: "))?;
    check_passphrase(&first)?;
    if std::io::stdin().is_terminal() {
        let again = rpassword::prompt_password("Repeat it: ")?;
        if again != first {
            bail!("the passphrases do not match");
        }
    }
    Ok(first)
}

fn print_status(enc: &EncryptionConfig) {
    let st = keystore::status(enc);
    println!("Encryption:   {}", if enc.enabled { "ON" } else { "off" });
    println!("Key file:     {}{}", st.path, if st.exists { "" } else { "  (does not exist)" });
    if st.exists {
        println!("Fingerprint:  {}", if st.fingerprint.is_empty() { "(unknown)" } else { &st.fingerprint });
        println!("Created:      {}", st.created);
        println!(
            "Protected:    {}",
            protection_label(st.protected, st.passphrase_available)
        );
    }
    if !st.error.is_empty() {
        println!("Problem:      {}", st.error);
    }
}

/// Run `key <args...>`.
pub fn run(args: &[String], enc: &EncryptionConfig) -> Result<()> {
    let flag = |name: &str| args.iter().any(|a| a == name);
    let positional: Vec<&String> = args.iter().skip(1).filter(|a| !a.starts_with("--")).collect();
    match args.first().map(String::as_str).unwrap_or("status") {
        "status" | "show" => {
            print_status(enc);
            Ok(())
        }
        "create" => {
            let pw = if flag("--passphrase") { Some(new_passphrase("Passphrase for the new key")?) } else { None };
            keystore::create_key(enc, pw.as_deref(), flag("--store-passphrase"), flag("--force"))?;
            println!("Created a new encryption key.");
            print_status(enc);
            println!(
                "\nKeep a copy of this key somewhere safe (a password manager, a printed copy): without it the\n\
                 backups can not be read again. `key export <file>` writes a passphrase-protected copy."
            );
            if !enc.enabled {
                println!("Encryption is still OFF: turn it on in the settings ([encryption] enabled = true).");
            }
            Ok(())
        }
        "export" => {
            let target = positional.first().map(|s| s.as_str()).context("usage: key export FILE|-")?;
            let pw = if flag("--no-passphrase") { None } else { Some(new_passphrase("Passphrase to protect the exported key")?) };
            let json = keystore::export_key(enc, pw.as_deref())?;
            if target == "-" {
                println!("{json}");
            } else {
                agent_common::secret::write_private(std::path::Path::new(target), json.as_bytes())?;
                eprintln!("Wrote {target}");
            }
            Ok(())
        }
        "import" => {
            let source = positional.first().map(|s| s.as_str()).context("usage: key import FILE")?;
            let text = std::fs::read_to_string(source).with_context(|| format!("unable to read {source}"))?;
            let kf = pbs_client::crypt::KeyConfig::from_json(&text)?;
            let pw = if kf.is_protected() { Some(prompt("Passphrase of that key file: ")?) } else { None };
            let st = keystore::import_key(enc, &text, pw.as_deref(), flag("--keep-protected"), flag("--force"))?;
            println!("Imported key {}", st.fingerprint);
            Ok(())
        }
        "passwd" => {
            let old = if keystore::status(enc).protected && keystore::stored_passphrase().is_none() {
                Some(prompt("Current passphrase: ")?)
            } else {
                None
            };
            let new = new_passphrase("New passphrase")?;
            keystore::change_passphrase(enc, old.as_deref(), Some(&new), flag("--store-passphrase"))?;
            println!("Passphrase changed.");
            Ok(())
        }
        other => {
            let _ = std::io::stdout().flush();
            bail!("unknown key command '{other}' (try: status, create, export, import, passwd)")
        }
    }
}

fn protection_label(protected: bool, unattended_ok: bool) -> &'static str {
    match (protected, unattended_ok) {
        (false, _) => "no passphrase (file mode 0600)",
        (true, true) => "passphrase (available for unattended runs)",
        (true, false) => "passphrase (NOT available: scheduled backups can not run)",
    }
}
