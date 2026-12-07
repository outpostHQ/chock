//! The project tree: its root, found by `Cargo.toml` rather than by layout, and its files.

pub mod config;
pub mod document;
pub mod places;
pub mod release;
pub(crate) mod toml;
pub mod vcs;
pub mod workspace;

// Named, not `as _`: mutest's flattened harness drops anonymous trait imports.
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

/// The file, at the project root, that pins the version of each tool the gates run.
pub const PIN_FILE: &str = "tool-versions.env";
/// The manifest whose directory is a project root.
pub const MANIFEST: &str = "Cargo.toml";

/// The nearest ancestor of `start` holding a `Cargo.toml`, `start` included.
#[must_use]
pub fn find(start: &Path) -> Option<PathBuf> {
    find_with(start, &|p| p.is_file())
}

/// The directory chock was started in.
/// # Errors
/// When the system cannot say it, as when the directory was removed.
pub fn current_dir() -> Result<PathBuf, String> {
    std::env::current_dir().map_err(|e| format!("cannot read the current directory: {e}"))
}

/// The project around the current directory: the nearest `Cargo.toml` at or above it.
/// # Errors
/// When the current directory does not read, or no `Cargo.toml` is at or above it.
pub fn here() -> Result<PathBuf, String> {
    find(&current_dir()?).ok_or_else(|| {
        "no Cargo.toml here or in any parent — chock runs inside a Rust project".into()
    })
}

/// `find`, with the existence test injected so the walk can be tested without a filesystem.
#[must_use]
pub fn find_with(start: &Path, exists: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
    start
        .ancestors()
        .find(|dir| exists(&dir.join(MANIFEST)))
        .map(Path::to_path_buf)
}

/// A path as the baseline spells it: relative to the root with forward slashes, so a key matches
/// on every machine.
#[must_use]
pub fn relative(root: &Path, path: &Path) -> String {
    let Ok(shown) = path.strip_prefix(root) else {
        // Not under the root: shown as itself, and refused by `unportable` where committed.
        return path.to_string_lossy().replace('\\', "/");
    };
    lexically(shown)
}

/// A hash of the bytes of each file that `paths` name from the root, or hold when a path is a
/// directory; a path that names nothing adds nothing. Two calls compare within one process.
#[must_use]
pub fn contents(root: &Path, paths: &[String]) -> std::collections::BTreeMap<String, u64> {
    let mut found = std::collections::BTreeMap::new();
    let mut left: Vec<PathBuf> = paths.iter().map(|path| root.join(path)).collect();
    // A link is never entered, so a loop of links ends.
    while let Some(path) = left.pop() {
        let meta = path.symlink_metadata();
        if meta.as_ref().is_ok_and(std::fs::Metadata::is_dir) {
            let entries = std::fs::read_dir(&path).into_iter().flatten().flatten();
            left.extend(entries.map(|entry| entry.path()));
        } else if meta.is_ok() {
            let mut hasher = std::hash::DefaultHasher::new();
            std::fs::read(&path).unwrap_or_default().hash(&mut hasher);
            found.insert(relative(root, &path), hasher.finish());
        }
    }
    found
}

/// The keys whose values differ between two maps, a key that only one holds included, in order.
#[must_use]
pub fn differing<V: PartialEq>(
    before: &std::collections::BTreeMap<String, V>,
    after: &std::collections::BTreeMap<String, V>,
) -> Vec<String> {
    let keys: std::collections::BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    keys.into_iter()
        .filter(|key| before.get(*key) != after.get(*key))
        .cloned()
        .collect()
}

/// Resolves each `..` against the part before it, as a `#[path = "../x.rs"]` module needs.
fn lexically(shown: &Path) -> String {
    let mut parts: Vec<std::borrow::Cow<'_, str>> = Vec::new();
    for component in shown.components() {
        let back = parts.last().is_some_and(|last| last != "..");
        if back && component == std::path::Component::ParentDir {
            parts.pop();
        } else {
            parts.push(component.as_os_str().to_string_lossy());
        }
    }
    parts.join("/")
}

/// The file a root-relative path names, if it lies inside the tree; a `#[path]` can point anywhere.
#[must_use]
pub fn in_tree(root: &Path, shown: &str) -> Option<PathBuf> {
    let path = root.join(shown).canonicalize().ok()?;
    path.starts_with(root.canonicalize().ok()?).then_some(path)
}

/// The first key naming one machine's filesystem, which could never match in another checkout.
#[must_use]
pub fn unportable<'a>(mut keys: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    keys.find(|key| {
        let windows_drive = || {
            let mut chars = key.chars();
            chars.next().is_some_and(char::is_alphabetic)
                && chars.next() == Some(':')
                && matches!(chars.next(), Some('/' | '\\'))
        };
        key.starts_with('/') || key.starts_with('\\') || key.contains("../") || windows_drive()
    })
}

/// `cargo metadata --no-deps` for the workspace. It omits `[profile]` and `[lints]`.
/// # Errors
/// When cargo cannot run, or fails.
pub fn metadata(root: &Path) -> Result<String, String> {
    cargo_metadata(root, "--no-deps", "failed, so nothing was read")
}

