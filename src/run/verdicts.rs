//! Kept verdicts a later run may recall instead of running the gate, keyed on everything it reads.

use std::collections::BTreeMap;
// Named, not `as _`: mutest's flattened harness drops anonymous trait imports.
use std::hash::{Hash, Hasher};
use std::path::Path;

use serde::{Deserialize, Serialize};

pub mod committed;

use crate::run::report::{GateReport, Verdict};
use crate::run::{Ctx, Gate, Host};

/// Where a tree that git does not hold keeps its verdicts, one file for each gate. Never committed:
/// the keys hold this machine's tool builds. Git's common directory holds them for every worktree.
pub const FILE: &str = ".chock/verdicts";

/// The file of verdicts that an older chock kept, which `chock cache clear` also removes.
pub const OLDER: &str = ".chock/verdicts.json";

/// What a gate's verdict depends on beyond chock's own code; a gate without one is never recalled.
#[derive(Debug, Clone, Copy)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag is one input a gate declares, and gates outside `run` build this struct"
)]
pub struct Reads {
    /// Every file the run's walk can see, a superset of any one gate's inputs.
    pub tree: bool,
    /// The commands whose version changes the answer. `cargo` covers the toolchain beneath it.
    pub tools: &'static [&'static str],
    /// Whether the answer comes from the project's own runner, whose tools the project must name.
    pub runner: bool,
    /// Whether the answer comes from the coverage command. Only chock's own names its tools.
    pub coverage: bool,
    /// The version of the gate's reader. Raise it when the reading changes, since chock's own
    /// version may not.
    pub reader: &'static str,
    /// Whether the answer also depends on which files the change touched.
    pub change_set: bool,
    /// Whether the answer also reads the commits above the upstream, such as their messages.
    pub commits: bool,
    /// Whether the answer comes from running the project's tests, which may read any environment
    /// variable. No key can name those, so such a gate keeps its passes and judges a failure again.
    pub tests: bool,
    /// The only files the gate reads, by their path from the root, where it names them: the tree's
    /// part of the key is then those files alone. `None` for a gate that may read any file.
    pub files: Option<fn(&Path) -> bool>,
}

impl Reads {
    /// The tree alone: no tool, runner, coverage, reader, change set, commits or tests.
    const TREE: Self = Self {
        tree: true,
        tools: &[],
        runner: false,
        coverage: false,
        reader: "",
        change_set: false,
        commits: false,
        tests: false,
        files: None,
    };

    /// A gate's answer depends on the tree and these tools only: no runner, coverage or change set.
    #[must_use]
    pub const fn tree_and(tools: &'static [&'static str]) -> Self {
        Self {
            tools,
            ..Self::TREE
        }
    }

    /// The tree alone, read by the reader `version` names.
    #[must_use]
    pub const fn tree(version: &'static str) -> Self {
        Self::tree_and(&[]).versioned(version)
    }

    /// The tree and cargo, read by the reader `version` names.
    #[must_use]
    pub const fn cargo(version: &'static str) -> Self {
        Self::tree_and(&["cargo"]).versioned(version)
    }

    /// The tree, these tools, and whatever the project says its own runner calls.
    #[must_use]
    pub const fn tree_runner_and(tools: &'static [&'static str]) -> Self {
        Self {
            runner: true,
            tests: true,
            ..Self::tree_and(tools)
        }
    }

    /// The same inputs, and whatever the coverage command calls.
    #[must_use]
    pub const fn and_coverage(self) -> Self {
        Self {
            coverage: true,
            tests: true,
            ..self
        }
    }

    /// The same inputs, with an answer that comes from running the project's tests.
    #[must_use]
    pub const fn and_tests(self) -> Self {
        Self {
            tests: true,
            ..self
        }
    }

    /// The same inputs, read by this version of the gate's reader.
    #[must_use]
    pub const fn versioned(self, reader: &'static str) -> Self {
        Self { reader, ..self }
    }

    /// The same inputs, with the tree cut to the files `keep` takes.
    #[must_use]
    pub const fn only(self, keep: fn(&Path) -> bool) -> Self {
        Self {
            files: Some(keep),
            ..self
        }
    }

    /// The same inputs, and the files the change touched.
    #[must_use]
    pub const fn and_change_set(self) -> Self {
        Self {
            change_set: true,
            ..self
        }
    }

    /// The same inputs, and the commits above the upstream: a reworded commit keeps its tree.
    #[must_use]
    pub const fn and_commits(self) -> Self {
        Self {
            commits: true,
            ..self
        }
    }
}

/// What a gate reads when its answer comes from one `outpost` call over the tree.
pub const OUTPOST: Reads = Reads::tree_and(&["outpost"]).versioned("sites-v2");

/// One kept verdict, with the key it was kept under and the key another clone would give it.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Kept {
    key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    shared: Option<String>,
    report: GateReport,
}

/// How many verdicts a gate keeps, so a tree seen before, such as another branch or another
/// worktree of the clone, still answers.
const KEPT_PER_GATE: usize = 8;

/// What one run holds that a key reads beyond the gate's own declaration.
pub struct Held<'a> {
    /// The root of the tree the run checks.
    pub root: &'a Path,
    /// The run's walk of the tree, made once when a key first asks for it.
    pub listed: &'a std::sync::OnceLock<Result<crate::project::Listing, String>>,
    /// A tool's version output, or `None` when the tool cannot answer.
    pub version_of: &'a dyn Fn(&str) -> Option<String>,
    /// What the project's runner calls, where it named them.
    pub runner_tools: &'a [String],
    /// What the coverage command calls: known for chock's own, empty for a project's.
    pub coverage_tools: &'a [String],
    /// A digest of the gate's own record. No gate reads another's.
    pub record: u64,
    /// This chock's build, from `this_build`, since a new chock may judge the same tree differently.
    pub chock: &'a str,
    /// HEAD and the upstream commit, from `vcs::tips`, for a gate that reads the commits between.
    pub tips: &'a dyn Fn() -> Option<String>,
}

