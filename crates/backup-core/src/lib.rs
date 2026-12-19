//! Backup engine: file walking, pxar encoding, encryption keys, upload orchestration
//! and (on Linux) btrfs snapshots of DSM shared folders.

pub mod catalog;
pub mod encode;
pub mod exclude;
pub mod job;
pub mod keycli;
pub mod keystore;
#[cfg(target_os = "linux")]
pub mod shares;
#[cfg(target_os = "linux")]
pub mod snapshot;
#[cfg(not(target_os = "linux"))]
#[path = "snapshot_stub.rs"]
pub mod snapshot;

pub use job::{BACKUP_TYPE, JobOutcome, run_backup};