/// What `cargo metadata` with `flag` prints, or what it could not do and cargo's own reason.
fn cargo_metadata(root: &Path, flag: &str, failed: &str) -> Result<String, String> {
    let args = ["metadata", flag, "--format-version", "1"];
    let out = crate::exec::run("cargo", &args, root).map_err(|e| e.to_string())?;
    if out.success() {
        return Ok(out.stdout);
    }
    Err(format!("cargo metadata {failed}: {}", cargo_failure(&out)))
}

/// cargo's failure headline plus each `Caused by:`; the headline rarely names what is missing.
fn cargo_failure(out: &crate::exec::Output) -> String {
    let causes: Vec<&str> = out
        .stderr
        .split("Caused by:")
        .skip(1)
        .filter_map(|chunk| chunk.lines().map(str::trim).find(|line| !line.is_empty()))
        .collect();
    if causes.is_empty() {
        return out.why_it_failed().to_string();
    }
    format!("{}: {}", out.why_it_failed(), causes.join(": "))
}

/// The whole resolved dependency graph, with `--all-features` so feature-gated dependencies count.
/// # Errors
/// When cargo cannot run, or cannot resolve the graph.
pub fn resolved(root: &Path) -> Result<String, String> {
    cargo_metadata(
        root,
        "--all-features",
        "could not resolve the dependency graph",
    )
}

/// A compile-fail fixture: a `.rs` file with the `.stderr` its harness compares against beside it.
#[must_use]
pub fn is_compile_fail_fixture(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "rs") && path.with_extension("stderr").is_file()
}

/// Whether the file `name` is a manifest or a Rust source.
pub fn is_manifest_or_rust(name: &str) -> bool {
    name == "Cargo.toml" || Path::new(name).extension().is_some_and(|ext| ext == "rs")
}

/// Directories no gate looks inside. Matched by name at any depth, so only names never used for
/// a project's own source; cargo's `target` is [`BUILD_DIR`], since a module can take that name.
pub const SKIPPED: [&str; 11] = [
    // What a version control system, a build tool or an editor keeps for itself.
    ".git",
    ".jj",
    ".hg",
    ".svn",
    ".outpost",
    "node_modules",
    ".chock",
    ".claude",
    ".cursor",
    // Somebody else's code, kept here to build against.
    "vendor",
    "third_party",
];

/// The directory cargo builds into. No gate looks inside one, except under `src`, where a directory
/// of that name holds the files of a module named `target`.
pub const BUILD_DIR: &str = "target";

/// Whether directories, from the root down, pass through a build directory: a [`BUILD_DIR`] that no
/// `src` directory holds.
#[must_use]
pub fn through_build_dir<'a>(dirs: impl IntoIterator<Item = &'a str>) -> bool {
    dirs.into_iter()
        .find(|dir| *dir == "src" || *dir == BUILD_DIR)
        .is_some_and(|dir| dir == BUILD_DIR)
}

/// Whether a file, by its `/`-separated path from the root, lies inside a build directory.
#[must_use]
pub fn in_build_dir(shown: &str) -> bool {
    let dirs = shown.rsplit_once('/').map_or("", |(dirs, _)| dirs);
    through_build_dir(dirs.split('/'))
}

/// Directories holding somebody else's source, kept to test a tool against.
pub const FIXTURE_DIRS: [&str; 2] = ["fixtures", "testdata"];

/// Files chock's own gates write. Walked, since `coverage` reads one, but left out of the digest.
pub const PRODUCED: [&str; 1] = ["lcov.info"];

/// The marker file of a build cache; cargo writes one in each target directory it creates.
const CACHE_MARKER: &str = "CACHEDIR.TAG";

/// Whether this directory says it holds generated files rather than anybody's source.
#[must_use]
pub fn is_build_cache(dir: &Path) -> bool {
    dir.join(CACHE_MARKER).is_file()
}

/// Whether this directory is a repository of its own: a clone, a submodule or a worktree, whose
/// `.git` is a directory or a file. Its own gates judge it, so the walk leaves it alone.
#[must_use]
pub fn is_other_repository(dir: &Path) -> bool {
    dir.join(".git").exists()
}

/// The directories a project's own `.gitignore` names, which `SKIPPED` cannot know.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Ignored {
    /// `/name`, which git anchors to the directory holding the `.gitignore`.
    anchored: std::collections::BTreeSet<String>,
    /// `name`, which git matches at any depth because the pattern holds no slash.
    named: std::collections::BTreeSet<String>,
}

impl Ignored {
    /// Whether the project said it ignores this directory. `shown` is the path relative to the root.
    #[must_use]
    pub fn holds(&self, shown: &str, name: &str) -> bool {
        self.named.contains(name) || self.anchored.contains(shown)
    }
}

/// The simple directory patterns in a `.gitignore`: one component, no glob, no negation. Any other
/// pattern is passed over, so its directory is still walked.
#[must_use]
pub fn ignored_dirs(text: &str) -> Ignored {
    let mut held = Ignored::default();
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') || line.starts_with('!') {
            continue;
        }
        if line.contains(['*', '?', '[', ']']) {
            continue;
        }
        let anchored = line.starts_with('/');
        let bare = line.trim_start_matches('/').trim_end_matches('/');
        if bare.is_empty() || bare.contains('/') {
            continue;
        }
        if anchored {
            held.anchored.insert(bare.to_string());
        } else {
            held.named.insert(bare.to_string());
        }
    }
    held
}

