//! The guard of a test's directory. The files under `tests/` read it too, as a module by its path.
#![cfg(test)]

use std::path::{Path, PathBuf};

/// Set by a person who wants to read the directory a failed test leaves. Without it nothing stays:
/// the mutation gate fails a test for each mutant it kills, and their directories filled a disk.
pub(crate) const KEEP: &str = "CHOCK_KEEP_SCRATCH";

/// A scratch directory that removes itself on drop, unless its test failed and `KEEP` is set.
#[derive(Debug)]
pub(crate) struct Scratch(pub(crate) PathBuf);

impl std::ops::Deref for Scratch {
    type Target = Path;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl AsRef<Path> for Scratch {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if !kept(std::env::var_os(KEEP).as_deref(), std::thread::panicking) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

/// Whether a directory outlives its test.
#[must_use]
pub(crate) fn kept(asked: Option<&std::ffi::OsStr>, failed: fn() -> bool) -> bool {
    asked.is_some() && failed()
}

/// Where every scratch directory goes, and where `fence` plants its trap. Fixed, not per-run:
/// `.cargo/config.toml` points `GIT_CEILING_DIRECTORIES` at this exact path.
#[must_use]
pub(crate) fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-scratch")
}

/// A fresh directory at `dir` that holds `files`.
/// # Panics
/// When a file or a directory cannot be written.
#[must_use]
pub(crate) fn holding(dir: PathBuf, files: &[(&str, &str)]) -> Scratch {
    let _ = std::fs::remove_dir_all(&dir);
    // No panic here: the test's own write fails and names the file it wanted.
    let _ = std::fs::create_dir_all(&dir);
    for (path, text) in files {
        put(&dir, path, text);
    }
    Scratch(dir)
}

/// Writes `text` at `path` under `dir`; a path that names directories gets them made.
/// # Panics
/// When a file or a directory cannot be written.
pub(crate) fn put(dir: &Path, path: &str, text: &str) {
    let at = dir.join(path);
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    std::fs::write(at, text).unwrap();
}
