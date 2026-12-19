//! Backup manifest (`index.json.blob`).

use anyhow::{Result, anyhow, bail};
use serde::{Deserialize, Serialize};

use crate::crypt::{CryptConfig, Fingerprint};

pub const MANIFEST_BLOB_NAME: &str = "index.json.blob";
pub const CATALOG_NAME: &str = "catalog.pcat1.didx";

pub const CRYPT_NONE: &str = "none";
pub const CRYPT_ENCRYPT: &str = "encrypt";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct FileInfo {
    pub filename: String,
    #[serde(default = "crypt_none")]
    pub crypt_mode: String,
    pub size: u64,
    #[serde(with = "hex::serde")]
    pub csum: [u8; 32],
}

fn crypt_none() -> String {
    "none".into()
}

fn empty_object() -> serde_json::Value {
    serde_json::json!({})
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Manifest {
    pub backup_type: String,
    pub backup_id: String,
    pub backup_time: i64,
    pub files: Vec<FileInfo>,
    #[serde(default = "empty_object")]
    pub unprotected: serde_json::Value,
    #[serde(default)]
    pub signature: Option<String>,
}

impl Manifest {
    pub fn new(backup_type: &str, backup_id: &str, backup_time: i64) -> Self {
        Self {
            backup_type: backup_type.into(),
            backup_id: backup_id.into(),
            backup_time,
            files: Vec::new(),
            unprotected: empty_object(),
            signature: None,
        }
    }

    pub fn add_file(&mut self, filename: &str, size: u64, csum: [u8; 32]) {
        self.add_file_mode(filename, size, csum, false);
    }

    pub fn add_file_mode(&mut self, filename: &str, size: u64, csum: [u8; 32], encrypted: bool) {
        let crypt_mode = if encrypted { CRYPT_ENCRYPT } else { CRYPT_NONE };
        self.files.push(FileInfo { filename: filename.into(), crypt_mode: crypt_mode.into(), size, csum });
    }

    /// Fingerprint of the key used for this snapshot (`unprotected.key-fingerprint`).
    pub fn key_fingerprint(&self) -> Option<Fingerprint> {
        self.unprotected.get("key-fingerprint").and_then(|v| v.as_str()).and_then(|s| Fingerprint::parse(s).ok())
    }

    /// The bytes that are signed: the manifest without `unprotected` and
    /// `signature`, as canonical JSON (sorted keys, no whitespace).
    fn signed_bytes(&self) -> Result<Vec<u8>> {
        let mut value = serde_json::to_value(self)?;
        let obj = value.as_object_mut().ok_or_else(|| anyhow!("manifest is not an object"))?;
        obj.remove("unprotected");
        obj.remove("signature");
        let mut out = String::new();
        canonical_json(&value, &mut out)?;
        Ok(out.into_bytes())
    }

    /// Record the key fingerprint and sign the manifest (HMAC-SHA256).
    pub fn sign(&mut self, crypt: &CryptConfig) -> Result<()> {
        if !self.unprotected.is_object() {
            self.unprotected = empty_object();
        }
        self.unprotected["key-fingerprint"] = serde_json::Value::String(crypt.fingerprint().full());
        let tag = crypt.compute_auth_tag(&self.signed_bytes()?);
        self.signature = Some(hex::encode(tag));
        Ok(())
    }

    /// Check the manifest signature against `crypt`.
    pub fn verify_signature(&self, crypt: &CryptConfig) -> Result<()> {
        let Some(sig) = &self.signature else {
            bail!("manifest is not signed");
        };
        let expected = hex::encode(crypt.compute_auth_tag(&self.signed_bytes()?));
        if &expected != sig {
            bail!("manifest signature does not match: wrong key or modified snapshot");
        }
        Ok(())
    }

    pub fn lookup(&self, filename: &str) -> Option<&FileInfo> {
        self.files.iter().find(|f| f.filename == filename)
    }
}

/// Canonical JSON like `proxmox_serde::json::to_canonical_json`: object keys
/// sorted, no whitespace.
fn canonical_json(value: &serde_json::Value, out: &mut String) -> Result<()> {
    use serde_json::Value;
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (i, k) in keys.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(k)?);
                out.push(':');
                canonical_json(&map[*k], out)?;
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                canonical_json(item, out)?;
            }
            out.push(']');
        }
        other => out.push_str(&serde_json::to_string(other)?),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_shape() {
        let mut m = Manifest::new("host", "pc1", 1_700_000_000);
        m.add_file("root.pxar.didx", 42, [0xab; 32]);
        let v = serde_json::to_value(&m).unwrap();
        assert_eq!(v["backup-type"], "host");
        assert_eq!(v["files"][0]["crypt-mode"], "none");
        assert_eq!(v["files"][0]["csum"], "ab".repeat(32));
        assert!(v["signature"].is_null());
        let back: Manifest = serde_json::from_value(v).unwrap();
        assert_eq!(back.files[0].size, 42);
    }

    #[test]
    fn sign_and_verify() {
        let key = CryptConfig::new(crate::crypt::random_key());
        let mut m = Manifest::new("host", "pc1", 1_700_000_000);
        m.add_file_mode("root.pxar.didx", 42, [1; 32], true);
        m.sign(&key).unwrap();
        assert_eq!(m.key_fingerprint().unwrap(), key.fingerprint());
        assert_eq!(m.files[0].crypt_mode, "encrypt");
        m.verify_signature(&key).unwrap();
        assert!(m.verify_signature(&CryptConfig::new(crate::crypt::random_key())).is_err());
        // survives a JSON round trip
        let back: Manifest = serde_json::from_slice(&serde_json::to_vec(&m).unwrap()).unwrap();
        back.verify_signature(&key).unwrap();
        // any change to the signed part is detected, the unprotected part is not signed
        let mut tampered = back.clone();
        tampered.files[0].size += 1;
        assert!(tampered.verify_signature(&key).is_err());
        let mut other = back;
        other.unprotected["note"] = "x".into();
        other.verify_signature(&key).unwrap();
    }

    #[test]
    fn canonical_is_sorted_and_compact() {
        let v = serde_json::json!({"b": [1, {"z": 1, "a": "x"}], "a": null});
        let mut s = String::new();
        canonical_json(&v, &mut s).unwrap();
        assert_eq!(s, r#"{"a":null,"b":[1,{"a":"x","z":1}]}"#);
    }
}
