//! PBS DataBlob encoding (`magic[8] | crc32_le[4] | payload`).
//!
//! Format constants from the Proxmox Backup Server file format documentation.

use anyhow::{Result, bail};
use sha2::{Digest, Sha256};

use crate::crypt::{CryptConfig, IV_LEN, TAG_LEN};

pub const UNCOMPRESSED_BLOB_MAGIC_1_0: [u8; 8] = [66, 171, 56, 7, 190, 131, 112, 161];
pub const COMPRESSED_BLOB_MAGIC_1_0: [u8; 8] = [49, 185, 88, 66, 111, 182, 163, 127];
pub const ENCRYPTED_BLOB_MAGIC_1_0: [u8; 8] = [123, 103, 133, 190, 34, 45, 76, 240];
pub const ENCR_COMPR_BLOB_MAGIC_1_0: [u8; 8] = [230, 89, 27, 191, 11, 191, 216, 11];

const HEADER_LEN: usize = 12;
const ENC_HEADER_LEN: usize = HEADER_LEN + IV_LEN + TAG_LEN;
/// Server-side limit on the raw (uncompressed) chunk size.
pub const MAX_CHUNK_SIZE: usize = 16 * 1024 * 1024;
const MAX_BLOB_SIZE: usize = 128 * 1024 * 1024;

