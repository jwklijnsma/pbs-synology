//! Shared types for the PBS Agent for Synology (daemon, CLI and DSM web API).

pub mod config;
pub mod ipc;
pub mod paths;
pub mod schedule;
pub mod secret;
pub mod state;
pub mod util;
pub mod util_fs;

pub const APP_NAME: &str = "PBS Agent for Synology";
pub const PACKAGE_NAME: &str = "PBSAgent";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
