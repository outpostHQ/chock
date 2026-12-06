//! The copy of the tree that mutest runs in, outside every repository. A mutant that writes where
//! an emptied path points, or walks up to find a repository, reaches the copy and not the project.

use std::collections::BTreeSet;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

/// A copy of a project's root, and the directory above it that git does not climb into.
#[derive(Debug)]
pub(super) struct Sandbox {
    /// The copy of the project's root.
    pub(super) root: PathBuf,
    /// The directory that holds the copy, where a repository holds that: git stops below it.
    fence: Option<PathBuf>,
}

impl Sandbox {
    /// The copy of `root` under `base`, made level with `files`: each file at its bytes and time,
    /// and nothing else. The copy stays between runs, so a run copies only what changed.
    /// # Errors
    /// When the copy cannot be read or written.
    pub(super) fn level(root: &Path, files: &[String], base: &Path) -> Result<Self, String> {
        let mut hasher = std::hash::DefaultHasher::new();
        root.hash(&mut hasher);
        let fence = base.join(format!("chock-mutest-{:016x}", hasher.finish()));
        let copy = fence.join(root.file_name().unwrap_or("tree".as_ref()));
        let failed = |e: std::io::Error| format!("cannot copy the tree to {}: {e}", copy.display());
        std::fs::create_dir_all(&copy).map_err(failed)?;
        let listed: BTreeSet<PathBuf> = files.iter().map(PathBuf::from).collect();
        let held = listed.iter().flat_map(|file| file.ancestors().skip(1));
        let dirs: BTreeSet<&Path> = held.collect();
        pruned(&copy, &copy, &listed, &dirs).map_err(failed)?;
        for file in files {
            brought(&root.join(file), &copy.join(file)).map_err(failed)?;
        }
        let enclosed = crate::project::vcs::enclosing_git(&copy).is_some();
        Ok(Self {
            root: copy,
            fence: enclosed.then_some(fence),
        })
    }

    /// What a run in the copy adds to its environment: the project's own target directory, so the
    /// copy builds no dependency again, and the fence where a repository holds the copy.
    pub(super) fn environment(&self, target: &str) -> Vec<(String, String)> {
        let built = ("CARGO_TARGET_DIR".to_string(), target.to_string());
        let fenced = self.fence.as_ref().map(|fence| {
            let given = std::env::var_os(CEILING).unwrap_or_default();
            let fences = std::env::split_paths(&given).chain([fence.clone()]);
            let fences = std::env::join_paths(fences).unwrap_or_else(|_| fence.clone().into());
            (CEILING.to_string(), fences.to_string_lossy().into_owned())
        });
        [built].into_iter().chain(fenced).collect()
    }
}

/// The directories git does not climb into when it looks for a repository.
const CEILING: &str = "GIT_CEILING_DIRECTORIES";

/// Removes from `dir` in `copy` each file not `listed` and each directory that holds none.
fn pruned(
    copy: &Path,
    dir: &Path,
    listed: &BTreeSet<PathBuf>,
    dirs: &BTreeSet<&Path>,
) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let shown = path.strip_prefix(copy).unwrap_or(&path);
        let held = entry.file_type()?.is_dir();
        if held && dirs.contains(shown) {
            pruned(copy, &path, listed, dirs)?;
        } else if held {
            std::fs::remove_dir_all(&path)?;
        } else if !listed.contains(shown) {
            std::fs::remove_file(&path)?;
        }
    }
    Ok(())
}

/// `to` made the same as `from`: a file at its bytes, its permissions and its time, which cargo
/// reads to see what changed. One already the same length and time is left as it is.
fn brought(from: &Path, to: &Path) -> std::io::Result<()> {
    let Ok(meta) = from.metadata() else {
        // Tracked, but gone from the tree.
        return Ok(());
    };
    let kept = to.symlink_metadata().ok();
    let same = |held: &std::fs::Metadata| {
        held.is_file() && held.len() == meta.len() && held.modified().ok() == meta.modified().ok()
    };
    if !meta.is_file() || kept.as_ref().is_some_and(same) {
        return Ok(());
    }
    to.parent().map(std::fs::create_dir_all).transpose()?;
    if kept.is_some() {
        std::fs::remove_file(to)?;
    }
    std::fs::copy(from, to)?;
    dated(to)?.set_modified(meta.modified()?)
}

/// `file` opened so its time can be set, though its permissions keep it from being written.
#[cfg(unix)]
fn dated(file: &Path) -> std::io::Result<std::fs::File> {
    std::fs::File::open(file)
}

