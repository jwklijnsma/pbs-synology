//! Shared types for the PBS Agent for Synology (daemon, CLI and DSM web API).

pub mod config;
#[cfg(unix)]
pub mod ipc;
pub mod paths;
pub mod schedule;
pub mod secret;
pub mod state;
pub mod util;
pub mod util_fs;

pub const APP_NAME: &str = "PBS Agent for Synology";
pub const PACKAGE_NAME: &str = "PBSAgent";
/// Release version. CI sets `PBS_AGENT_VERSION` from the git tag (`v0.1.3` ->
/// `0.1.3`) so the binary, the DSM package and the release agree; local builds
/// fall back to the crate version.
pub const VERSION: &str = match option_env!("PBS_AGENT_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};
