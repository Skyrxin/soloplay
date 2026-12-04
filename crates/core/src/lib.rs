//! soloplay-core: everything that isn't UI. Shared by the TUI (and a future GUI).

pub mod auth;
pub mod config;
pub mod daemon;
pub mod install;
pub mod model;
pub mod session;

pub use config::Config;
pub use daemon::DaemonConfig;
pub use model::*;
pub use session::Session;
