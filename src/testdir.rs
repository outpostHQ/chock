//! Test scratch directories under the crate's `target/`, so even a mutated test's stray write
//! lands where cargo cleans up.
#![cfg(test)]

use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};

pub(crate) mod scratch;

pub(crate) use scratch::Scratch;

static NEXT: AtomicU32 = AtomicU32::new(0);

/// A reader and a writer that refuse each call with `kind` and the message `gone`, and count them.
pub(crate) struct Refusing {
    pub(crate) kind: std::io::ErrorKind,
    pub(crate) asked: usize,
}

impl Refusing {
    pub(crate) const fn with(kind: std::io::ErrorKind) -> Self {
        Self { kind, asked: 0 }
    }

    fn refuse(&mut self) -> std::io::Error {
        self.asked = self.asked.saturating_add(1);
        std::io::Error::new(self.kind, "gone")
    }
}

impl std::io::Read for Refusing {
    fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
        Err(self.refuse())
    }
}

impl std::io::Write for Refusing {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(self.refuse())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A `Ctx` that owns the scratch directory it points at, so the directory lives as long as it does.
#[derive(Debug)]
pub struct Held {
    ctx: crate::run::Ctx,
    _dir: Scratch,
}

impl Held {
    /// Ties `dir` to `ctx`, so the directory is removed only when the `Ctx` is dropped.
    #[must_use]
    pub(crate) fn new(dir: Scratch, ctx: crate::run::Ctx) -> Self {
        Self { ctx, _dir: dir }
    }

    /// `tree` under a `Ctx` whose baseline holds nothing.
    #[must_use]
    pub fn tree(name: &str, files: &[(&str, &str)]) -> Self {
        let dir = tree(name, files);
        let baseline = crate::run::baseline::Baseline::empty("0.1.0");
        let ctx = crate::run::Ctx::for_root(dir.to_path_buf(), baseline);
        Self::new(dir, ctx)
    }
}

impl std::ops::Deref for Held {
    type Target = crate::run::Ctx;

    fn deref(&self) -> &Self::Target {
        &self.ctx
    }
}

impl std::ops::DerefMut for Held {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.ctx
    }
}

/// A crate whose one source the parser rejects. The manifest matters: only a file some crate
/// compiles stops a gate.
pub const UNPARSABLE: [(&str, &str); 2] = [("Cargo.toml", ""), ("src/lib.rs", "fn broken( {\n")];

/// A fresh empty scratch directory, named for the caller so a leftover says who left it.
#[must_use]
pub(crate) fn make(name: &str) -> Scratch {
    tree(name, &[])
}

/// An empty git repository at the scratch root, where git stops if a mutant clears the ceiling
/// `.cargo/config.toml` sets. Marked with the nextest run that built it, so a later gate redoes it.
fn fence(root: &Path) {
    let git = root.join(".git");
    let run = std::env::var("NEXTEST_RUN_ID").unwrap_or_default();
    let marker = git.join("fenced-by");
    let seen = std::fs::read_to_string(&marker).ok();
    if git.join("HEAD").is_file() && seen.as_deref() == Some(run.as_str()) {
        return;
    }
    sweep(root, std::time::SystemTime::now());
    let _ = std::fs::create_dir_all(git.join("objects"));
    let _ = std::fs::create_dir_all(git.join("refs/heads"));
    // Renamed into place, so a test running beside this one never reads half a HEAD.
    let part = git.join(format!("HEAD.{}", std::process::id()));
    let _ = std::fs::write(&part, "ref: refs/heads/main\n");
    let _ = std::fs::rename(&part, git.join("HEAD"));
    let mpart = git.join(format!("fenced-by.{}", std::process::id()));
    let _ = std::fs::write(&mpart, &run);
    let _ = std::fs::rename(&mpart, &marker);
}

/// How long what a killed run left may stay: no test runs this long.
const LEFT: std::time::Duration = std::time::Duration::from_hours(24);

