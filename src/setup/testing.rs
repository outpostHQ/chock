//! What the tests of `setup` share.

use std::path::Path;

use crate::testdir::Scratch;

/// Sets the permission bits of `path`, as `chmod` does.
#[cfg(unix)]
pub(crate) fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// Writes `theirs`, which is not UTF-8, at `path` and asserts `refuse` names that file unreadable
/// and leaves it byte for byte as it was. Read as empty, it was rewritten with only chock's lines.
pub(crate) fn left_unread<T: std::fmt::Debug>(
    path: &Path,
    theirs: &[u8],
    refuse: impl FnOnce() -> Result<T, crate::setup::init::Error>,
) {
    std::fs::write(path, theirs).unwrap();
    let refused = refuse();
    let named = path.display().to_string();
    assert!(
        matches!(&refused, Err(crate::setup::init::Error::Unreadable { path, .. }) if *path == named),
        "{refused:?}"
    );
    assert_eq!(std::fs::read(path).unwrap(), theirs);
}

/// A scratch directory that holds `files`, with its own `git init`, so a `git config` run there
/// never reaches the chock repository it sits inside.
pub(crate) fn git_repo(name: &str, files: &[(&str, &str)]) -> Scratch {
    let dir = crate::testdir::tree(name, files);
    git(&dir, &["init", "-q"]);
    dir
}

/// Runs git with `args` in `dir`, and asserts it succeeded.
pub(crate) fn git(dir: &Path, args: &[&str]) {
    let done = crate::exec::run("git", args, dir).unwrap();
    assert!(done.success(), "git {args:?}: {}", done.stderr);
}

/// A rustup that gave no answer at `stage`.
pub(crate) fn unstarted(stage: crate::exec::Stage) -> crate::exec::ExecError {
    crate::exec::ExecError {
        program: "rustup".to_string(),
        stage,
        reason: "no answer".to_string(),
        printed: None,
    }
}