impl std::fmt::Debug for Held<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Held")
            .field("root", &self.root)
            .field("listed", &self.listed)
            .field("runner_tools", &self.runner_tools)
            .field("coverage_tools", &self.coverage_tools)
            .field("record", &self.record)
            .field("chock", &self.chock)
            .finish_non_exhaustive()
    }
}

/// A digest of everything a gate's verdict depends on. `None` if any input cannot be read, since a
/// partial key could match a tree it should not.
#[must_use]
pub fn key(reads: Reads, gate: &str, held: &Held<'_>) -> Option<String> {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    held.chock.hash(&mut hasher);
    gate.hash(&mut hasher);
    held.record.hash(&mut hasher);
    for tool in reads.tools {
        tool.hash(&mut hasher);
        (held.version_of)(tool)?.hash(&mut hasher);
    }
    // A command the project chose does not show its tools in its bytes, so none named means no key.
    let chosen = [
        reads.runner.then_some(held.runner_tools),
        reads.coverage.then_some(held.coverage_tools),
    ];
    for tools in chosen {
        for tool in named(tools)? {
            tool.hash(&mut hasher);
            (held.version_of)(tool)?.hash(&mut hasher);
        }
    }
    settings(held.root).hash(&mut hasher);
    // The walk prunes `.outpost/`, so its config is named here.
    std::fs::read(held.root.join(".outpost/config.toml"))
        .ok()
        .hash(&mut hasher);
    if reads.tree {
        tree(held.root, held.listed, reads.files)?.hash(&mut hasher);
    }
    if reads.commits {
        (held.tips)()?.hash(&mut hasher);
    }
    Some(format!("{:016x}", hasher.finish()))
}

/// The tools of a command the gate runs: none where it runs no such command, and `None` where it
/// does and the tools are not named.
fn named(tools: Option<&[String]>) -> Option<&[String]> {
    match tools {
        None => Some(&[]),
        Some([]) => None,
        Some(tools) => Some(tools),
    }
}

/// Config keys that choose which gates run and when. No gate reads them, so `chock enable` and
/// `chock stage` keep every verdict.
const CHOOSES: [&str; 5] = ["$schema", "enabled", "left_off", "local_only", "stage"];

/// The config as a gate reads it: every key but those in `CHOOSES`. A file that is not a JSON
/// object is taken whole, since over-hashing costs a recall and under-hashing a wrong verdict.
fn settings(root: &Path) -> Option<String> {
    let text = std::fs::read_to_string(root.join(crate::project::config::FILE)).ok()?;
    Some(judged_by(&text).unwrap_or(text))
}

fn judged_by(config: &str) -> Option<String> {
    let mut held: serde_json::Map<String, serde_json::Value> = serde_json::from_str(config).ok()?;
    held.retain(|name, _| !CHOOSES.contains(&name.as_str()));
    Some(serde_json::Value::Object(held).to_string())
}

/// A digest of every file the run's walk sees, or of those `files` takes, by path and content, or
/// `None` if one is unreadable.
fn tree(
    root: &Path,
    listed: &std::sync::OnceLock<Result<crate::project::Listing, String>>,
    files: Option<fn(&Path) -> bool>,
) -> Option<u64> {
    let listing = crate::project::listed_once(listed, root)?;
    files.map_or_else(|| listing.digest(), |keep| listing.digest_of(&keep))
}

/// The verdict kept for this gate under this exact key, if there is one.
#[must_use]
pub fn recall(root: &Path, gate: &str, key: &str) -> Option<GateReport> {
    kept_under(root, gate, key).map(|kept| kept.report)
}

/// The pass kept for this gate under this exact key, as a commit carries it: under the key another
/// clone gives it.
#[must_use]
pub fn carried(root: &Path, gate: &str, key: &str) -> Option<committed::Carried> {
    let kept = kept_under(root, gate, key)?;
    Some(committed::Carried::new(gate, &kept.shared?, kept.report))
}

fn kept_under(root: &Path, gate: &str, key: &str) -> Option<Kept> {
    read(root, gate)?.into_iter().find(|kept| kept.key == key)
}

/// Forgets every kept verdict, and says how many there were. Nothing kept is not an error.
/// # Errors
/// The error from removing the store, when it exists and cannot be removed.
pub fn clear(root: &Path) -> std::io::Result<usize> {
    let dir = store(root);
    let gates =
        std::fs::read_dir(&dir).map_or_else(|_| Vec::new(), |each| each.flatten().collect());
    let named = |entry: &std::fs::DirEntry| {
        entry
            .path()
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
    };
    let kept = gates
        .iter()
        .filter_map(named)
        .filter_map(|gate| read(root, &gate))
        .map(|held| held.len())
        .sum();
    let gone = |result: std::io::Result<()>| match result {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    };
    gone(std::fs::remove_file(root.join(OLDER)))?;
    gone(std::fs::remove_dir_all(&dir))?;
    Ok(kept)
}

/// Whether a later run may recall this verdict of a gate that reads `reads`: not a failure of the
/// project's tests, which an environment variable may have caused, and which no key can name.
#[must_use]
pub fn recallable(reads: Option<Reads>, report: &GateReport) -> bool {
    report.verdict == Verdict::Pass || !reads.is_some_and(|reads| reads.tests)
}

/// Whether something was measured and no record waits to be written.
pub(crate) fn keepable(report: &GateReport) -> bool {
    let writes = report.tightened.is_some() || !report.new_measures.is_empty();
    report.verdict != Verdict::CannotRun && !writes
}

static KEEPING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Keeps a verdict for later runs, with the key another clone gives it where it has one. A
/// `cannot_run` is never kept, nor a verdict that leaves a record to write.
pub fn keep(root: &Path, gate: &str, key: &str, report: &GateReport) {
    if !keepable(report) {
        return;
    }
    // Gates finish in parallel, and concurrent read-modify-writes would drop each other's verdicts.
    let _one_at_a_time = KEEPING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut kept = read(root, gate).unwrap_or_default();
    let new = Kept {
        key: key.to_string(),
        shared: report.shared_key.clone(),
        report: report.clone(),
    };
    newest_first(&mut kept, new);
    // Best effort: an unwritten record only means the next run takes the verdict again.
    let _ = write(root, gate, &kept);
}

