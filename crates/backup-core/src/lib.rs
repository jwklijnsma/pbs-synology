//! Backup engine: btrfs snapshots, file walking, pxar encoding and upload orchestration.

pub mod catalog;
pub mod encode;
pub mod exclude;
pub mod job;
pub mod shares;
pub mod snapshot;

pub use job::{BACKUP_TYPE, JobOutcome, run_backup};