/// Whether a walk may descend into `path`: a directory, never a symlink, which could loop.
#[must_use]
pub fn descends_into(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|about| about.is_dir())
}

/// Every file under one root, walked once per run. Pruned only by what every walk prunes, so
/// filtering it answers every caller.
#[derive(Debug, Clone)]
pub struct Listing {
    root: PathBuf,
    files: Vec<PathBuf>,
    /// The digest of every file, taken at most once per run.
    digest: std::sync::OnceLock<Option<u64>>,
}

impl Listing {
    /// A digest of every file by path and content, so a rename counts. `None` if a file cannot be
    /// read, rather than a digest of part of the tree.
    #[must_use]
    pub fn digest(&self) -> Option<u64> {
        *self.digest.get_or_init(|| self.digest_of(&|_| true))
    }

    /// The same digest of only the files `keep` takes by their path from the root.
    #[must_use]
    pub fn digest_of(&self, keep: &dyn Fn(&Path) -> bool) -> Option<u64> {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        for path in &self.files {
            let shown = relative(&self.root, path);
            if PRODUCED.contains(&shown.as_str()) || !keep(Path::new(&shown)) {
                continue;
            }
            shown.hash(&mut hasher);
            std::fs::read(path).ok()?.hash(&mut hasher);
        }
        Some(hasher.finish())
    }

    /// Each file the digest reads that was modified at or after `at`, by its path from the root.
    /// A file whose time cannot be read is named, since it may have changed.
    #[must_use]
    pub fn modified_since(&self, at: std::time::SystemTime) -> Vec<String> {
        let changed = |path: &&PathBuf| {
            let modified = std::fs::metadata(path).and_then(|about| about.modified());
            modified.ok().is_none_or(|modified| modified >= at)
        };
        self.files
            .iter()
            .filter(changed)
            .map(|path| relative(&self.root, path))
            .filter(|shown| !PRODUCED.contains(&shown.as_str()))
            .collect()
    }
}

/// The run's listing, walked on first ask.
fn taken<'a>(
    held: &'a std::sync::OnceLock<Result<Listing, String>>,
    root: &Path,
) -> &'a Result<Listing, String> {
    held.get_or_init(|| {
        // A worktree's `.git` is a file that names the clone's directory, so two worktrees of one
        // tree would list different files; no gate reads it.
        let kept = |name: &str, _: &Path| name != ".git";
        walk(root, &|name| !SKIPPED.contains(&name), &kept).map(|files| Listing {
            root: root.to_path_buf(),
            files,
            digest: std::sync::OnceLock::new(),
        })
    })
}

/// The run's whole listing, or `None` if the walk failed or covered another root.
pub fn listed_once<'a>(
    held: &'a std::sync::OnceLock<Result<Listing, String>>,
    root: &Path,
) -> Option<&'a Listing> {
    taken(held, root)
        .as_ref()
        .ok()
        .filter(|listing| listing.root == root)
}

/// `walk`, answered from the run's shared listing instead of walking again.
/// # Errors
/// When a directory under `root` cannot be listed.
pub fn walked(
    held: &std::sync::OnceLock<Result<Listing, String>>,
    root: &Path,
    enter: EnterDir<'_>,
    keep: KeepFile<'_>,
) -> Result<Vec<PathBuf>, String> {
    let listing = taken(held, root).as_ref().map_err(String::clone)?;
    // `chock slop <path>` can ask about a root other than the listing's.
    if listing.root != root {
        return walk(root, enter, keep);
    }
    Ok(listing
        .files
        .iter()
        .filter(|path| {
            let shown = relative(root, path);
            let mut parts: Vec<&str> = shown.split('/').collect();
            let name = parts.pop().unwrap_or_default();
            parts.iter().all(|dir| enter(dir)) && keep(name, path)
        })
        .cloned()
        .collect())
}

/// Whether a walk descends into the directory of this name.
pub type EnterDir<'a> = &'a dyn Fn(&str) -> bool;

/// Whether a walk keeps the file of this name, at this path.
pub type KeepFile<'a> = &'a dyn Fn(&str, &Path) -> bool;

/// Every file under `root` that `keep` accepts, sorted; `enter` picks the directories descended,
/// and a build directory is never one. A directory that cannot be listed is an error, not a skip.
/// # Errors
/// When a directory under `root` cannot be listed.
pub fn walk(root: &Path, enter: EnterDir<'_>, keep: KeepFile<'_>) -> Result<Vec<PathBuf>, String> {
    let ignored =
        std::fs::read_to_string(root.join(".gitignore")).map_or_default(|text| ignored_dirs(&text));
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let unreadable = |e: &std::io::Error| format!("cannot read {}: {e}", dir.display());
        for entry in std::fs::read_dir(&dir).map_err(|e| unreadable(&e))? {
            let path = entry.map_err(|e| unreadable(&e))?.path();
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            if descends_into(&path) {
                let shown = relative(root, &path);
                // A build directory, a cache, or another repository holds no source of this one.
                let apart = is_build_cache(&path) || is_other_repository(&path);
                let apart = apart || through_build_dir(shown.split('/'));
                let entered = enter(&name) && !apart && !ignored.holds(&shown, &name);
                stack.extend(entered.then_some(path));
            } else if keep(&name, &path) {
                found.push(path);
            }
        }
    }
    found.sort();
    Ok(found)
}