/// `file` opened so its time can be set, though its permissions keep it from being written.
#[cfg(windows)]
fn dated(file: &Path) -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    // FILE_WRITE_ATTRIBUTES: the time, and nothing of what the file holds.
    std::fs::File::options().access_mode(0x100).open(file)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::Sandbox;
    use crate::testdir::{make, owned, put, tree};

    fn read(dir: &Path, file: &str) -> Option<String> {
        std::fs::read_to_string(dir.join(file)).ok()
    }

    /// A mutant wrote a key and a directory into the copy and over a copied file; the tree changed
    /// one file. The next copy holds each listed file as the tree does, and nothing else.
    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot set the time of a file")]
    fn the_copy_holds_each_listed_file_as_the_tree_does_and_nothing_else() {
        let root = tree(
            "sandbox-root",
            &[("a.rs", "a"), ("src/b.rs", "b"), ("x.log", "x")],
        );
        let base = make("sandbox-base");
        let files: Vec<String> = owned(&["a.rs", "src/b.rs", "gone.rs"]);
        let first = Sandbox::level(&root, &files, &base).unwrap();
        assert_eq!(first.root.file_name(), root.file_name());
        let fence = first.root.parent().and_then(Path::file_name).unwrap();
        assert!(fence.to_string_lossy().starts_with("chock-mutest-"));
        let written = [("secret.key", "k"), ("tables/t", "t"), ("src/b.rs", "B")];
        put(&first.root, &[("a.rs", "written"), ("src/c/d.rs", "d")]);
        put(&first.root, &written);
        put(&root, &[("x.log", "y")]);
        let again = Sandbox::level(&root, &files, &base).unwrap();
        // A file of the same length and time is taken as the same: the copy keeps what it holds.
        put(&again.root, &[("src/b.rs", "X")]);
        let time = |dir: &Path, file: &str| {
            let meta = dir.join(file).metadata();
            meta.and_then(|meta| meta.modified()).ok()
        };
        super::dated(&again.root.join("src/b.rs"))
            .unwrap()
            .set_modified(time(&root, "src/b.rs").unwrap())
            .unwrap();
        let kept = Sandbox::level(&root, &files, &base).unwrap();
        assert_eq!(read(&kept.root, "src/b.rs").as_deref(), Some("X"));
        put(&again.root, &[("src/b.rs", "b")]);
        assert_eq!(again.root, first.root);
        let held = ["a.rs", "src/b.rs"].map(|file| read(&again.root, file));
        assert_eq!(held, [Some("a".to_string()), Some("b".to_string())]);
        for gone in ["secret.key", "tables", "src/c", "x.log", "gone.rs"] {
            assert!(!again.root.join(gone).exists(), "{gone}");
        }
        assert_eq!(time(&again.root, "a.rs"), time(&root, "a.rs"));
        let blocked = tree("sandbox-blocked", &[("file", "")]);
        let refused = Sandbox::level(&root, &files, &blocked.join("file")).unwrap_err();
        assert!(refused.starts_with("cannot copy the tree to"), "{refused}");
        let fenced = |sandbox: &Sandbox| sandbox.environment("t").len() == 2;
        assert!(!fenced(&again), "no repository holds the copy");
        let enclosing = crate::testdir::repo("sandbox-enclosing", &[("a", "")]);
        assert!(fenced(&Sandbox::level(&root, &files, &enclosing).unwrap()));
    }

    /// A run in the copy builds where the project builds. Git stops at a copy that a repository
    /// holds, under the caller's own fences; elsewhere only the caller's fences stand.
    #[test]
    fn a_run_in_the_copy_builds_in_the_projects_target_and_git_stops_above_it() {
        let fence = Path::new("scratch").join("chock-mutest-0");
        let walled = Sandbox {
            root: fence.join("tree"),
            fence: Some(fence.clone()),
        };
        let env = walled.environment("/p/target");
        let built = ("CARGO_TARGET_DIR".to_string(), "/p/target".to_string());
        assert_eq!(env.first(), Some(&built));
        let (name, fences) = env.get(1).unwrap();
        assert_eq!(name, "GIT_CEILING_DIRECTORIES");
        assert!(
            std::env::split_paths(fences).any(|dir| dir == fence),
            "{fences}"
        );
        let open = Sandbox {
            root: fence.join("tree"),
            fence: None,
        };
        assert_eq!(open.environment("/p/target"), [built]);
    }
}