/// Removes each directory under `root` that nothing changed in `LEFT`: no guard drops in a test
/// that was killed. The fence and the suite's own log stay.
fn sweep(root: &Path, now: std::time::SystemTime) {
    for entry in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let unchanged = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .is_ok_and(|at| now.duration_since(at).is_ok_and(|age| age > LEFT));
        if unchanged && name != ".git" && name != "chock" {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// A scratch directory that holds `files`; a path that names directories gets them made.
/// # Panics
/// When a file or a directory cannot be written.
#[must_use]
pub(crate) fn tree(name: &str, files: &[(&str, &str)]) -> Scratch {
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let root = scratch::root();
    fence(&root);
    scratch::holding(
        root.join(format!("{name}-{}-{n}", std::process::id())),
        files,
    )
}

/// A scratch directory that holds `files` and each link as `(target, link)`; the system reads a
/// target from the link's own directory.
#[cfg(unix)]
pub(crate) fn linked(name: &str, files: &[(&str, &str)], links: &[(&str, &str)]) -> Scratch {
    let dir = tree(name, files);
    for (target, link) in links {
        std::os::unix::fs::symlink(target, dir.join(link)).unwrap();
    }
    dir
}

/// `file` closed to each new reader while the returned handle lives, so a read fails for a reason
/// other than its bytes: on Windows the handle shares nothing; elsewhere the mode lets no one in.
pub(crate) fn unreadable(file: &Path) -> std::fs::File {
    let mut options = std::fs::File::options();
    options.read(true);
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 0);
    let held = options.open(file).unwrap();
    #[cfg(unix)]
    std::fs::set_permissions(file, std::os::unix::fs::PermissionsExt::from_mode(0o000)).unwrap();
    held
}

/// Writes each of `files` under `dir`, with the directories its path names.
pub(crate) fn put(dir: &Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        scratch::put(dir, path, text);
    }
}

/// A git repository with one commit that holds `files`.
/// # Panics
/// When git cannot run, or a git command fails.
#[must_use]
pub(crate) fn repo(name: &str, files: &[(&str, &str)]) -> Scratch {
    let root = tree(name, files);
    let identity = ["-c", "user.email=t@example.com", "-c", "user.name=t"];
    let commit = [&identity[..], &["commit", "--quiet", "-m", "first"]].concat();
    for args in [&["init", "--quiet"][..], &["add", "."], &commit] {
        git(&root, args);
    }
    root
}

/// A runner that fails at once, for a test whose scratch folder holds no crate: cargo would find
/// chock's own manifest above the folder, so a mutant on the runner's path would run chock's suite.
#[must_use]
pub(crate) fn no_suite() -> crate::run::Runner {
    crate::run::Runner {
        argv: ["sh", "-c", "exit 9"].map(str::to_string).to_vec(),
        tools: vec!["sh".to_string()],
    }
}

/// A proof gate's tools in `dir`, with `sh` running `script` in place of each program; the script
/// reads the program as `$1`, and its arguments after it.
/// # Panics
/// When the fake script cannot be written.
#[must_use]
pub fn faked(dir: &Path, script: &str) -> crate::gates::proofs::Tools {
    let fake = dir.join("fake.sh");
    std::fs::write(&fake, script).unwrap();
    crate::gates::proofs::Tools {
        home: Some(dir.join("tools")),
        launcher: vec!["sh".into(), fake.display().to_string()],
    }
}

/// The pin lines of a download that holds `file`, fetched and stamped in the tools of `dir`.
/// # Panics
/// When the pin does not parse or the download's files cannot be written.
#[must_use]
pub fn fetched(dir: &Path, stem: &str, file: &str) -> String {
    let sha = "b781b53bba32fac14ac2e02b0332e1dc2edc64cb7b850c0608d8142cc7aa2ef4";
    let pin = format!("{stem}_VERSION=1\n{stem}_URL=https://x/{file}\n{stem}_SHA256={sha}\n");
    let download = crate::setup::downloads::parse(&pin).unwrap().pop().unwrap();
    let at = download.dir(&dir.join("tools"), sha);
    std::fs::create_dir_all(&at).unwrap();
    std::fs::write(at.join(file), "").unwrap();
    std::fs::write(at.join(crate::setup::downloads::STAMP), sha).unwrap();
    pin
}

