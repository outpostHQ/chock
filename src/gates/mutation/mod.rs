//! The `mutest` mutation-testing gate: running it, watching the run, reading its results and
//! ranking its survivors.

pub mod kills;
pub(super) mod mutest;
#[cfg(target_os = "linux")]
mod progress;
mod results;
mod sandbox;
mod scope;
mod scripts;
pub mod survivors;
mod targets;
pub mod tool;
#[cfg(target_os = "linux")]
mod watch;
