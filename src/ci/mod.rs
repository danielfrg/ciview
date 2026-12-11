//! The CI model and everything computed from it, free of the framework's HTTP layer: the
//! overview, the snapshot store, the collection of runs and of runners.

mod branch;
mod collector;
pub mod config;
mod duration;
mod overview;
mod refresh;
mod runners;
mod store;
mod time;
mod types;

pub use branch::matches_branch_scope;
pub use collector::{Collector, Scope};
pub use config::Config;
pub use duration::parse_duration;
pub use overview::{Viewer, stable_key};
pub use refresh::{Coordinator, Settings, SourceSettings};
pub use runners::parse_runner_scope;
pub use store::Memory;
pub use time::{Time, lenient, timestamp};
pub use types::*;