/// A scratch directory whose own `crap` record holds one function over the limit, and its path.
/// # Panics
/// When the record cannot be written.
#[must_use]
pub(crate) fn crap_record(name: &str) -> (Scratch, std::path::PathBuf) {
    let own = crate::gates::own_baseline("crap").unwrap();
    let record = r#"{"entries":[{"file":"src/a.rs","function":"parse","line":1,"crap":42.4}]}"#;
    let dir = tree(name, &[(&own, record)]);
    let file = dir.join(own);
    (dir, file)
}

/// Each row of a series as its key and its count, in key order, for an `assert_eq!`.
pub fn rows(series: &crate::run::baseline::Series) -> Vec<(&str, u64)> {
    series.0.iter().map(|(key, n)| (key.as_str(), *n)).collect()
}

/// What git prints in `root`, where it must succeed.
/// # Panics
/// When git cannot run, or it fails.
pub(crate) fn git(root: &Path, args: &[&str]) -> String {
    let out = crate::exec::run("git", args, root).unwrap();
    assert!(out.success(), "git {args:?}: {}", out.stderr);
    out.stdout
}

/// Each of `items` as an owned string, in the collection the caller asks for.
pub(crate) fn owned<C: FromIterator<String>>(items: &[&str]) -> C {
    items.iter().map(|item| (*item).to_string()).collect()
}

/// `pairs` as a map from owned keys, in key order.
pub(crate) fn keyed<V: Copy>(pairs: &[(&str, V)]) -> std::collections::BTreeMap<String, V> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_string(), *value))
        .collect()
}

mod tests {
    use super::scratch::{KEEP, kept};
    use super::*;

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_directory_whose_test_panicked_is_removed_unless_someone_asked_to_read_it() {
        let seen = std::sync::Arc::new(std::sync::Mutex::new(None));
        let inside = std::sync::Arc::clone(&seen);
        let died = std::thread::spawn(move || {
            let dir = make("testdir-panicking");
            *inside.lock().unwrap() = Some(dir.to_path_buf());
            panic!("on purpose, so the guard drops while the thread is panicking");
        })
        .join();
        assert!(died.is_err(), "the thread did not panic");
        let left = seen.lock().unwrap().clone().unwrap();
        let asked = std::env::var_os(KEEP);
        assert_eq!(left.is_dir(), asked.is_some());
        let _ = std::fs::remove_dir_all(&left);
        let one = std::ffi::OsStr::new("1");
        assert!(kept(Some(one), || true));
        assert!(!kept(None, || true));
        assert!(!kept(Some(one), || false));
        assert!(!kept(None, || false));
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn what_a_killed_run_left_is_removed_after_a_day_and_the_fence_and_the_log_stay() {
        let files = [
            (".git/HEAD", ""),
            ("chock/test.txt", ""),
            ("left-1-0/f", ""),
        ];
        let root = tree("testdir-sweep", &files);
        let modified = std::fs::metadata(root.join("left-1-0"))
            .and_then(|meta| meta.modified())
            .unwrap();
        let minute = std::time::Duration::from_mins(1);
        sweep(&root, modified + LEFT - minute);
        assert!(root.join("left-1-0").is_dir(), "a test may still use it");
        sweep(&root, modified + LEFT + minute);
        assert!(!root.join("left-1-0").exists());
        assert!(files[..2].iter().all(|(path, _)| root.join(path).is_file()));
        sweep(&root.join("absent"), modified);
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_directory_whose_test_passed_is_removed_with_the_guard() {
        let path = {
            let dir = make("testdir-passing");
            std::fs::write(dir.join("f"), "x").unwrap();
            dir.to_path_buf()
        };
        let shown = path.display().to_string();
        assert!(!path.exists(), "it was left behind: {shown}");
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn fencing_an_already_fenced_root_leaves_head_untouched() {
        // Its own root, never touched by another test's `make()`, so both of fence's branches
        // are this test's own doing, not a race against whichever other test ran first.
        let root = scratch::root().join("fence-own");
        let _ = std::fs::remove_dir_all(&root);
        fence(&root);
        let head = root.join(".git/HEAD");
        let before = std::fs::read_to_string(&head).unwrap();
        // A second fence on the same root must take the early return, not rewrite HEAD.
        fence(&root);
        let after = std::fs::read_to_string(&head).unwrap();
        assert_eq!(before, after, "fencing an already-fenced root rewrote HEAD");
        let _ = std::fs::remove_dir_all(&root);
    }
}
