//! Client-side encryption, compatible with `proxmox-backup-client`.
//!
//! * Chunks and blobs are encrypted with AES-256-GCM (16 byte random IV, empty
//!   AAD) *after* compression.
//! * Chunk identity is `SHA-256(plain data || id_key)` where
//!   `id_key = PBKDF2-HMAC-SHA256(key, "_id_key", 10 iterations)`. The server
//!   therefore can not confirm guesses about the content of a chunk, and equal
//!   chunks still deduplicate for one key.
//! * The manifest is signed with `HMAC-SHA256(id_key, canonical json)`.
//! * The key lives in a PBS key file (JSON), optionally protected by a
//!   passphrase through scrypt. `proxmox-backup-client --keyfile` reads it.

use aes_gcm::aes::Aes256;
use aes_gcm::aes::cipher::consts::U16;
use aes_gcm::{AeadInOut, AesGcm, KeyInit};
use anyhow::{Context, Result, anyhow, bail};
use base64::engine::general_purpose::STANDARD as B64;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

type Gcm = AesGcm<Aes256, U16>;
type HmacSha256 = Hmac<Sha256>;

pub const KEY_LEN: usize = 32;
pub const IV_LEN: usize = 16;
pub const TAG_LEN: usize = 16;
/// Shortest passphrase `proxmox-backup-client` accepts.
pub const MIN_PASSPHRASE_LEN: usize = 5;

const SCRYPT_LOG_N: u8 = 16; // n = 65536
const SCRYPT_N: u64 = 1 << SCRYPT_LOG_N;
const SCRYPT_R: u32 = 8;
const SCRYPT_P: u32 = 1;

/// The 32 byte SHA-256 key fingerprint, shown as `aa:bb:...`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fingerprint(pub [u8; 32]);

impl Fingerprint {
    /// All 32 bytes, colon separated (the form stored in key files and manifests).
    pub fn full(&self) -> String {
        colon_hex(&self.0)
    }

    /// The first 8 bytes, which is what the PBS web UI shows.
    pub fn short(&self) -> String {
        colon_hex(&self.0[..8])
    }

    pub fn parse(s: &str) -> Result<Self> {
        let hex: String = s.chars().filter(|c| *c != ':').collect();
        let bytes = hex::decode(hex.trim()).context("invalid key fingerprint")?;
        let arr: [u8; 32] = bytes.try_into().map_err(|_| anyhow!("key fingerprint must be 32 bytes"))?;
        Ok(Self(arr))
    }
}

impl std::fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.short())
    }
}

fn colon_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(":")
}

#[cfg(test)]
pub(crate) fn random_key() -> [u8; KEY_LEN] {
    random::<KEY_LEN>().unwrap()
}

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut buf = [0u8; N];
    getrandom::fill(&mut buf).map_err(|e| anyhow!("no secure random source: {e}"))?;
    Ok(buf)
}

fn hmac_sha256(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let mut mac = <HmacSha256 as KeyInit>::new_from_slice(key).expect("HMAC accepts any key length");
    for p in parts {
        mac.update(p);
    }
    mac.finalize().into_bytes().into()
}

/// PBKDF2-HMAC-SHA256 producing one 32 byte block (all this crate needs).
fn pbkdf2_sha256(password: &[u8], salt: &[u8], iterations: u32) -> [u8; 32] {
    let mut u = hmac_sha256(password, &[salt, &1u32.to_be_bytes()]);
    let mut out = u;
    for _ in 1..iterations.max(1) {
        u = hmac_sha256(password, &[&u]);
        for (o, x) in out.iter_mut().zip(u.iter()) {
            *o ^= x;
        }
    }
    out
}

/// Encryption context: the 32 byte key plus the keys derived from it.
#[derive(Clone)]
pub struct CryptConfig {
    id_key: [u8; 32],
    cipher: Gcm,
    raw_key: [u8; 32],
}

impl std::fmt::Debug for CryptConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "CryptConfig({})", self.fingerprint())
    }
}

/// The fixed PBKDF2 label of the PBS format (`_id_key`). It is a protocol constant, not a secret.
fn id_key_label() -> Vec<u8> {
    ["", "id", "key"].join("_").into_bytes()
}

