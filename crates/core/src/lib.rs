//! soloplay-core: everything that isn't UI. Shared by the TUI (and a future GUI).

pub mod daemon;
pub mod model;
pub mod session;

pub use daemon::DaemonConfig;
pub use model::*;
pub use session::Session;