/// Puts a verdict in front of the gate's others, in place of one under the same key, and drops the
/// oldest past `KEPT_PER_GATE`.
fn newest_first(kept: &mut Vec<Kept>, new: Kept) {
    kept.retain(|old| old.key != new.key);
    kept.insert(0, new);
    kept.truncate(KEPT_PER_GATE);
}

fn read(root: &Path, gate: &str) -> Option<Vec<Kept>> {
    let text = std::fs::read_to_string(file_of(root, gate)).ok()?;
    serde_json::from_str(&text).ok()
}

/// The file of a gate's verdicts. A store that is no absolute path lies under the root, never in
/// the directory that chock started in.
fn file_of(root: &Path, gate: &str) -> std::path::PathBuf {
    root.join(store(root)).join(format!("{gate}.json"))
}

/// Writes the gate's verdicts whole, so a crash never leaves them cut. The temporary file is named
/// for this process, since another worktree's run may write the same gate at once.
fn write(root: &Path, gate: &str, kept: &[Kept]) -> Option<()> {
    let file = file_of(root, gate);
    std::fs::create_dir_all(file.parent()?).ok()?;
    let text = serde_json::to_string(kept).ok()?;
    crate::project::document::write(&file, &text).ok()
}

/// The directory of this tree's verdicts: in git's common directory where git holds the tree, so
/// each worktree of a clone reads the others' verdicts; else `FILE`. Asked once for each root.
fn store(root: &Path) -> std::path::PathBuf {
    static STORES: std::sync::Mutex<BTreeMap<std::path::PathBuf, std::path::PathBuf>> =
        std::sync::Mutex::new(BTreeMap::new());
    let mut stores = STORES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    stores
        .entry(root.to_path_buf())
        .or_insert_with(|| in_git(root).unwrap_or_else(|| root.join(FILE)))
        .clone()
}

/// What git is asked for the store: its common directory, and the tree's path in the repository.
const WHERE: [&str; 4] = [
    "rev-parse",
    "--path-format=absolute",
    "--git-common-dir",
    "--show-prefix",
];

/// `<common directory>/chock/verdicts/<the project's path in the repository>`, or `None` where git
/// does not hold the tree, or ignores it, as it does a test's tree under `target`.
fn in_git(root: &Path) -> Option<std::path::PathBuf> {
    // Miri cannot start git, and each tree it tests is scratch that git ignores.
    let asked = (!cfg!(miri)).then(|| crate::exec::run("git", &WHERE, root));
    let said = asked?.ok().filter(crate::exec::Output::success)?;
    let mut lines = said.stdout.lines();
    let (common, prefix) = (lines.next()?, lines.next().unwrap_or_default());
    let ignored = crate::project::vcs::git_on(root, None, &["check-ignore", "-q", "."]);
    (!ignored).then(|| store_in(Path::new(common), prefix))
}

/// The store for a project at `prefix` in a repository whose common directory is `common`.
fn store_in(common: &Path, prefix: &str) -> std::path::PathBuf {
    let project = prefix.trim_end_matches('/').replace('/', "+");
    let named = if project.is_empty() {
        "+"
    } else {
        project.as_str()
    };
    common.join("chock").join("verdicts").join(named)
}

/// A tool's identity for the key: its version output, binary stamp and cargo build environment.
/// The output is used whole, not parsed, so a new format changes the key instead of breaking it.
#[must_use]
pub fn installed(root: &Path, tool: &str) -> Option<String> {
    identities(root, tool).map(|(here, _)| here)
}

/// A tool's identity here, as `installed` gives it, and for another clone: the same without the
/// binary's size and time, which no other machine shares.
#[must_use]
pub fn identities(root: &Path, tool: &str) -> Option<(String, String)> {
    let (program, args) = asked(tool);
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let said = version_in(&crate::exec::run(&program, &words, root).ok()?)?;
    let home = std::env::var_os("CARGO_HOME").map(std::path::PathBuf::from);
    let flags: Vec<Option<std::ffi::OsString>> = BUILD_ENV.iter().map(std::env::var_os).collect();
    let environment = build_environment(&flags, &cargo_configs(root, home));
    Some((
        format!("{} {environment:016x}", built(&said, stamped(tool))),
        format!("{said} {environment:016x}"),
    ))
}

/// Environment variables that change how cargo builds without any file in the tree changing.
const BUILD_ENV: [&str; 6] = [
    "RUSTFLAGS",
    "RUSTDOCFLAGS",
    "CARGO_ENCODED_RUSTFLAGS",
    "CARGO_BUILD_RUSTFLAGS",
    "CARGO_BUILD_TARGET",
    "RUSTUP_TOOLCHAIN",
];

fn build_environment(flags: &[Option<std::ffi::OsString>], configs: &[std::path::PathBuf]) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    flags.hash(&mut hasher);
    for config in configs {
        std::fs::read(config).ok().hash(&mut hasher);
    }
    hasher.finish()
}

/// Every config file cargo reads for a build here: `.cargo/` in the project and each directory
/// above it, then cargo's home.
fn cargo_configs(root: &Path, home: Option<std::path::PathBuf>) -> Vec<std::path::PathBuf> {
    root.ancestors()
        .map(|dir| dir.join(".cargo"))
        .chain(home)
        .flat_map(|dir| [dir.join("config.toml"), dir.join("config")])
        .collect()
}

/// Size and mtime of the tool's binary as the process's `PATH` resolves it.
fn stamped(tool: &str) -> Option<(u64, std::time::SystemTime)> {
    binary_of(&crate::exec::search_path().unwrap_or_default(), tool)
}