/// Each of `paths`, as a walk under `root` found them, read and keyed relative to the root.
/// # Errors
/// When a file does not read for a reason other than its bytes.
pub fn read_tree(
    root: &Path,
    paths: Vec<PathBuf>,
) -> Result<std::collections::BTreeMap<String, Option<String>>, String> {
    let mut tree = std::collections::BTreeMap::new();
    for path in paths {
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => Some(text),
            Err(e) if e.kind() == std::io::ErrorKind::InvalidData => None,
            Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
        };
        tree.insert(relative(root, &path), text);
    }
    Ok(tree)
}

/// Where a repository keeps sample projects; a crate under one is never built from here.
const FIXTURE_HOLDERS: [&str; 3] = ["tests", "examples", "benches"];

/// The part of `path` below `dir`, or `None` if it is not below it. `""` is the project root.
#[must_use]
pub fn under<'a>(path: &'a str, dir: &str) -> Option<&'a str> {
    if dir.is_empty() {
        return Some(path);
    }
    path.strip_prefix(dir)?.strip_prefix('/')
}

/// The crates among `dirs` that sit under another crate's `tests`, `examples` or `benches`.
#[must_use]
pub fn fixture_crates(dirs: &[String]) -> std::collections::BTreeSet<String> {
    dirs.iter()
        .filter(|dir| {
            dirs.iter()
                .filter(|outer| outer.len() < dir.len())
                .filter_map(|outer| under(dir, outer))
                .any(|rest| {
                    FIXTURE_HOLDERS
                        .iter()
                        .any(|holder| under(rest, holder).is_some())
                })
        })
        .cloned()
        .collect()
}

/// The directory a manifest sits in, keyed the way a baseline spells a path. `""` is the project
/// root itself, and anything that is not a manifest is `None`.
#[must_use]
pub fn crate_dir(path: &str) -> Option<String> {
    let dir = path.strip_suffix(MANIFEST)?;
    (dir.is_empty() || dir.ends_with('/')).then(|| dir.trim_end_matches('/').to_string())
}

/// Whether this path ships: no `not_shipped` pattern names it or a directory above it. A trailing
/// `/**` or `/*` is ignored; there is no other globbing.
#[must_use]
pub fn ships(path: &str, not_shipped: &[String]) -> bool {
    !not_shipped.iter().any(|named| {
        let named = named
            .trim_end_matches("/**")
            .trim_end_matches("/*")
            .trim_end_matches('/');
        !named.is_empty() && (path == named || path.starts_with(&format!("{named}/")))
    })
}

/// Whether cargo compiles this file as a crate's own code: under `src/`, or the build script.
#[must_use]
pub fn is_crate_code(path: &str, crates: &[String]) -> bool {
    crates
        .iter()
        .filter_map(|dir| under(path, dir))
        .any(|rest| rest.starts_with("src/") || rest == "build.rs")
}

/// The text of the file at `path`; `None` where reading it fails with `none`.
pub(crate) fn text_or(path: &Path, none: std::io::ErrorKind) -> std::io::Result<Option<String>> {
    let read = std::fs::read_to_string(path).map(Some);
    read.or_else(|e| (e.kind() == none).then_some(None).ok_or(e))
}

/// Keeps a Rust source file, by its name; a walk passes the path as well.
#[must_use]
pub fn rust_source(name: &str, _: &Path) -> bool {
    Path::new(name).extension().is_some_and(|ext| ext == "rs")
}

/// Whether another source in the tree pulls this file in with `include!`. Asked only after a parse
/// fails, since it reads every Rust file.
#[must_use]
pub fn only_included(root: &Path, shown: &str) -> bool {
    let read: Vec<String> = walk(root, &|name| !SKIPPED.contains(&name), &rust_source)
        .unwrap_or_default()
        .iter()
        .filter_map(|path| std::fs::read_to_string(path).ok())
        .collect();
    included_among(read.iter().map(String::as_str), shown)
}

/// Whether a file other than `path`, among these `(file, source)` pairs, includes it by name.
#[must_use]
pub fn included_elsewhere<'a>(
    sources: impl Iterator<Item = (&'a str, &'a str)>,
    path: &str,
) -> bool {
    included_among(
        sources.filter(|(at, _)| *at != path).map(|(_, src)| src),
        path,
    )
}

/// Whether any of these sources includes the named file.
#[must_use]
pub fn included_among<'a>(mut sources: impl Iterator<Item = &'a str>, path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    sources.any(|src| includes_by_name(src, name))
}

