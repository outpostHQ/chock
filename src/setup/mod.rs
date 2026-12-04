//! Putting chock into a project and keeping it there: what `init` installs and writes, the hooks
//! and agent files that run the gates where changes are made, and `doctor`, which checks both.

pub mod agents;
pub mod doctor;
pub mod downloads;
pub mod hooks;
pub mod init;
pub(crate) mod merge;
pub mod miri;
pub mod mutest;
pub mod pins;
pub mod sha256;
#[cfg(test)]
pub(crate) mod testing;
pub mod version;

/// The name of each registered gate that `keep` holds for, in the order of the registry.
pub(crate) fn gate_names(keep: impl Fn(&crate::run::Gate) -> bool) -> Vec<&'static str> {
    crate::gates::registry()
        .iter()
        .filter(|gate| keep(gate))
        .map(|gate| gate.name)
        .collect()
}