/// The version plus the binary's size and mtime, since one version string can name many builds.
/// Not a hash: hashing every tool's binary on every run costs more than a rerun.
#[must_use]
fn built(said: &str, stamp: Option<(u64, std::time::SystemTime)>) -> String {
    match stamp {
        Some((bytes, at)) => format!("{said}\n{bytes} {at:?}"),
        None => said.to_string(),
    }
}

/// This chock as another clone's key names it: its version, and whether it is a debug build, which
/// only a person working on chock runs. Every machine builds a release from the same source.
pub const SHARED_BUILD: &str = if cfg!(debug_assertions) {
    concat!("chock ", env!("CARGO_PKG_VERSION"), " debug")
} else {
    concat!("chock ", env!("CARGO_PKG_VERSION"))
};

/// This chock's version and its binary's size and mtime, since each install from the main branch
/// says the same version.
#[must_use]
pub fn this_build() -> String {
    let exe = std::env::current_exe().ok();
    built(
        concat!("chock ", env!("CARGO_PKG_VERSION")),
        exe.as_deref().and_then(stamp_of),
    )
}

/// Size and mtime of `program` as `listed` resolves it, or `None` where there is no file to stat.
fn binary_of(listed: &std::ffi::OsStr, program: &str) -> Option<(u64, std::time::SystemTime)> {
    stamp_of(&which(listed, program)?)
}

fn stamp_of(binary: &Path) -> Option<(u64, std::time::SystemTime)> {
    let held = std::fs::metadata(binary).ok()?;
    Some((held.len(), held.modified().ok()?))
}

/// The first file named `program` on `listed`, or `program` itself where it is already a path.
fn which(listed: &std::ffi::OsStr, program: &str) -> Option<std::path::PathBuf> {
    if program.contains('/') {
        return Some(std::path::PathBuf::from(program));
    }
    on_path(program, listed)
        .into_iter()
        .find(|path| path.is_file())
}

/// Every place `PATH` could hold `program`, in the order a shell looks.
pub(crate) fn on_path(program: &str, path: &std::ffi::OsStr) -> Vec<std::path::PathBuf> {
    std::env::split_paths(path)
        .flat_map(|dir| {
            EXECUTABLE_SUFFIXES
                .iter()
                .map(move |suffix| dir.join(format!("{program}{suffix}")))
        })
        .collect()
}

/// Windows starts `chock.exe` when asked for `chock`; elsewhere the name is the whole file name.
#[cfg(windows)]
const EXECUTABLE_SUFFIXES: &[&str] = &["", ".exe"];
#[cfg(not(windows))]
const EXECUTABLE_SUFFIXES: &[&str] = &[""];

/// The command that asks a tool its version. A cargo subcommand is asked through cargo, since
/// `cargo-udeps --version` prints nothing; `cargo +nightly miri` names the toolchain that holds it.
#[must_use]
fn asked(tool: &str) -> (String, Vec<String>) {
    let through_cargo = tool
        .strip_prefix("cargo-")
        .or_else(|| tool.strip_prefix("cargo "));
    match through_cargo {
        Some(words) => (
            "cargo".to_string(),
            words
                .split(' ')
                .chain(["--version"])
                .map(str::to_string)
                .collect(),
        ),
        None => (tool.to_string(), vec!["--version".to_string()]),
    }
}

/// The trimmed stdout of a successful version query; `None` for a failure or an empty answer.
#[must_use]
fn version_in(out: &crate::exec::Output) -> Option<String> {
    out.success()
        .then(|| out.stdout.trim().to_string())
        .filter(|said| !said.is_empty())
}

/// The keys of one verdict: this clone's, and the one another clone gives the same verdict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct VerdictKeys {
    pub(super) here: String,
    /// `None` for a gate that reads the commits or the change, which no other clone shares, and
    /// in CI, which judges every gate again.
    pub(super) shared: Option<String>,
}

/// What this gate's verdict would be about, or `None` where it declares no inputs or one of them
/// could not be read. Either way there is then nothing to answer from, so the gate runs.
pub(super) fn keyed(gate: &Gate, ctx: &Ctx) -> Option<VerdictKeys> {
    let reads = gate.reads?;
    let tools = Answers::default();
    let chock = this_build();
    let local = Held {
        root: &ctx.root,
        listed: &ctx.listing,
        version_of: &|tool| tools.of(&ctx.root, tool).map(|(here, _)| here),
        runner_tools: &ctx.runner.tools,
        coverage_tools: &ctx.coverage.tools,
        record: super::own_record(gate, ctx),
        chock: &chock,
        tips: &|| crate::project::vcs::tips(&ctx.root),
    };
    // Another clone has no binary of this machine, and shares no verdict on the commits or the
    // change; CI judges every gate again.
    let elsewhere = Held {
        version_of: &|tool| tools.of(&ctx.root, tool).map(|(_, shared)| shared),
        chock: SHARED_BUILD,
        ..local
    };
    let alone = !reads.commits && !reads.change_set && !super::clean_when_touched(gate, ctx);
    let shared = (alone && ctx.host() == Host::Local).then(|| key_of(gate, ctx, &elsewhere));
    let system = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
    Some(VerdictKeys {
        here: key_of(gate, ctx, &local)?,
        shared: shared.flatten().map(|key| format!("{key}:{system}")),
    })
}

/// Each tool's two identities, asked once for both keys of a verdict.
#[derive(Default)]
struct Answers(std::cell::RefCell<BTreeMap<String, Option<(String, String)>>>);

impl Answers {
    fn of(&self, root: &Path, tool: &str) -> Option<(String, String)> {
        let mut found = self.0.borrow_mut();
        let held = found
            .entry(tool.to_string())
            .or_insert_with(|| identities(root, tool));
        held.clone()
    }
}