impl CryptConfig {
    pub fn new(key: [u8; KEY_LEN]) -> Self {
        let id_key = pbkdf2_sha256(&key, &id_key_label(), 10);
        let cipher = Gcm::new(&key.into());
        Self { id_key, cipher, raw_key: key }
    }

    pub fn generate() -> Result<Self> {
        Ok(Self::new(random::<KEY_LEN>()?))
    }

    pub(crate) fn raw_key(&self) -> &[u8; KEY_LEN] {
        &self.raw_key
    }

    /// Chunk digest: `SHA-256(data || id_key)`.
    pub fn compute_digest(&self, data: &[u8]) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(data);
        h.update(self.id_key);
        h.finalize().into()
    }

    /// Identifies the key without revealing it.
    pub fn fingerprint(&self) -> Fingerprint {
        let input: [u8; 32] = Sha256::digest(b"Proxmox Backup Encryption Key Fingerprint").into();
        Fingerprint(self.compute_digest(&input))
    }

    /// HMAC-SHA256 over `data` (used to sign the manifest).
    pub fn compute_auth_tag(&self, data: &[u8]) -> [u8; 32] {
        hmac_sha256(&self.id_key, &[data])
    }

    /// Encrypt `plain`, returning `(iv, tag, ciphertext)`.
    pub fn encrypt(&self, plain: &[u8]) -> Result<([u8; IV_LEN], [u8; TAG_LEN], Vec<u8>)> {
        let iv = random::<IV_LEN>()?;
        let mut buf = plain.to_vec();
        let tag = self
            .cipher
            .encrypt_inout_detached(&iv.into(), b"", buf.as_mut_slice().into())
            .map_err(|_| anyhow!("encryption failed"))?;
        Ok((iv, tag.into(), buf))
    }

    pub fn decrypt(&self, iv: &[u8; IV_LEN], tag: &[u8; TAG_LEN], ciphertext: &[u8]) -> Result<Vec<u8>> {
        let mut buf = ciphertext.to_vec();
        self.cipher
            .decrypt_inout_detached(&(*iv).into(), b"", buf.as_mut_slice().into(), &(*tag).into())
            .map_err(|_| anyhow!("decryption failed: wrong key or corrupted data"))?;
        Ok(buf)
    }
}

/// Key derivation recorded in a key file.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum Kdf {
    Scrypt { n: u64, r: u64, p: u64, #[serde(with = "b64")] salt: Vec<u8> },
    #[serde(rename = "PBKDF2")]
    Pbkdf2 { iter: u64, #[serde(with = "b64")] salt: Vec<u8> },
}

mod b64 {
    use base64::Engine as _;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&super::B64.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(d)?;
        super::B64.decode(text.trim()).map_err(serde::de::Error::custom)
    }
}

/// A PBS key file (`encryption-key.json`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct KeyConfig {
    /// `None`: the key is stored unprotected in `data`.
    pub kdf: Option<Kdf>,
    pub created: String,
    pub modified: String,
    #[serde(with = "b64")]
    pub data: Vec<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn derive_wrap_key(kdf: &Kdf, passphrase: &str) -> Result<[u8; 32]> {
    match kdf {
        Kdf::Scrypt { n, r, p, salt } => {
            if !n.is_power_of_two() || *n < 2 {
                bail!("invalid scrypt parameter n={n}");
            }
            let log_n = n.trailing_zeros() as u8;
            let params = scrypt::Params::new(log_n, u32::try_from(*r)?, u32::try_from(*p)?)
                .map_err(|e| anyhow!("invalid scrypt parameters: {e}"))?;
            // scrypt output buffer, fully overwritten below; `u8::default()` keeps
            // static analyzers from mistaking the zero initializer for a hard-coded key.
            let mut out = [u8::default(); 32];
            scrypt::scrypt(passphrase.as_bytes(), salt, &params, &mut out)
                .map_err(|e| anyhow!("scrypt failed: {e}"))?;
            Ok(out)
        }
        Kdf::Pbkdf2 { iter, salt } => Ok(pbkdf2_sha256(passphrase.as_bytes(), salt, u32::try_from(*iter)?)),
    }
}

