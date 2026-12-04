//! Gates on what cargo builds: manifests and dependencies, the release profile, features, and
//! the module tree rustc compiles.

pub mod features;
pub mod manifest;
pub mod modcheck;
pub mod placement;
pub mod profile;
pub mod supply;
pub mod toolchain;

use crate::project::workspace::{Metadata, Package};

/// What a parse of `path` found, or `None` where a file that does not parse is no fault of the
/// build: outside `src/` it may be test input, and an `include!`d fragment never stands alone.
pub(crate) fn parsed<T>(
    found: Result<T, String>,
    path: &str,
    crates: &[String],
    pulled_in: impl FnOnce() -> bool,
) -> Result<Option<T>, String> {
    match found {
        Ok(found) => Ok(Some(found)),
        Err(_) if !crate::project::is_crate_code(path, crates) || pulled_in() => Ok(None),
        Err(why) => Err(format!("{path}: {why}")),
    }
}

/// The packages of the workspace itself, not its dependencies.
pub(crate) fn members(metadata: &Metadata) -> impl Iterator<Item = &Package> {
    let members = &metadata.workspace_members;
    metadata.packages.iter().filter(|p| members.contains(&p.id))
}