/// Whether an `include!` names this file, whatever path precedes it; a bare mention does not count.
#[must_use]
pub fn includes_by_name(src: &str, name: &str) -> bool {
    src.split("include!")
        .skip(1)
        .filter_map(|rest| rest.split(')').next())
        .any(|args| args.contains(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `of` says of a listing of `dir` made now.
    fn digest(dir: &Path, of: impl Fn(&Listing) -> Option<u64>) -> Option<u64> {
        listed_once(&std::sync::OnceLock::new(), dir).and_then(of)
    }

    /// The same bytes hash the same, and a change, an addition or a removal under a path shows.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn contents_hashes_each_file_a_path_names_or_holds() {
        let files = [
            ("gen/a.json", "1"),
            ("gen/deep/b.json", "2"),
            ("c.txt", "1"),
        ];
        let root = crate::testdir::tree("project-contents", &files);
        let paths = [
            "gen/".to_string(),
            "c.txt".to_string(),
            "missing".to_string(),
        ];
        let before = contents(&root, &paths);
        assert_eq!(
            before.keys().collect::<Vec<_>>(),
            ["c.txt", "gen/a.json", "gen/deep/b.json"]
        );
        assert_eq!(
            before.get("c.txt"),
            before.get("gen/a.json"),
            "the same bytes hash the same"
        );
        std::fs::write(root.join("gen/deep/b.json"), "3").unwrap();
        std::fs::remove_file(root.join("c.txt")).unwrap();
        std::fs::write(root.join("missing"), "").unwrap();
        let after = contents(&root, &paths);
        assert_eq!(
            differing(&before, &after),
            ["c.txt", "gen/deep/b.json", "missing"]
        );
    }

    #[test]
    fn a_file_is_included_elsewhere_only_when_another_file_includes_it() {
        let read = [
            ("src/a.rs", "include!(\"gen.rs\");"),
            ("src/gen.rs", "include!(\"gen.rs\");"),
        ];
        assert!(included_elsewhere(read.into_iter(), "src/gen.rs"));
        assert!(
            !included_elsewhere(read[1..].iter().copied(), "src/gen.rs"),
            "a file naming itself is no other file"
        );
    }

    fn only(manifest: &'static str) -> impl Fn(&Path) -> bool {
        move |p: &Path| p == Path::new(manifest)
    }

    /// A digest of the files `keep` takes moves with them alone, by path and content.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_digest_of_some_files_moves_with_those_files_alone() {
        let dir = crate::testdir::tree("project-digest-of", &[("a.rs", "1"), ("notes.md", "1")]);
        let rust = |path: &Path| path.extension().is_some_and(|ext| ext == "rs");
        let digest = || digest(&dir, |listing| listing.digest_of(&rust));
        let first = digest();
        crate::testdir::put(&dir, &[("notes.md", "2"), ("more.md", "1")]);
        assert_eq!(digest(), first, "a file it does not take moved it");
        std::fs::rename(dir.join("a.rs"), dir.join("b.rs")).unwrap();
        assert_ne!(
            digest(),
            first,
            "a rename of a file it takes did not move it"
        );
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_file_a_gate_produced_leaves_the_digest_where_it_was() {
        let dir = crate::testdir::tree("project-digest", &[("a.rs", "fn a() {}\n")]);
        let digest = || digest(&dir, Listing::digest).unwrap();
        let first = digest();
        for produced in PRODUCED {
            std::fs::write(dir.join(produced), "whatever a gate wrote").unwrap();
        }
        assert_eq!(digest(), first, "a gate's own output moved the digest");

        // A source file still moves it.
        crate::testdir::put(&dir, &[("a.rs", "fn a() { }\n")]);
        assert_ne!(digest(), first);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot set a file's time")]
    fn only_a_file_modified_at_or_after_the_time_is_named_and_never_a_gate_s_output() {
        let dir = crate::testdir::make("project-modified-since");
        let moment = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        for (name, secs) in [
            ("old.rs", 999_999),
            ("same.rs", 1_000_000),
            ("new.rs", 1_000_001),
        ] {
            let file = std::fs::File::create(dir.join(name)).unwrap();
            let stamp = std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs);
            file.set_modified(stamp).unwrap();
        }
        std::fs::write(dir.join(PRODUCED[0]), "a gate wrote this just now").unwrap();
        let held = std::sync::OnceLock::new();
        let mut named = listed_once(&held, &dir).unwrap().modified_since(moment);
        named.sort();
        assert_eq!(named, ["new.rs", "same.rs"]);
    }

    #[test]
    fn a_fragment_another_file_includes_is_not_a_module_that_failed_to_parse() {
        let holder = "include!(\"palette_literals.rs\");\n";
        assert!(includes_by_name(holder, "palette_literals.rs"));
        assert!(includes_by_name(
            "include!(concat!(\"gen/\", \"palette_literals.rs\"));",
            "palette_literals.rs"
        ));
        // A file nobody includes is a module, so its parse failure is the project's own.
        assert!(!includes_by_name(holder, "other.rs"));
        assert!(!includes_by_name("fn main() {}\n", "palette_literals.rs"));
    }

    #[test]
    fn a_mention_outside_an_include_excuses_nothing() {
        assert!(!includes_by_name(
            "// see palette_literals.rs\n",
            "palette_literals.rs"
        ));
        assert!(!includes_by_name(
            "let s = \"palette_literals.rs\";",
            "palette_literals.rs"
        ));
    }

    #[test]
    fn only_a_crates_own_source_and_build_script_are_code_cargo_compiles() {
        let crates = [String::new(), "vendored/grammar".to_string()];
        assert!(is_crate_code("src/lib.rs", &crates));
        assert!(is_crate_code("build.rs", &crates));
        assert!(is_crate_code("vendored/grammar/src/lib.rs", &crates));
        assert!(is_crate_code("vendored/grammar/build.rs", &crates));
        assert!(!is_crate_code(
            "vendored/grammar/examples/weird.rs",
            &crates
        ));
        assert!(!is_crate_code("templates/c_macros.rs", &crates));
        assert!(!is_crate_code("tests/cli.rs", &crates));
        // Nothing is a crate's code when no crate was found.
        assert!(!is_crate_code("src/lib.rs", &[]));
    }

    /// The `.rs` files the walk reaches under `dir`, shown from it.
    fn reached(dir: &Path) -> Vec<String> {
        reached_past(dir, &|_| true)
    }

    /// `reached`, entering only the directories `enter` takes.
    fn reached_past(dir: &Path, enter: EnterDir<'_>) -> Vec<String> {
        let found = walk(dir, enter, &rust_source).unwrap();
        found.iter().map(|p| relative(dir, p)).collect()
    }
    /// The `.rs` files the walk reaches in a scratch tree of `files`.
    fn reached_in(name: &str, files: &[(&str, &str)]) -> Vec<String> {
        reached(&crate::testdir::tree(name, files))
    }

    /// A name list cannot catch a renamed target directory; cargo's marker can.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_directory_that_marks_itself_a_build_cache_is_not_descended_however_it_is_named() {
        let marker = "Signature: 8a477f597d28d172";
        let tag = ("target-coverage/CACHEDIR.TAG", marker);
        let files = [("target-coverage/f.rs", ""), ("kept/f.rs", ""), tag];
        assert_eq!(reached_in("project-build-cache", &files), ["kept/f.rs"]);
    }

    /// `mod target;` keeps a module's files in `src/.../target`; cargo's own output has no marker
    /// when the directory was made before cargo ran, and the walk still passes it over.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_path_through_target_is_in_a_build_dir_unless_src_holds_it() {
        assert!(in_build_dir("target/debug/a.rs"));
        assert!(in_build_dir("bench/arms/target/debug/a.rs"));
        assert!(!in_build_dir("src/target/mod.rs"));
        // A file named `target` is no directory.
        assert!(!in_build_dir("docs/target"));
        assert!(!in_build_dir("lib.rs"));
        let module = "crates/a/src/route/target/mod.rs";
        assert!(!in_build_dir(module));
        let files = [
            ("Cargo.toml", "[workspace]\n"),
            ("target/debug/build/a/out/gen.rs", ""),
            ("crates/a/target/debug/gen.rs", ""),
            ("crates/a/src/route/mod.rs", "mod target;\n"),
            (module, ""),
        ];
        let reached = reached_in("project-module-target", &files);
        assert_eq!(reached, ["crates/a/src/route/mod.rs", module]);
    }

    /// A clone, a submodule or a worktree inside the project is a repository of its own.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_directory_with_a_git_of_its_own_is_not_walked() {
        let files = [
            (".git/HEAD", "ref: refs/heads/main\n"),
            ("clone/.git/HEAD", "ref: refs/heads/main\n"),
            ("clone/f.rs", ""),
            ("submodule/.git", "gitdir: ../.git/modules/submodule\n"),
            ("submodule/f.rs", ""),
            ("kept/f.rs", ""),
            ("f.rs", ""),
        ];
        assert_eq!(
            reached_in("project-other-repository", &files),
            ["f.rs", "kept/f.rs"]
        );
    }

    /// A target directory made before cargo runs has no marker, but the `.gitignore` names it.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_directory_the_project_gitignores_is_not_walked() {
        // An anchored pattern names the root's own directory and nothing deeper with that name.
        let files = [
            (".gitignore", "/target-coverage/\nnode_cache\n"),
            ("target-coverage/f.rs", ""),
            ("node_cache/f.rs", ""),
            ("kept/f.rs", ""),
            ("kept/target-coverage/f.rs", ""),
        ];
        let reached = reached_in("project-gitignored", &files);
        assert_eq!(reached, ["kept/f.rs", "kept/target-coverage/f.rs"]);
    }

    #[test]
    fn only_the_gitignore_patterns_git_and_chock_agree_on_are_read() {
        // A comment, a negation, a glob and a nested path are left walked, and each line after
        // one that is passed over is still read.
        let held = ignored_dirs(
            "# a comment\n/anchored/\n!negated/\n\nglob*/\nanywhere/\n\
             deep/nested/\n/\n/also-anchored\n",
        );
        let set = |names: &[&str]| names.iter().map(ToString::to_string).collect();
        let (anchored, named) = (set(&["also-anchored", "anchored"]), set(&["anywhere"]));
        assert_eq!(held, Ignored { anchored, named });
        // Anchored means the root's own, so the same name deeper is still walked.
        assert!(!held.holds("crates/a/anchored", "anchored"));
        // No slash in the pattern: matched at any depth, as git does.
        assert!(held.holds("crates/a/anywhere", "anywhere"));
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_tree_that_ignores_nothing_is_walked_whole() {
        assert_eq!(ignored_dirs(""), Ignored::default());
        assert_eq!(
            reached_in("project-no-gitignore", &[("build/f.rs", "")]),
            ["build/f.rs"]
        );
    }

    #[test]
    fn vendored_code_is_not_this_projects_source() {
        assert!(SKIPPED.contains(&"vendor"));
        assert!(SKIPPED.contains(&"third_party"));
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_file_the_walk_passes_over_does_not_end_the_listing_it_sits_in() {
        let files = [
            ("a_skipped/hidden.rs", ""),
            ("b_passed_over.md", ""),
            ("c_kept.rs", ""),
        ];
        let dir = crate::testdir::tree("project-walk-skip", &files);
        assert_eq!(
            reached_past(&dir, &|name| name != "a_skipped"),
            ["c_kept.rs"]
        );
    }

    /// A link to its own parent is walked once and not forever; a link to a file is a file the walk
    /// keeps, and a link to nothing stops a read.
    #[cfg(unix)]
    #[test]
    fn a_link_to_a_directory_is_walked_once_and_a_link_to_a_file_is_that_file() {
        let files = [("src/one.rs", ""), ("real.rs", "")];
        let links = [("..", "src/back"), ("real.rs", "linked.rs")];
        let dir = crate::testdir::linked("project-walk-symlinks", &files, &links);
        assert_eq!(reached(&dir), ["linked.rs", "real.rs", "src/one.rs"]);
        std::os::unix::fs::symlink(dir.join("gone.rs"), dir.join("dangling.rs")).unwrap();
        let err = read_tree(&dir, walk(&dir, &|_| true, &rust_source).unwrap()).unwrap_err();
        assert!(err.starts_with("cannot read "), "{err}");
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_directory_that_cannot_be_listed_stops_the_walk_rather_than_being_skipped() {
        let dir = crate::testdir::make("project-walk-unreadable");
        std::fs::write(dir.join("kept.rs"), "").unwrap();
        let err = walk(&dir.join("absent"), &|_| true, &|_, _| true).unwrap_err();
        assert!(err.starts_with("cannot read "), "{err}");
        let err = read_tree(&dir, vec![dir.join("no\0name")]).unwrap_err();
        assert!(err.starts_with("cannot read "), "{err}");
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_rust_file_with_a_stderr_beside_it_is_a_compile_fail_fixture() {
        let files = [
            ("bad.rs", "fn broken( {"),
            ("bad.stderr", "error: expected"),
            ("ordinary.rs", "fn f() {}"),
        ];
        let dir = crate::testdir::tree("project-fixture", &files);
        assert!(is_compile_fail_fixture(&dir.join("bad.rs")));
        assert!(!is_compile_fail_fixture(&dir.join("ordinary.rs")));
        assert!(!is_compile_fail_fixture(&dir.join("bad.stderr")));
    }

    #[test]
    fn a_manifest_in_the_starting_directory_is_the_root() {
        assert_eq!(
            find_with(Path::new("/w/proj"), &only("/w/proj/Cargo.toml")),
            Some(PathBuf::from("/w/proj"))
        );
    }

    #[test]
    fn the_nearest_manifest_wins_over_a_further_one() {
        let exists =
            |p: &Path| p == Path::new("/w/proj/Cargo.toml") || p == Path::new("/w/Cargo.toml");
        assert_eq!(
            find_with(Path::new("/w/proj/src/deep"), &exists),
            Some(PathBuf::from("/w/proj"))
        );
    }

    #[test]
    fn a_workspace_root_with_no_crates_directory_is_still_found() {
        assert_eq!(
            find_with(Path::new("/w/single/src"), &only("/w/single/Cargo.toml")),
            Some(PathBuf::from("/w/single"))
        );
    }

    #[test]
    fn a_tree_with_no_manifest_anywhere_yields_nothing() {
        assert_eq!(find_with(Path::new("/w/proj/src"), &|_| false), None);
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn find_reads_a_real_tree_and_not_only_the_injected_one() {
        let dir = crate::testdir::make("project-find");
        let deep = dir.join("a/b");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(dir.join("Cargo.toml"), "[package]").unwrap();
        assert_eq!(find(&deep), Some(dir.to_path_buf()));
        // The scratch directory is inside this crate, so the walk then reaches chock's manifest.
        std::fs::remove_file(dir.join("Cargo.toml")).unwrap();
        assert_eq!(find(&deep), Some(PathBuf::from(env!("CARGO_MANIFEST_DIR"))));
    }

    #[test]
    fn a_sibling_manifest_is_not_mistaken_for_an_ancestor() {
        assert_eq!(
            find_with(Path::new("/w/a/src"), &only("/w/b/Cargo.toml")),
            None
        );
    }

    /// A crate under another crate's `tests`, `examples` or `benches` is that crate's material; a
    /// member beside the others, or a crate named `tests` with nothing above it, is not.
    #[test]
    fn a_crate_under_another_crates_tests_directory_is_that_crates_material() {
        for (crates, want, why) in [
            (
                &["", "tests/fixtures/broken", "crates/core"][..],
                &["tests/fixtures/broken"][..],
                "tests",
            ),
            (
                &["", "crates/core", "crates/cli"],
                &[],
                "a member beside the others",
            ),
            (
                &["", "examples/demo", "benches/harness"],
                &["benches/harness", "examples/demo"],
                "samples",
            ),
            (&["tests"], &[], "nothing above it"),
        ] {
            let found: Vec<String> = fixture_crates(&crate::testdir::owned::<Vec<String>>(crates))
                .into_iter()
                .collect();
            assert_eq!(found, want, "{why}");
        }
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_file_that_does_not_decode_is_held_as_a_path_with_nothing_to_say() {
        let dir = crate::testdir::tree("project-undecodable", &[("good.rs", "fn f() {}\n")]);
        std::fs::write(dir.join("bad.rs"), [0xff, 0xfe, 0x00]).unwrap();
        let tree = read_tree(&dir, walk(&dir, &|_| true, &rust_source).unwrap()).unwrap();
        assert_eq!(tree.get("good.rs"), Some(&Some("fn f() {}\n".to_string())));
        assert_eq!(tree.get("bad.rs"), Some(&None));
    }

    /// The shared listing answers its own root, without the bookkeeping; another root is walked.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_root_other_than_the_listings_is_walked_rather_than_filtered_from_it() {
        let held = std::sync::OnceLock::new();
        let found = |root: &Path| -> Vec<String> {
            let files = walked(&held, root, &|_| true, &|_, _| true).unwrap();
            files.iter().map(|path| relative(root, path)).collect()
        };
        let listed = crate::testdir::tree("walked-listed", &[("a.rs", ""), (".chock/b.rs", "")]);
        assert_eq!(found(&listed), ["a.rs"]);
        let other = crate::testdir::tree("walked-other", &[("c.rs", "")]);
        assert_eq!(found(&other), ["c.rs"]);
    }

    #[test]
    fn the_bookkeeping_a_repository_keeps_is_never_walked() {
        for name in [".git", ".jj", ".hg", ".svn", ".outpost", ".chock"] {
            assert!(SKIPPED.contains(&name), "{name} is walked into");
        }
    }

    /// A worktree's `.git` file names its own path, so two worktrees of one tree list alike.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn two_worktrees_of_one_tree_list_the_same_files() {
        let listed = |name: &str, pointer: &str| {
            let dir = crate::testdir::tree(name, &[("a.rs", "fn a() {}\n"), (".git", pointer)]);
            let held = std::sync::OnceLock::new();
            let listing = listed_once(&held, &dir).unwrap();
            let files: Vec<String> = listing
                .files
                .iter()
                .map(|path| relative(&dir, path))
                .collect();
            (files, listing.digest())
        };
        let one = listed("worktree-one", "gitdir: /a/.git/worktrees/one\n");
        assert_eq!(one.0, ["a.rs"]);
        assert_eq!(
            listed("worktree-two", "gitdir: /a/.git/worktrees/two\n"),
            one
        );
    }

    #[test]
    fn a_directory_a_project_might_legitimately_own_is_still_walked() {
        for name in ["src", "tests", "build", "dist", "examples", "crates"] {
            assert!(!SKIPPED.contains(&name), "{name} is skipped");
        }
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn the_workspace_metadata_names_this_package() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let json = metadata(&root).unwrap();
        assert!(json.contains("\"name\":\"chock\""));
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn the_resolved_graph_carries_the_dependencies_the_workspace_one_leaves_out() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        assert!(
            !metadata(&root)
                .unwrap()
                .contains("\"name\":\"serde_derive\"")
        );
        assert!(
            resolved(&root)
                .unwrap()
                .contains("\"name\":\"serde_derive\"")
        );
    }

    /// cargo names the missing file below its first line, so the reason quotes past it.
    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn a_workspace_cargo_cannot_read_is_refused_with_the_file_it_could_not_find() {
        let dir = crate::testdir::make("project-missing-member");
        std::fs::write(
            dir.join("Cargo.toml"),
            "[workspace]\nmembers = [\"integrations/gone\"]\n",
        )
        .unwrap();
        for refused in [metadata(&dir).unwrap_err(), resolved(&dir).unwrap_err()] {
            assert!(
                refused
                    .replace('\\', "/")
                    .contains("integrations/gone/Cargo.toml"),
                "{refused}"
            );
        }
        let plain =
            crate::exec::Output::of(Some(101), "", "error: the lock file needs to be updated\n");
        assert_eq!(
            cargo_failure(&plain),
            "error: the lock file needs to be updated"
        );
    }

    #[test]
    fn a_path_outside_the_root_is_rendered_as_itself_rather_than_doubled() {
        // A crate can reach `codegen.rs` above its own `src/` through `#[path = "../codegen.rs"]`.
        for (path, shown) in [
            ("/me/project/src/lib.rs", "src/lib.rs"),
            ("/me/other/src/lib.rs", "/me/other/src/lib.rs"),
            ("/me/project/a/src/../codegen.rs", "a/codegen.rs"),
            ("/me/project/src/../../x.rs", "../x.rs"),
            ("/me/project/./src/lib.rs", "src/lib.rs"),
        ] {
            let root = Path::new("/me/project");
            assert_eq!(relative(root, Path::new(path)), shown, "{path}");
        }
    }

    #[test]
    fn a_key_no_other_machine_could_match_is_named_rather_than_recorded() {
        for key in [
            "/home/me/project/src/lib.rs",
            "C:/Users/me/src/lib.rs",
            "../outside/src/lib.rs",
        ] {
            assert_eq!(unportable([key].into_iter()), Some(key), "{key}");
        }
        // A relative path, and a key that is not a path at all, are both fine.
        for key in ["src/lib.rs", "src/lib.rs#deep", "excess_lines_production"] {
            assert_eq!(unportable([key].into_iter()), None, "{key}");
        }
        // The first offender is the one named, out of many.
        let many = ["src/a.rs", "/abs/b.rs", "/abs/c.rs"];
        assert_eq!(unportable(many.into_iter()), Some("/abs/b.rs"));
    }
}
