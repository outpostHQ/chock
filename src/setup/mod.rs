//! Putting chock into a project and keeping it there: what `init` installs and writes, the hooks
//! and agent files that run the gates where changes are made, and `doctor`, which checks both.

mod adoption;
pub mod agents;
pub mod doctor;
pub mod downloads;
mod fetching;
pub mod hooks;
pub mod init;
pub(crate) mod merge;
pub mod miri;
pub mod msrv;
pub mod mutest;
pub mod network;
pub mod pins;
mod repin;
pub mod sha256;
#[cfg(test)]
mod testing;
pub mod version;

/// The name of each registered gate that `keep` holds for, in the order of the registry.
pub(crate) fn gate_names(keep: impl Fn(&crate::run::Gate) -> bool) -> Vec<&'static str> {
    crate::gates::registry()
        .iter()
        .filter(|gate| keep(gate))
        .map(|gate| gate.name)
        .collect()
}