/// SHA-256 digest of plain (unencrypted) chunk data, as used by PBS to identify chunks.
pub fn chunk_digest(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

fn compress_payload(data: &[u8], compress: bool) -> (Vec<u8>, bool) {
    if compress && !data.is_empty() {
        // Level 1 like proxmox-backup-client: fast, good enough with dedup.
        if let Ok(comp) = zstd::bulk::compress(data, 1) {
            if comp.len() <= data.len() {
                return (comp, true);
            }
        }
    }
    (data.to_vec(), false)
}

/// Encode `data` as an unencrypted DataBlob, zstd-compressed if that makes it smaller.
pub fn encode(data: &[u8], compress: bool) -> Result<Vec<u8>> {
    encode_with(data, compress, None)
}

/// Encode `data` as a DataBlob. With `crypt` the (compressed) payload is
/// encrypted: `magic | crc32(ciphertext) | iv | tag | ciphertext`.
pub fn encode_with(data: &[u8], compress: bool, crypt: Option<&CryptConfig>) -> Result<Vec<u8>> {
    if data.len() > MAX_BLOB_SIZE {
        bail!("data blob too large ({} bytes)", data.len());
    }
    let (payload, compressed) = compress_payload(data, compress);

    let Some(crypt) = crypt else {
        let mut out = Vec::with_capacity(HEADER_LEN + payload.len());
        out.extend_from_slice(if compressed { &COMPRESSED_BLOB_MAGIC_1_0 } else { &UNCOMPRESSED_BLOB_MAGIC_1_0 });
        out.extend_from_slice(&crc32fast::hash(&payload).to_le_bytes());
        out.extend_from_slice(&payload);
        return Ok(out);
    };

    let (iv, tag, ct) = crypt.encrypt(&payload)?;
    let mut out = Vec::with_capacity(ENC_HEADER_LEN + ct.len());
    out.extend_from_slice(if compressed { &ENCR_COMPR_BLOB_MAGIC_1_0 } else { &ENCRYPTED_BLOB_MAGIC_1_0 });
    out.extend_from_slice(&crc32fast::hash(&ct).to_le_bytes());
    out.extend_from_slice(&iv);
    out.extend_from_slice(&tag);
    out.extend_from_slice(&ct);
    Ok(out)
}

/// Whether the raw blob is encrypted (by its magic number).
pub fn is_encrypted(raw: &[u8]) -> bool {
    raw.len() >= 8 && (raw[0..8] == ENCRYPTED_BLOB_MAGIC_1_0 || raw[0..8] == ENCR_COMPR_BLOB_MAGIC_1_0)
}

/// Decode an unencrypted DataBlob, verifying its CRC.
pub fn decode(raw: &[u8]) -> Result<Vec<u8>> {
    decode_with(raw, None)
}

/// Decode a DataBlob, decrypting it when needed.
pub fn decode_with(raw: &[u8], crypt: Option<&CryptConfig>) -> Result<Vec<u8>> {
    if raw.len() < HEADER_LEN {
        bail!("blob too short");
    }
    let magic: [u8; 8] = raw[0..8].try_into().unwrap();
    let crc = u32::from_le_bytes(raw[8..12].try_into().unwrap());
    match magic {
        UNCOMPRESSED_BLOB_MAGIC_1_0 | COMPRESSED_BLOB_MAGIC_1_0 => {
            if crc32fast::hash(&raw[HEADER_LEN..]) != crc {
                bail!("blob has wrong CRC checksum");
            }
            if magic == COMPRESSED_BLOB_MAGIC_1_0 {
                Ok(zstd::bulk::decompress(&raw[HEADER_LEN..], MAX_BLOB_SIZE)?)
            } else {
                Ok(raw[HEADER_LEN..].to_vec())
            }
        }
        ENCRYPTED_BLOB_MAGIC_1_0 | ENCR_COMPR_BLOB_MAGIC_1_0 => {
            let Some(crypt) = crypt else {
                bail!("blob is encrypted: an encryption key is needed");
            };
            if raw.len() < ENC_HEADER_LEN {
                bail!("encrypted blob too short");
            }
            if crc32fast::hash(&raw[ENC_HEADER_LEN..]) != crc {
                bail!("blob has wrong CRC checksum");
            }
            let iv: [u8; IV_LEN] = raw[HEADER_LEN..HEADER_LEN + IV_LEN].try_into().unwrap();
            let tag: [u8; TAG_LEN] = raw[HEADER_LEN + IV_LEN..ENC_HEADER_LEN].try_into().unwrap();
            let plain = crypt.decrypt(&iv, &tag, &raw[ENC_HEADER_LEN..])?;
            if magic == ENCR_COMPR_BLOB_MAGIC_1_0 {
                Ok(zstd::bulk::decompress(&plain, MAX_BLOB_SIZE)?)
            } else {
                Ok(plain)
            }
        }
        _ => bail!("invalid blob magic"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_compressible() {
        let data = vec![7u8; 100_000];
        let blob = encode(&data, true).unwrap();
        assert_eq!(&blob[0..8], &COMPRESSED_BLOB_MAGIC_1_0);
        assert!(blob.len() < 1000);
        assert_eq!(decode(&blob).unwrap(), data);
    }

    #[test]
    fn roundtrip_incompressible() {
        // pseudo random bytes
        let mut x: u32 = 12345;
        let data: Vec<u8> = (0..10_000)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect();
        let blob = encode(&data, true).unwrap();
        assert_eq!(&blob[0..8], &UNCOMPRESSED_BLOB_MAGIC_1_0);
        assert_eq!(blob.len(), data.len() + 12);
        assert_eq!(decode(&blob).unwrap(), data);
    }

    #[test]
    fn crc_detects_corruption() {
        let mut blob = encode(b"hello world", false).unwrap();
        let last = blob.len() - 1;
        blob[last] ^= 1;
        assert!(decode(&blob).is_err());
    }

    #[test]
    fn encrypted_roundtrip() {
        let key = CryptConfig::new(crate::crypt::random_key());
        for data in [vec![5u8; 50_000], b"short".to_vec(), Vec::new()] {
            let blob = encode_with(&data, true, Some(&key)).unwrap();
            assert!(is_encrypted(&blob));
            assert_eq!(decode_with(&blob, Some(&key)).unwrap(), data);
            assert!(decode(&blob).is_err(), "plain decode must refuse encrypted blobs");
            assert!(decode_with(&blob, Some(&CryptConfig::new(crate::crypt::random_key()))).is_err());
        }
        let blob = encode_with(&vec![5u8; 50_000], true, Some(&key)).unwrap();
        assert_eq!(&blob[0..8], &ENCR_COMPR_BLOB_MAGIC_1_0);
        assert!(blob.len() < 1000);
        // the CRC covers only the ciphertext, like the PBS server expects
        let crc = u32::from_le_bytes(blob[8..12].try_into().unwrap());
        assert_eq!(crc, crc32fast::hash(&blob[44..]));
    }

    #[test]
    fn encrypted_corruption_detected() {
        let key = CryptConfig::new(crate::crypt::random_key());
        let mut blob = encode_with(b"hello world, hello world", false, Some(&key)).unwrap();
        let last = blob.len() - 1;
        blob[last] ^= 1;
        assert!(decode_with(&blob, Some(&key)).is_err());
    }

    #[test]
    fn empty() {
        let blob = encode(b"", true).unwrap();
        assert_eq!(blob.len(), 12);
        assert_eq!(decode(&blob).unwrap(), b"");
    }
}
