//! soloplay-core: everything that isn't UI. Shared by the TUI (and a future GUI).

pub mod auth;
pub mod config;
pub mod daemon;
pub mod install;
pub mod library;
pub mod lyrics;
pub mod model;
pub mod session;
pub mod webapi;

pub use config::Config;
pub use daemon::DaemonConfig;
pub use model::*;
pub use session::Session;