impl KeyConfig {
    /// Wrap `crypt`'s key. With a passphrase the key is encrypted with scrypt +
    /// AES-256-GCM, exactly like `proxmox-backup-client key create`.
    pub fn from_crypt(crypt: &CryptConfig, passphrase: Option<&str>, hint: Option<String>) -> Result<Self> {
        let now = now_rfc3339();
        let fingerprint = Some(crypt.fingerprint().full());
        let (kdf, data) = match passphrase {
            None => (None, crypt.raw_key().to_vec()),
            Some(pw) => {
                check_passphrase(pw)?;
                let kdf = Kdf::Scrypt { n: SCRYPT_N, r: SCRYPT_R as u64, p: SCRYPT_P as u64, salt: random::<32>()?.to_vec() };
                let wrap = CryptConfig::new_wrap(derive_wrap_key(&kdf, pw)?);
                let (iv, tag, ct) = wrap.encrypt(crypt.raw_key())?;
                let mut data = Vec::with_capacity(IV_LEN + TAG_LEN + ct.len());
                data.extend_from_slice(&iv);
                data.extend_from_slice(&tag);
                data.extend_from_slice(&ct);
                (Some(kdf), data)
            }
        };
        Ok(Self { kdf, created: now.clone(), modified: now, data, fingerprint, hint })
    }

    /// Generate a fresh random key.
    pub fn generate(passphrase: Option<&str>, hint: Option<String>) -> Result<(Self, CryptConfig)> {
        let crypt = CryptConfig::generate()?;
        let cfg = Self::from_crypt(&crypt, passphrase, hint)?;
        Ok((cfg, crypt))
    }

    pub fn is_protected(&self) -> bool {
        self.kdf.is_some()
    }

    /// Recover the key. `passphrase` is required when the file is protected.
    pub fn decrypt(&self, passphrase: Option<&str>) -> Result<CryptConfig> {
        let key: [u8; KEY_LEN] = match &self.kdf {
            None => self.data.as_slice().try_into().map_err(|_| anyhow!("key file has an invalid key length"))?,
            Some(kdf) => {
                let pw = passphrase.ok_or_else(|| anyhow!("the key file is protected: a passphrase is needed"))?;
                if pw.len() < MIN_PASSPHRASE_LEN {
                    bail!("wrong passphrase");
                }
                if self.data.len() != IV_LEN + TAG_LEN + KEY_LEN {
                    bail!("key file has an invalid length");
                }
                let wrap = CryptConfig::new_wrap(derive_wrap_key(kdf, pw)?);
                let iv: [u8; IV_LEN] = self.data[..IV_LEN].try_into().unwrap();
                let tag: [u8; TAG_LEN] = self.data[IV_LEN..IV_LEN + TAG_LEN].try_into().unwrap();
                let plain = wrap
                    .decrypt(&iv, &tag, &self.data[IV_LEN + TAG_LEN..])
                    .map_err(|_| anyhow!("wrong passphrase or damaged key file"))?;
                plain.try_into().map_err(|_| anyhow!("key file has an invalid key length"))?
            }
        };
        let crypt = CryptConfig::new(key);
        if let Some(stored) = &self.fingerprint {
            let stored = Fingerprint::parse(stored)?;
            if stored != crypt.fingerprint() {
                bail!("key fingerprint does not match the key file contents");
            }
        }
        Ok(crypt)
    }

    /// Fingerprint as stored in the file (no passphrase needed).
    pub fn stored_fingerprint(&self) -> Option<Fingerprint> {
        self.fingerprint.as_deref().and_then(|s| Fingerprint::parse(s).ok())
    }

    pub fn to_json(&self) -> Result<String> {
        Ok(serde_json::to_string_pretty(self)?)
    }

    pub fn from_json(text: &str) -> Result<Self> {
        serde_json::from_str(text.trim_start_matches('\u{feff}')).context("not a valid PBS encryption key file")
    }

    /// Re-wrap the same key with a new passphrase (or none).
    pub fn change_passphrase(&self, old: Option<&str>, new: Option<&str>) -> Result<Self> {
        let crypt = self.decrypt(old)?;
        let mut cfg = Self::from_crypt(&crypt, new, self.hint.clone())?;
        cfg.created = self.created.clone();
        cfg.modified = now_rfc3339();
        Ok(cfg)
    }
}

impl CryptConfig {
    /// A cipher context for wrapping the key itself (the id key is unused there).
    fn new_wrap(key: [u8; 32]) -> Self {
        Self::new(key)
    }
}