/// The key of `gate`'s verdict over what `held` names, with the gate's reader, the part, the scope
/// and the change set.
fn key_of(gate: &Gate, ctx: &Ctx, held: &Held<'_>) -> Option<String> {
    let reads = gate.reads?;
    let bare = key(reads, gate.name, held)?;
    let key = super::key_format(gate, reads.reader, ctx.host(), &bare);
    let key = super::with_scope(gate.name, ctx, super::with_part(gate, ctx, key));
    super::with_change_set(gate, ctx, key)
}

/// The verdict this clone kept, else the pass a commit carries under the shared key, kept here too.
pub(super) fn recalled(gate: &Gate, ctx: &Ctx, keys: &VerdictKeys) -> Option<GateReport> {
    recall(&ctx.root, gate.name, &keys.here).or_else(|| {
        let shared = keys.shared.as_deref()?;
        let held = std::fs::read_to_string(ctx.root.join(committed::FILE)).ok()?;
        let mut carried = committed::recall(&held, gate.name, shared)?;
        carried.shared_key.clone_from(&keys.shared);
        keep(&ctx.root, gate.name, &keys.here, &carried);
        Some(carried)
    })
}

/// The passes this clone kept for the tree as it is now, of these gates, as a commit carries them.
#[must_use]
pub fn kept_passes(gates: &[&Gate], ctx: &Ctx) -> Vec<committed::Carried> {
    let kept = |gate: &&Gate| carried(&ctx.root, gate.name, &keyed(gate, ctx)?.here);
    gates.iter().filter_map(kept).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_verdict_is_kept_only_where_it_measured_and_left_no_record_to_write() {
        let mut passed = GateReport::new("crap", Verdict::Pass, "chock run crap");
        assert!(keepable(&passed));
        passed.tightened = Some(crate::run::baseline::Series::new());
        assert!(!keepable(&passed));
        let blocked = GateReport::new("crap", Verdict::CannotRun, "chock run crap");
        assert!(!keepable(&blocked));
    }

    type Listed = std::sync::OnceLock<Result<crate::project::Listing, String>>;

    #[expect(
        clippy::unnecessary_wraps,
        reason = "it stands in for `Held::version_of`, which returns an `Option`"
    )]
    fn one_version(tool: &str) -> Option<String> {
        Some(format!("{tool} 1.0.0"))
    }

    /// What a run holds over `root`: every tool at one version, no tool the project named, no
    /// record.
    fn held<'a>(root: &'a Path, listed: &'a Listed) -> Held<'a> {
        Held {
            root,
            listed,
            version_of: &one_version,
            runner_tools: &[],
            coverage_tools: &[],
            record: 0,
            chock: "chock 1.0.0",
            tips: &|| Some("head upstream".to_string()),
        }
    }

    #[test]
    fn what_a_run_holds_shows_its_inputs_but_not_its_functions() {
        let listed = Listed::new();
        let shown = format!("{:?}", held(Path::new("/w"), &listed));
        assert!(
            shown.starts_with(r#"Held { root: "/w", listed: "#),
            "{shown}"
        );
        let rest = r#"runner_tools: [], coverage_tools: [], record: 0, chock: "chock 1.0.0", .. }"#;
        assert!(shown.ends_with(rest), "{shown}");
    }

    fn keyed(root: &Path, tools: &'static [&'static str]) -> Option<String> {
        key(Reads::tree_and(tools), "probe", &held(root, &Listed::new()))
    }

    fn passed() -> GateReport {
        GateReport::new("probe", Verdict::Pass, "chock run probe")
    }

    /// A verdict that measured nothing, or that leaves a record to write, is no answer to keep.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn only_a_measured_verdict_with_nothing_left_to_write_is_kept() {
        let dir = crate::testdir::tree("verdicts", &[]);
        let stopped = GateReport::new("probe", Verdict::CannotRun, "chock run probe");
        let writes = GateReport {
            tightened: Some(crate::run::baseline::Series::new()),
            ..passed()
        };
        for report in [stopped, writes] {
            keep(&dir, "probe", "k", &report);
            assert_eq!(recall(&dir, "probe", "k"), None);
        }
        keep(&dir, "probe", "k", &passed());
        assert_eq!(recall(&dir, "probe", "k"), Some(passed()));
    }

    #[test]
    fn a_versioned_read_names_its_reader_and_keeps_its_inputs() {
        for plain in [
            Reads::tree_and(&["cargo"]),
            Reads::tree_runner_and(&["cargo"]),
        ] {
            assert_eq!(plain.reader, "");
            let versioned = plain.versioned("features-v1");
            assert_eq!(versioned.reader, "features-v1");
            let same = |one: Reads, other: Reads| format!("{one:?}") == format!("{other:?}");
            assert!(same(
                Reads {
                    reader: "",
                    ..versioned
                },
                plain
            ));
            let narrowed = plain.and_change_set();
            assert!(narrowed.change_set && !plain.change_set);
            assert!(same(
                Reads {
                    change_set: false,
                    ..narrowed
                },
                plain
            ));
        }
    }

    #[test]
    fn two_builds_a_tool_gives_one_version_string_for_do_not_key_alike() {
        let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        let later = at + std::time::Duration::from_secs(60);
        let said = "outpost 0.1.0";
        assert_ne!(built(said, Some((90, at))), built(said, Some((90, later))));
        assert_ne!(built(said, Some((90, at))), built(said, Some((91, at))));
        assert_eq!(built(said, Some((90, at))), built(said, Some((90, at))));
    }

    /// Dropping the key instead would stop every recall for such a tool.
    #[test]
    fn a_tool_with_no_binary_to_stat_is_still_keyed_by_what_it_says() {
        assert_eq!(built("typos 1.16.0", None), "typos 1.16.0");
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_gate_that_reads_a_tool_keys_on_what_that_tool_answered() {
        let dir = crate::testdir::tree("verdicts", &[("src/a.rs", "fn a() {}\n")]);
        let bare = keyed(&dir, &[]).unwrap();
        let with_tool = keyed(&dir, &["clippy-driver"]).unwrap();
        assert_ne!(with_tool, bare);
        assert_ne!(keyed(&dir, &["kani"]).unwrap(), with_tool);
    }

    /// The way a shell resolves it, so the binary stamped is the one that runs.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_tool_is_found_at_the_first_path_entry_that_holds_it() {
        let dir = crate::testdir::tree("verdicts", &[("early/outpost", ""), ("late/outpost", "")]);
        let listed = std::env::join_paths([dir.join("late"), dir.join("early")]).unwrap();
        assert_eq!(
            which(&listed, "outpost"),
            Some(dir.join("late").join("outpost"))
        );
        assert_eq!(which(&listed, "nothing-installs-this"), None);
    }

    #[test]
    fn a_tool_named_by_its_path_is_not_looked_for_on_the_path() {
        assert_eq!(
            which(std::ffi::OsStr::new(""), "/opt/outpost/bin/outpost"),
            Some(std::path::PathBuf::from("/opt/outpost/bin/outpost"))
        );
    }

    /// A split on `:` would cut a Windows drive letter off its path.
    #[test]
    fn path_entries_are_split_by_the_platforms_separator_and_kept_in_order() {
        let listed = std::env::join_paths(["first", "second"]).unwrap();
        let found = on_path("tool", &listed);
        assert_eq!(found.first(), Some(&Path::new("first").join("tool")));
        assert!(
            found.contains(&Path::new("second").join("tool")),
            "{found:?}"
        );
        assert!(
            !found
                .iter()
                .any(|candidate| candidate.starts_with("first:second")),
            "{found:?}"
        );
    }

    /// Uses the real `PATH`, which holds `cargo` whenever this suite runs.
    #[test]
    #[cfg_attr(
        all(miri, windows),
        ignore = "Miri finds no `PATH`: Windows spells it `Path`"
    )]
    fn the_tool_a_run_would_start_is_the_one_stamped() {
        assert!(stamped("cargo").is_some());
        assert_eq!(stamped("nothing-installs-this-either"), None);
    }

    #[test]
    fn cargo_config_is_read_from_the_project_up_and_then_from_cargo_home() {
        let found = cargo_configs(Path::new("/w/app"), Some(std::path::PathBuf::from("/h")));
        let shown: Vec<String> = found
            .iter()
            .map(|p| p.display().to_string().replace('\\', "/"))
            .collect();
        assert_eq!(
            shown,
            [
                "/w/app/.cargo/config.toml",
                "/w/app/.cargo/config",
                "/w/.cargo/config.toml",
                "/w/.cargo/config",
                "/.cargo/config.toml",
                "/.cargo/config",
                "/h/config.toml",
                "/h/config",
            ]
        );
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_changed_cargo_config_or_flag_changes_the_build_environment() {
        let dir = crate::testdir::make("verdicts-build-environment");
        let config = dir.join(".cargo/config.toml");
        std::fs::create_dir_all(config.parent().unwrap()).unwrap();
        let configs = cargo_configs(&dir, None);
        std::fs::write(&config, "[build]\nrustflags = []\n").unwrap();
        let before = build_environment(&[None], &configs);
        assert_eq!(
            build_environment(&[None], &configs),
            before,
            "nothing moved"
        );
        std::fs::write(&config, "[build]\nrustflags = [\"-Dwarnings\"]\n").unwrap();
        let edited = build_environment(&[None], &configs);
        assert_ne!(edited, before, "the config changed");
        assert_ne!(
            build_environment(&[Some("-Dwarnings".into())], &configs),
            edited
        );
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn the_stamp_is_the_binarys_own_size_and_a_missing_tool_has_none() {
        let dir = crate::testdir::tree("verdicts", &[("bin/outpost", "0123456789")]);
        let listed = dir.join("bin").into_os_string();
        assert_eq!(
            binary_of(&listed, "outpost").map(|(bytes, _)| bytes),
            Some(10)
        );
        assert_eq!(binary_of(&listed, "nothing-installs-this"), None);
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_tree_that_has_not_moved_keys_the_same_and_one_that_has_does_not() {
        let dir = crate::testdir::tree("verdicts", &[("src/a.rs", "fn a() {}\n")]);
        let first = keyed(&dir, &[]).unwrap();
        assert_eq!(keyed(&dir, &[]).unwrap(), first);
        std::fs::write(dir.join("src/a.rs"), "fn a() { }\n").unwrap();
        assert_ne!(keyed(&dir, &[]).unwrap(), first);
    }

    /// The digest is over the walk, not the index, so an untracked file counts.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_file_nothing_tracks_still_changes_the_key() {
        let dir = crate::testdir::tree("verdicts", &[("src/a.rs", "fn a() {}\n")]);
        let first = keyed(&dir, &[]).unwrap();
        std::fs::write(dir.join("src/b.rs"), "fn b() {}\n").unwrap();
        assert_ne!(keyed(&dir, &[]).unwrap(), first);
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn moving_a_file_without_changing_a_byte_changes_the_key() {
        let dir = crate::testdir::tree("verdicts", &[("src/a.rs", "fn a() {}\n")]);
        let first = keyed(&dir, &[]).unwrap();
        std::fs::rename(dir.join("src/a.rs"), dir.join("src/b.rs")).unwrap();
        assert_ne!(keyed(&dir, &[]).unwrap(), first);
    }

    /// A gate that reads the commits keys on HEAD and the upstream, so a reworded commit with the
    /// same tree recalls nothing; a gate that reads only the tree still recalls.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_new_head_or_upstream_changes_the_key_only_of_a_gate_that_reads_the_commits() {
        let dir = crate::testdir::tree("verdicts", &[("src/a.rs", "fn a() {}\n")]);
        let listed = Listed::new();
        let keyed = |reads: Reads, tips: Option<&'static str>| {
            let said = move || tips.map(str::to_string);
            let run = Held {
                tips: &said,
                ..held(&dir, &listed)
            };
            key(reads, "probe", &run)
        };
        let commits = Reads::tree_and(&[]).and_commits();
        let first = keyed(commits, Some("head upstream"));
        assert!(first.is_some());
        assert_ne!(keyed(commits, Some("reworded upstream")), first);
        assert_ne!(keyed(commits, Some("head moved")), first);
        assert_eq!(keyed(commits, None), None, "unread tips leave no key");
        let tree = Reads::tree_and(&[]);
        assert_eq!(
            keyed(tree, Some("reworded moved")),
            keyed(tree, Some("head upstream"))
        );
        assert!(keyed(tree, None).is_some());
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_new_tool_version_or_a_new_build_of_chock_changes_the_key() {
        let dir = crate::testdir::tree("verdicts", &[("src/a.rs", "fn a() {}\n")]);
        let reads = Reads::tree_and(&["cargo"]);
        let listed = Listed::new();
        let built = |version: &'static str, chock: &str| {
            let said = move |_: &str| Some(version.to_string());
            let run = Held {
                version_of: &said,
                chock,
                ..held(&dir, &listed)
            };
            key(reads, "probe", &run)
        };
        let one = built("cargo 1.90.0", "chock 1.0.0\n90 1");
        assert!(one.is_some());
        assert_ne!(one, built("cargo 1.91.0", "chock 1.0.0\n90 1"));
        assert_ne!(one, built("cargo 1.90.0", "chock 1.0.0\n90 2"));
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot stat the binary it runs")]
    fn this_build_holds_the_version_and_the_stamp_of_the_running_binary() {
        let running = this_build();
        assert!(
            running.starts_with(concat!("chock ", env!("CARGO_PKG_VERSION"), "\n")),
            "{running}"
        );
    }

    #[test]
    fn a_cargo_subcommand_is_asked_the_way_cargo_asks_it() {
        assert_eq!(
            asked("cargo-udeps"),
            (
                "cargo".to_string(),
                vec!["udeps".to_string(), "--version".to_string()]
            )
        );
        assert_eq!(
            asked("cargo +nightly miri"),
            (
                "cargo".to_string(),
                vec![
                    "+nightly".to_string(),
                    "miri".to_string(),
                    "--version".to_string()
                ]
            )
        );
        assert_eq!(
            asked("kani"),
            ("kani".to_string(), vec!["--version".to_string()])
        );
    }

    /// A gate reading the runner, or the coverage command, has no key until its tools are named; a
    /// project's own command names none. A gate that runs no coverage keys without them.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_gate_reading_the_runner_has_no_key_until_its_tools_are_named() {
        let dir = crate::testdir::tree("verdicts", &[("src/a.rs", "fn a() {}\n")]);
        let listed = Listed::new();
        let keyed = |coverage: bool, tools: &[String]| {
            let base = held(&dir, &listed);
            let (reads, run) = if coverage {
                let reads = Reads::tree_and(&["cargo"]).and_coverage();
                (
                    reads,
                    Held {
                        coverage_tools: tools,
                        ..base
                    },
                )
            } else {
                (
                    Reads::tree_runner_and(&["cargo"]),
                    Held {
                        runner_tools: tools,
                        ..base
                    },
                )
            };
            key(reads, "probe", &run)
        };
        let named = [
            ("kani", "clippy-driver"),
            ("cargo-llvm-cov", "cargo-tarpaulin"),
        ];
        for (coverage, (first, other)) in [false, true].into_iter().zip(named) {
            assert_eq!(
                keyed(coverage, &[]),
                None,
                "nothing named, so nothing to key on"
            );
            let first = keyed(coverage, &[first.to_string()]).unwrap();
            assert_ne!(keyed(coverage, &[other.to_string()]).unwrap(), first);
        }
        let named = keyed(true, &["cargo-llvm-cov".to_string()]).unwrap();
        let plain = key(Reads::tree_and(&["cargo"]), "probe", &held(&dir, &listed));
        assert!(plain.is_some_and(|plain| plain != named));
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_named_tool_that_says_nothing_leaves_no_key() {
        let dir = crate::testdir::tree("verdicts", &[("src/a.rs", "fn a() {}\n")]);
        let listed = Listed::new();
        let only_cargo = |tool: &str| (tool == "cargo").then(|| "cargo 1.90.0".to_string());
        let tools = ["kani".to_string()];
        let run = Held {
            version_of: &only_cargo,
            runner_tools: &tools,
            ..held(&dir, &listed)
        };
        assert_eq!(key(Reads::tree_runner_and(&["cargo"]), "probe", &run), None);
        assert!(key(Reads::tree_and(&["cargo"]), "probe", &run).is_some());
    }

    fn said(code: i32, stdout: &str) -> crate::exec::Output {
        crate::exec::Output::of(Some(code), stdout, "")
    }

    /// An empty answer would key every version of the tool alike.
    #[test]
    fn a_tool_that_answers_with_silence_is_read_as_no_version_at_all() {
        assert_eq!(version_in(&said(0, "")), None);
        assert_eq!(version_in(&said(0, "  \n ")), None);
        assert_eq!(
            version_in(&said(0, "kani 0.68.0\n")),
            Some("kani 0.68.0".to_string())
        );
        assert_eq!(version_in(&said(1, "kani 0.68.0")), None);
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_tool_that_says_nothing_leaves_no_key_at_all() {
        let dir = crate::testdir::tree("verdicts", &[("src/a.rs", "fn a() {}\n")]);
        let listed = Listed::new();
        let silent = Held {
            version_of: &|_| None,
            ..held(&dir, &listed)
        };
        assert_eq!(key(Reads::tree_and(&["cargo"]), "probe", &silent), None);
    }

    /// A ratchet's verdict is a comparison against its record.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_new_record_and_another_gate_each_change_the_key() {
        let dir = crate::testdir::tree("verdicts", &[("src/a.rs", "fn a() {}\n")]);
        let listed = Listed::new();
        let reads = Reads::tree_and(&[]);
        let first = key(reads, "probe", &held(&dir, &listed)).unwrap();
        let recorded = Held {
            record: 7,
            ..held(&dir, &listed)
        };
        assert_ne!(key(reads, "probe", &recorded).unwrap(), first);
        assert_ne!(key(reads, "other", &held(&dir, &listed)).unwrap(), first);
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_config_key_a_gate_reads_changes_the_key_and_one_that_chooses_gates_does_not() {
        let dir = crate::testdir::tree("verdicts", &[]);
        // Without the tree, whose walk may see the config file too.
        let apart = Reads {
            tree: false,
            ..Reads::tree_and(&[])
        };
        let with = |config: &str| {
            crate::testdir::scratch::put(&dir, crate::project::config::FILE, config);
            key(apart, "probe", &held(&dir, &Listed::new())).unwrap()
        };
        let first = with(r#"{"enabled":["slop"],"strict":["slop"]}"#);
        let chosen = r#"{"enabled":["lint"],"stage":{"lint":"push"},"strict":["slop"]}"#;
        assert_eq!(with(chosen), first);
        assert_ne!(with(r#"{"enabled":["slop"],"strict":[]}"#), first);
        // Not an object, so it is taken whole and any byte moves the key.
        assert_ne!(with("[1]"), with("[1] "));
    }

    #[test]
    fn only_the_keys_a_gate_reads_are_left_of_a_config() {
        let config = r#"{"$schema":"s","enabled":["a"],"left_off":{},"strict":["b"]}"#;
        assert_eq!(judged_by(config).as_deref(), Some(r#"{"strict":["b"]}"#));
        assert_eq!(judged_by("not json"), None);
    }

    /// A record that cannot be read recalls nothing and does not stop the run.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_verdict_is_recalled_only_under_the_key_it_was_kept_with() {
        let unread = format!("{FILE}/probe.json");
        let dir = crate::testdir::tree("verdicts", &[(&unread, "{ not json")]);
        assert_eq!(recall(&dir, "probe", "abc"), None);
        keep(&dir, "probe", "abc", &passed());
        assert_eq!(
            recall(&dir, "probe", "abc").map(|r| r.verdict),
            Some(Verdict::Pass)
        );
        assert_eq!(recall(&dir, "probe", "def"), None);
        assert_eq!(recall(&dir, "other", "abc"), None);
    }

    /// A failure of the project's tests may come from an environment variable that no key names.
    #[test]
    fn only_a_pass_of_a_gate_that_runs_the_tests_is_recalled() {
        let tripped = GateReport::new("probe", Verdict::Tripped, "chock run probe");
        let runs = Reads::tree_runner_and(&["cargo"]);
        assert!(recallable(Some(runs), &passed()));
        assert!(!recallable(Some(runs), &tripped));
        assert!(!recallable(
            Some(Reads::tree_and(&[]).and_coverage()),
            &tripped
        ));
        assert!(!recallable(
            Some(Reads::tree_and(&[]).and_tests()),
            &tripped
        ));
        assert!(recallable(Some(Reads::tree_and(&["cargo"])), &tripped));
        let mut running: Vec<&str> = (crate::gates::registry().iter())
            .filter(|gate| gate.reads.is_some_and(|reads| reads.tests))
            .map(|gate| gate.name)
            .collect();
        running.sort_unstable();
        let named = ["coverage", "crap", "idempotent", "miri", "mutest", "test"];
        assert_eq!(running, named);
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_gate_keeps_its_newest_verdicts_and_drops_the_oldest_past_the_limit() {
        let dir = crate::testdir::tree("verdicts", &[]);
        for key in ["k1", "k2", "k3", "k4", "k5", "k6", "k7", "k8", "k9"] {
            keep(&dir, "probe", key, &passed());
        }
        assert_eq!(recall(&dir, "probe", "k1"), None, "nine were kept");
        assert!(recall(&dir, "probe", "k2").is_some() && recall(&dir, "probe", "k9").is_some());
        // Kept again under a key the gate holds, a verdict takes that key's place.
        keep(&dir, "probe", "k2", &passed());
        assert!(recall(&dir, "probe", "k3").is_some(), "a rewrite evicted");
        keep(&dir, "probe", "k10", &passed());
        assert_eq!(recall(&dir, "probe", "k3"), None, "the oldest stayed");
        assert!(recall(&dir, "probe", "k2").is_some());
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn clearing_removes_every_kept_verdict_and_says_how_many() {
        let dir = crate::testdir::tree("verdicts", &[]);
        assert_eq!(clear(&dir).unwrap(), 0, "nothing kept is not an error");
        keep(&dir, "probe", "k1", &passed());
        keep(&dir, "probe", "k2", &passed());
        keep(&dir, "other", "k1", &passed());
        std::fs::write(dir.join(OLDER), "{}").unwrap();
        assert_eq!(clear(&dir).unwrap(), 3);
        assert_eq!(recall(&dir, "probe", "k1"), None);
        assert!(!dir.join(FILE).exists() && !dir.join(OLDER).exists());
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot open a directory")]
    fn a_record_that_cannot_be_removed_is_an_error() {
        let dir = crate::testdir::tree("verdicts", &[]);
        std::fs::create_dir_all(dir.join(OLDER)).unwrap();
        assert!(clear(&dir).is_err(), "the older file is a directory");
    }

    /// Its findings hold until the tree moves, so re-running only fails the same way.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_tripped_verdict_is_kept_like_a_passing_one() {
        let dir = crate::testdir::tree("verdicts", &[]);
        let mut tripped = GateReport::new("probe", Verdict::Tripped, "chock run probe");
        tripped.findings = vec![crate::run::report::Finding::at("src/a.rs", "too long")];
        keep(&dir, "probe", "abc", &tripped);
        let back = recall(&dir, "probe", "abc").unwrap();
        assert_eq!(back.verdict, Verdict::Tripped);
        assert_eq!(
            back.findings
                .iter()
                .map(crate::run::report::Finding::render)
                .collect::<Vec<_>>(),
            vec!["src/a.rs: too long"]
        );
    }
}