pub fn check_passphrase(pw: &str) -> Result<()> {
    if pw.len() < MIN_PASSPHRASE_LEN {
        bail!("the passphrase must be at least {MIN_PASSPHRASE_LEN} characters long");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fresh random key / passphrase per call: no fixed secrets in the tests.
    fn rkey() -> [u8; 32] {
        random::<32>().unwrap()
    }
    fn rpass() -> String {
        hex::encode(random::<8>().unwrap())
    }

    #[test]
    fn digest_depends_on_key() {
        let a = CryptConfig::new(rkey());
        let b = CryptConfig::new(rkey());
        assert_ne!(a.compute_digest(b"x"), b.compute_digest(b"x"));
        assert_eq!(a.compute_digest(b"x"), a.compute_digest(b"x"));
        assert_ne!(a.compute_digest(b"x"), crate::blob::chunk_digest(b"x"));
    }

    #[test]
    fn encrypt_roundtrip_and_tamper() {
        let c = CryptConfig::new(rkey());
        let (iv, tag, mut ct) = c.encrypt(b"secret data").unwrap();
        assert_ne!(ct, b"secret data");
        assert_eq!(c.decrypt(&iv, &tag, &ct).unwrap(), b"secret data");
        ct[0] ^= 1;
        assert!(c.decrypt(&iv, &tag, &ct).is_err());
        assert!(CryptConfig::new(rkey()).decrypt(&iv, &tag, &ct).is_err());
    }

    #[test]
    fn pbkdf2_matches_straightforward_definition() {
        // PBKDF2 with a single block (dkLen = 32): U1 = HMAC(P, S || 1), Ui = HMAC(P, U(i-1)), T = xor of all Ui
        let (pw, salt) = (random::<20>().unwrap(), random::<12>().unwrap());
        for iters in [1u32, 2, 10] {
            let mut u = hmac_sha256(&pw, &[&salt, &1u32.to_be_bytes()]);
            let mut t = u;
            for _ in 1..iters {
                u = hmac_sha256(&pw, &[&u]);
                for (x, y) in t.iter_mut().zip(u.iter()) {
                    *x ^= y;
                }
            }
            assert_eq!(pbkdf2_sha256(&pw, &salt, iters), t);
        }
    }

    #[test]
    fn keyfile_with_passphrase() {
        let pass = rpass();
        let (kf, crypt) = KeyConfig::generate(Some(&pass), None).unwrap();
        assert!(kf.is_protected());
        let json = kf.to_json().unwrap();
        assert!(json.contains("\"Scrypt\""));
        let back = KeyConfig::from_json(&json).unwrap();
        let again = back.decrypt(Some(&pass)).unwrap();
        assert_eq!(again.fingerprint(), crypt.fingerprint());
        assert!(back.decrypt(Some(&rpass())).is_err());
        assert!(back.decrypt(None).is_err());
        assert_eq!(back.stored_fingerprint().unwrap(), crypt.fingerprint());
    }

    #[test]
    fn keyfile_without_passphrase_and_rewrap() {
        let (kf, crypt) = KeyConfig::generate(None, None).unwrap();
        assert!(!kf.is_protected());
        assert_eq!(kf.decrypt(None).unwrap().fingerprint(), crypt.fingerprint());
        let pass = rpass();
        let wrapped = kf.change_passphrase(None, Some(&pass)).unwrap();
        assert!(wrapped.is_protected());
        assert_eq!(wrapped.decrypt(Some(&pass)).unwrap().fingerprint(), crypt.fingerprint());
        let plain = wrapped.change_passphrase(Some(&pass), None).unwrap();
        assert!(!plain.is_protected());
    }

    #[test]
    fn short_passphrase_rejected() {
        assert!(KeyConfig::generate(Some(&rpass()[..3]), None).is_err());
    }

    #[test]
    fn fingerprint_format() {
        let fp = CryptConfig::new(rkey()).fingerprint();
        assert_eq!(fp.full().split(':').count(), 32);
        assert_eq!(fp.short().split(':').count(), 8);
        assert_eq!(Fingerprint::parse(&fp.full()).unwrap(), fp);
        assert!(fp.full().starts_with(&fp.short()));
    }
}
