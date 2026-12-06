//! Which version control system holds this tree, and everything chock asks it: what is tracked,
//! what is committed but unsent, and where git keeps its hooks. No other module runs git.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::exec;
use crate::run::Host;

mod hooks;
#[cfg(test)]
use hooks::{
    DECLARED_HOOKS_SINCE, confirm_declared_hooks, read_git_hook_declarations, read_hooks_path,
    read_version,
};
pub use hooks::{
    GitHook, clear_hooks_path, declare_hook, declares_hooks, git_hook_declarations, hooks_path,
    point_hooks_at, runs_declared_hooks,
};

/// A version control system, serialised lower-case as a project writes it in its config.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Git, whose tool is `git`.
    Git,
    /// Outpost, whose tool is `outpost`.
    Outpost,
}

impl Kind {
    /// The first system holding the tree, git first; `live_holder` decides between two.
    #[must_use]
    pub fn of(root: &Path) -> Option<Self> {
        holders(root).into_iter().next()
    }

    /// The file each tool reads for paths to ignore; Outpost does not read `.gitignore`.
    #[must_use]
    pub fn ignore_file(self) -> &'static str {
        match self {
            Self::Git => ".gitignore",
            Self::Outpost => ".outpostignore",
        }
    }

    /// The program that runs the system's commands.
    #[must_use]
    pub fn command(self) -> &'static str {
        match self {
            Self::Git => "git",
            Self::Outpost => "outpost",
        }
    }
}

/// Every system holding this tree, git first. Both can, since `outpost setup` leaves git in place.
#[must_use]
pub fn holders(root: &Path) -> Vec<Kind> {
    let mut held = Vec::new();
    // A worktree's `.git` is a file rather than a directory, so existence is the question.
    if root.join(".git").exists() {
        held.push(Kind::Git);
    }
    if holds_outpost(root) {
        held.push(Kind::Outpost);
    }
    held
}

/// The file that makes `.outpost` a repository. Outpost passes over a `.outpost` without it and
/// searches upward.
const OUTPOST_MARKER: &str = "config.toml";

/// Makes a test directory read as Outpost-held, without spawning outpost inside chock's own tree.
#[cfg(test)]
pub fn pretend_outpost_holds(root: &Path) {
    let held = root.join(".outpost");
    let _ = std::fs::create_dir_all(&held);
    let _ = std::fs::write(held.join(OUTPOST_MARKER), "");
}

/// Runs `outpost hooks trust`. Outpost runs a declared hook only once its file's hash is trusted,
/// and an edit untrusts it.
pub fn trust_declared_hooks(root: &Path) -> bool {
    succeeds("outpost", &["hooks", "trust"], root)
}

/// Whether `program` ran in `root` and exited 0.
fn succeeds(program: &str, args: &[&str], root: &Path) -> bool {
    exec::run(program, args, root).is_ok_and(|out| out.success())
}

/// What outpost makes of the declared hooks: `absent`, `untrusted`, `trusted` or `changed`, or
/// `None` where outpost did not answer.
#[must_use]
pub fn declared_hook_standing(root: &Path) -> Option<String> {
    standing(&exec::run("outpost", &["hooks", "list", "--json"], root).ok()?)
}

#[derive(Deserialize)]
struct Declared {
    standing: String,
}

/// The standing in `hooks list --json` stdout, read even on a non-zero exit.
fn standing(out: &exec::Output) -> Option<String> {
    serde_json::from_str::<Declared>(&out.stdout)
        .ok()
        .map(|read| read.standing)
}

/// The most tracked files chock enumerates.
pub const MAX_TRACKED: usize = 50_000;

/// Every file the repository tracks, relative to the root; `Err` outside a repository.
/// # Errors
/// When no repository holds the tree, or its tool fails.
pub fn tracked(root: &Path, held: Option<Kind>) -> Result<Vec<String>, String> {
    by_holder(
        held,
        "no repository here, so nothing says which files are tracked",
        root,
        |root| read_nul(&exec::tool(root, "git", &["ls-files", "-z"])?, NOT_LISTED),
        |root| read_outpost(&exec::tool(root, "outpost", &["tree", "--json"])?),
    )
}

/// What git says where `ls-files` finds no repository.
const NOT_LISTED: &str = "git ls-files read no repository here";

/// The answer of git or Outpost about `root`, whichever holds it; `none` where neither does.
fn by_holder<T>(
    held: Option<Kind>,
    none: &str,
    root: &Path,
    git: impl FnOnce(&Path) -> Result<T, String>,
    outpost: impl FnOnce(&Path) -> Result<T, String>,
) -> Result<T, String> {
    match held {
        None => Err(none.to_string()),
        Some(Kind::Git) => git(root),
        Some(Kind::Outpost) => outpost(root),
    }
}

/// `out` where its tool succeeded; else `what`, with the reason it failed.
fn answered<'a>(out: &'a exec::Output, what: &str) -> Result<&'a exec::Output, String> {
    if out.success() {
        Ok(out)
    } else {
        Err(reason(what, out))
    }
}

/// The paths a git command prints with `-z`, which ends each with a NUL.
fn nul_paths(text: &str) -> impl Iterator<Item = &str> {
    text.split('\0').filter(|path| !path.is_empty())
}

/// What git prints where it starts and succeeds.
fn git_said(root: &Path, args: &[&str]) -> Option<String> {
    let out = exec::run("git", args, root).ok()?;
    out.success().then_some(out.stdout)
}

/// Every path, or an error past `MAX_TRACKED` rather than a silently truncated list.
fn enumerated<'a>(paths: impl Iterator<Item = &'a str>) -> Result<Vec<String>, String> {
    // Counted before any is copied, so a refusal allocates no path.
    let held: Vec<&str> = paths.take(MAX_TRACKED + 1).collect();
    if held.len() > MAX_TRACKED {
        return Err(format!(
            "this repository tracks more than {MAX_TRACKED} files, which chock will not enumerate"
        ));
    }
    Ok(held.into_iter().map(str::to_string).collect())
}

/// The paths a git command printed with `-z`, so a path holding a newline stays one path; `why`
/// where git failed.
fn read_nul(out: &exec::Output, why: &str) -> Result<Vec<String>, String> {
    enumerated(nul_paths(&answered(out, why)?.stdout))
}

/// `outpost tree --json`, which nests a directory's entries under it rather than listing paths.
fn read_outpost(out: &exec::Output) -> Result<Vec<String>, String> {
    let out = answered(out, "outpost could not read the tree")?;
    let mut found = serde_json::from_str(&out.stdout)
        .and_then(files_in)
        .map_err(|e| format!("outpost printed a tree chock cannot read: {e}"))?;
    found.sort();
    enumerated(found.iter().map(String::as_str))
}

/// The files of `outpost tree --json`. A newer Outpost lists each entry with its path from the
/// root; an older one nests each directory's entries under it.
fn files_in(tree: serde_json::Value) -> Result<Vec<String>, serde_json::Error> {
    let mut found = Vec::new();
    if tree.is_array() {
        let entries: Vec<Listed> = serde_json::from_value(tree)?;
        let files = entries.into_iter().filter(|entry| entry.kind == "File");
        found.extend(files.map(|entry| entry.path));
    } else {
        paths(&serde_json::from_value(tree)?, "", &mut found);
    }
    Ok(found)
}

/// One entry of a newer Outpost's tree: a `File` or a `Dir`, at its path from the root.
#[derive(Deserialize)]
struct Listed {
    path: String,
    kind: String,
}

/// One node of `outpost tree --json`, of the two variants that carry a path.
#[derive(Deserialize)]
struct Node {
    node: Entry,
    #[serde(default)]
    children: Vec<Node>,
}

/// A node's payload. `Other` takes the `Commit` and `VNode` wrappers, which carry payloads too.
#[derive(Deserialize)]
enum Entry {
    File {
        node: Named,
    },
    Directory {
        node: Named,
    },
    #[serde(untagged)]
    Other(serde::de::IgnoredAny),
}

#[derive(Deserialize)]
struct Named {
    name: String,
}

/// Collects the file paths under `node`. The root directory is named `""`, so `join` skips it.
fn paths(node: &Node, at: &str, into: &mut Vec<String>) {
    let here = match &node.node {
        Entry::File { node } => {
            into.push(join(at, &node.name));
            return;
        }
        Entry::Directory { node } => join(at, &node.name),
        Entry::Other(_) => at.to_string(),
    };
    for child in &node.children {
        paths(child, &here, into);
    }
}

fn join(at: &str, name: &str) -> String {
    match (at.is_empty(), name.is_empty()) {
        (true, _) => name.to_string(),
        (_, true) => at.to_string(),
        _ => format!("{at}/{name}"),
    }
}

/// What git counts behind HEAD: the commits that change a file, from the top of the repository.
/// One that changes none holds nothing to scan, and Outpost stores none when it mirrors git.
const CHANGING: [&str; 6] = ["rev-list", "--count", "--full-history", "HEAD", "--", ":/"];

/// How many commits that change a file the system holding this tree can walk back from HEAD.
/// # Errors
/// When no repository holds the tree, or its tool fails.
pub fn commits(root: &Path, held: Option<Kind>) -> Result<u64, String> {
    match held {
        None => Err("no repository here, so nothing says how many commits there are".to_string()),
        Some(kind) => commits_of(root, kind),
    }
}

/// The commit count in one named system, so a tree both hold can ask each.
fn commits_of(root: &Path, kind: Kind) -> Result<u64, String> {
    match kind {
        Kind::Git => read_git_count(&exec::tool(root, "git", &CHANGING)?),
        Kind::Outpost => read_outpost_count(&exec::tool(
            root,
            "outpost",
            &["log", "--oneline", "-n", COUNTED],
        )?),
    }
}

/// Which repository a run reads: the config's `vcs` if set, else `live_holder`.
#[must_use]
pub fn holding(root: &Path, said: Option<&crate::project::config::Config>) -> Option<Kind> {
    said.and_then(|set| set.vcs).or_else(|| live_holder(root))
}

/// Which system's history a gate should read. Where both hold the tree, the longer history is live
/// and the shorter a mirror.
#[must_use]
pub fn live_holder(root: &Path) -> Option<Kind> {
    match holders(root).as_slice() {
        // Git finds a repository above a project holding none itself, as a nested crate does. Its
        // walk stops at `GIT_CEILING_DIRECTORIES`, which keeps test scratch out of this one.
        [] => succeeds("git", &["rev-parse", "--show-toplevel"], root).then_some(Kind::Git),
        [only] => Some(*only),
        // Measured rather than preferring one: either system can be the mirror.
        _ => Some(live(
            commits_of(root, Kind::Git).ok(),
            commits_of(root, Kind::Outpost).ok(),
        )),
    }
}

/// The git repository above a project that holds none itself, and the project's path within it
/// with `/` between its parts; `None` where git finds no repository or the project is at its top.
#[must_use]
pub fn enclosing_git(root: &Path) -> Option<(std::path::PathBuf, String)> {
    let said = git_said(root, &["rev-parse", "--show-toplevel", "--show-prefix"])?;
    let mut lines = said.lines();
    let top = std::path::PathBuf::from(lines.next()?);
    let below = lines.next()?.trim_end_matches('/').to_string();
    (!below.is_empty()).then_some((top, below))
}

/// The repository's root directory; a path outside it is missing from a fresh clone.
#[must_use]
pub fn repository_root(root: &Path, held: Option<Kind>) -> Option<std::path::PathBuf> {
    match held? {
        Kind::Git => git_said(root, &["rev-parse", "--show-toplevel"])
            .map(|top| std::path::PathBuf::from(top.trim())),
        Kind::Outpost => root
            .ancestors()
            .find(|dir| holds_outpost(dir))
            .map(Path::to_path_buf),
    }
}

/// The directory whose `.outpost` is this tree's Outpost repository: the tree, else for a git
/// worktree (its `.git` is a file) the main checkout, since a worktree's `.outpost` holds none.
#[must_use]
pub fn outpost_home(root: &Path) -> Option<std::path::PathBuf> {
    if holds_outpost(root) {
        return Some(root.to_path_buf());
    }
    if !root.join(".git").is_file() {
        return None;
    }
    let asked = ["rev-parse", "--path-format=absolute", "--git-common-dir"];
    let main = main_checkout(&exec::run("git", &asked, root).ok()?)?;
    holds_outpost(&main).then_some(main)
}

/// The checkout that owns git's common directory; `None` when git failed or the repository is
/// bare, since a bare repository has no checkout.
fn main_checkout(out: &exec::Output) -> Option<std::path::PathBuf> {
    let common = Path::new(out.stdout.trim());
    let checked_out = out.success() && common.file_name() == Some(std::ffi::OsStr::new(".git"));
    checked_out
        .then(|| common.parent())
        .flatten()
        .map(Path::to_path_buf)
}

fn holds_outpost(dir: &Path) -> bool {
    dir.join(".outpost").join(OUTPOST_MARKER).is_file()
}

/// The pathspec a project's commits are read over: none at the repository root, `.` below it, so a
/// nested crate answers only for its own commits.
fn own_paths(root: &Path) -> &'static [&'static str] {
    let below = exec::run("git", &["rev-parse", "--show-prefix"], root)
        .is_ok_and(|out| out.success() && !out.stdout.trim().is_empty());
    if below { &["--", "."] } else { &[] }
}

/// The system with the longer history, git when level, since a mirror falls behind its source.
#[must_use]
fn live(git: Option<u64>, outpost: Option<u64>) -> Kind {
    match (git, outpost) {
        (Some(git), Some(outpost)) if outpost > git => Kind::Outpost,
        // A git that cannot count is an empty export beside outpost's history.
        (None, Some(_)) => Kind::Outpost,
        _ => Kind::Git,
    }
}

/// Where counting outpost's history stops.
const COUNTED: &str = "100000";

/// `git rev-list --count` prints the number and nothing else. A repository holding no commit
/// has no HEAD and git refuses, rather than answering zero.
fn read_git_count(out: &exec::Output) -> Result<u64, String> {
    let printed = answered(out, "git could not count the commits behind HEAD")?
        .stdout
        .trim();
    printed
        .parse()
        .map_err(|e| format!("git printed a commit count chock cannot read: {printed:?}: {e}"))
}

/// One line per commit, so the lines are the count; truncated output is an error, not fewer.
fn read_outpost_count(out: &exec::Output) -> Result<u64, String> {
    let out = answered(out, "outpost could not count this history")?;
    if out.truncated {
        return Err("outpost printed more history than chock keeps; the count is a prefix".into());
    }
    let walked = out.stdout.lines().filter(|line| !line.is_empty()).count();
    Ok(u64::try_from(walked).unwrap_or(u64::MAX))
}

/// Where git keeps the message being composed. A declared hook gets no arguments, so `commit-msg`
/// asks git rather than reading `$1`.
#[must_use]
pub fn message_being_composed(root: &Path) -> Option<std::path::PathBuf> {
    if Kind::of(root) != Some(Kind::Git) {
        return None;
    }
    let path = root.join(git_said(root, &["rev-parse", "--git-path", "COMMIT_EDITMSG"])?.trim());
    path.is_file().then_some(path)
}

/// The index git builds the commit in progress from, as it hands it to a hook. `git commit -a` and
/// a commit of named paths keep it apart from `.git/index`, so a file chock adds must go there.
#[must_use]
pub fn commit_index(root: &Path) -> Option<std::path::PathBuf> {
    commit_index_at(root, std::env::var_os("GIT_INDEX_FILE")?.as_ref())
}

/// `hook`, read from the top of the work tree as git writes it, where it lies in this repository's
/// git directory; an index of another repository, such as one a test made, is never used.
pub(crate) fn commit_index_at(root: &Path, hook: &Path) -> Option<std::path::PathBuf> {
    let said = git_said(
        root,
        &["rev-parse", "--show-toplevel", "--absolute-git-dir"],
    )?;
    let mut lines = said.lines();
    let index = Path::new(lines.next()?).join(hook);
    let git_dir = std::fs::canonicalize(lines.next()?).ok()?;
    let held = std::fs::canonicalize(index.parent()?).ok()?;
    held.starts_with(git_dir).then_some(index)
}

/// The index `git commit --only` leaves behind, where `index` is the `next-index-*` file its hook
/// stages into: `index.lock` beside it. `None` for any other index.
#[must_use]
pub fn real_index(index: &Path) -> Option<std::path::PathBuf> {
    let named = index.file_name()?.to_str()?;
    let real = index.with_file_name("index.lock");
    (named.starts_with("next-index-") && real.is_file()).then_some(real)
}

/// Where a commit's hook may stage a file it rewrites, read before it rewrites it. One rule for each
/// record a hook writes, so `git commit --only` leaves no index behind with the old file.
#[derive(Debug)]
pub struct Staging {
    index: Option<std::path::PathBuf>,
    /// The index `git commit --only` leaves behind, and whether its entry is still the file.
    left: Option<(std::path::PathBuf, bool)>,
}

impl Staging {
    /// `None` where the hook's index holds a change to `file` that the work tree lacks, or the other
    /// way round: the hook must not stage over it.
    #[must_use]
    pub fn before(root: &Path, index: Option<&Path>, file: &str) -> Option<Self> {
        let unchanged =
            |index: Option<&Path>| git_on(root, index, &["diff", "--quiet", "--", file]);
        if !unchanged(index) {
            return None;
        }
        let left = index.and_then(real_index).map(|real| {
            let kept = unchanged(Some(&real));
            (real, kept)
        });
        Some(Self {
            index: index.map(Path::to_path_buf),
            left,
        })
    }

    /// Adds the rewritten `file` to the commit; `None` where git refused. `Some(false)` where the
    /// index the commit leaves behind holds another change, so it needs `git add` after the commit.
    #[must_use]
    pub fn add(&self, root: &Path, file: &str) -> Option<bool> {
        let add = |index: Option<&Path>| git_on(root, index, &["add", "--", file]);
        if !add(self.index.as_deref()) {
            return None;
        }
        Some(
            self.left
                .as_ref()
                .is_none_or(|(real, kept)| *kept && add(Some(real))),
        )
    }
}

/// Runs git on `index` where one is given, as a commit's hook must to stage a file.
#[must_use]
pub fn git_on(root: &Path, index: Option<&Path>, args: &[&str]) -> bool {
    on_index(root, index, args).is_some_and(|out| out.success())
}

/// git's answer on `index` where one is given, else on the index git picks itself.
fn on_index(root: &Path, index: Option<&Path>, args: &[&str]) -> Option<exec::Output> {
    let named = index.map(|index| index.to_string_lossy().into_owned());
    let env: Vec<(&str, &str)> = named
        .iter()
        .map(|path| ("GIT_INDEX_FILE", path.as_str()))
        .collect();
    exec::run_env("git", args, root, &env).ok()
}

/// Each change and each file in the work tree under the root, which a commit's hook measures, that
/// the commit in progress leaves out. `own` names, as `.gitignore` does, what chock writes.
#[must_use]
pub fn leaves_out(root: &Path, own: &[&str]) -> Vec<String> {
    let excluded = excludes(root, own);
    let ours = |kind: &[&str]| {
        let mut args = vec!["ls-files", "-z"];
        args.extend(kind);
        args.extend(excluded.iter().map(String::as_str));
        args.extend(["--", "."]);
        listed(root, &args)
    };
    // A tracked file that chock writes, such as a record or its run lock, measures nothing.
    let mine = if excluded.is_empty() {
        Vec::new()
    } else {
        ours(&["--cached", "--ignored"])
    };
    let changed = listed(
        root,
        &["diff", "--relative", "--name-only", "-z", "--", "."],
    );
    let mut left: Vec<String> = changed
        .into_iter()
        .filter(|path| !mine.contains(path))
        .collect();
    left.extend(ours(&["--others", "--exclude-standard"]));
    left
}

/// `own` for git's command line, which reads a pattern with a slash from the top of the repository.
fn excludes(root: &Path, own: &[&str]) -> Vec<String> {
    let prefix = exec::run("git", &["rev-parse", "--show-prefix"], root)
        .map_or_default(|out| out.stdout.trim().to_string());
    own.iter()
        .map(|glob| {
            let bare = glob.trim_prefix('/');
            if glob.starts_with('/') || bare.trim_end_matches('/').contains('/') {
                format!("--exclude=/{prefix}{bare}")
            } else {
                format!("--exclude={glob}")
            }
        })
        .collect()
}

/// The paths a git command prints with `-z` on the index of the commit in progress.
fn listed(root: &Path, args: &[&str]) -> Vec<String> {
    on_commit_index(root, args)
        .filter(exec::Output::success)
        .map_or_default(|out| nul_paths(&out.stdout).map(str::to_string).collect())
}

/// Whether a file git tracks at or below `path` differs between the work tree and the index of
/// the commit in progress.
#[must_use]
pub fn unstaged(root: &Path, path: &str) -> bool {
    // `--quiet` exits 1 for a difference; a tree git does not hold answers otherwise.
    on_commit_index(root, &["diff", "--quiet", "--", path]).is_some_and(|out| out.code == Some(1))
}

/// git's answer on the index of the commit in progress, or on `.git/index` outside a commit.
fn on_commit_index(root: &Path, args: &[&str]) -> Option<exec::Output> {
    on_index(root, commit_index(root).as_deref(), args)
}

/// Commits not yet on the remote, as (id, message): only those can still be rewritten.
/// # Errors
/// When no repository holds the tree, or its tool fails.
pub fn unpushed(root: &Path, held: Option<Kind>) -> Result<Vec<(String, String)>, String> {
    by_holder(held, NO_REPOSITORY, root, git_unpushed, |root| {
        outpost_unpushed(root, remote_tip(root))
    })
}

/// The commits git holds past the upstream, or none on a branch without one.
fn git_unpushed(root: &Path) -> Result<Vec<(String, String)>, String> {
    let upstream = exec::tool(root, "git", &["rev-parse", "--abbrev-ref", "@{upstream}"])?;
    if !upstream.success() {
        return Ok(Vec::new());
    }
    let mut args = vec!["log", "@{upstream}..HEAD", "--format=%H%x00%B%x01"];
    args.extend(own_paths(root));
    read_git_log(&exec::tool(root, "git", &args)?)
}

/// HEAD's commit and its upstream's, the two ends of the commits a push would carry; `none` for one
/// git does not have. Then, where Outpost holds the tree, its own head and its remote's tip.
#[must_use]
pub fn tips(root: &Path) -> Option<String> {
    let id = |rev: &str| {
        let out = exec::run("git", &["rev-parse", "--verify", "--quiet", rev], root).ok()?;
        let named = out.success().then(|| out.stdout.trim().to_string());
        Some(named.unwrap_or_else(|| "none".to_string()))
    };
    let git = format!("{} {}", id("HEAD^{commit}")?, id("@{upstream}^{commit}")?);
    outpost_tips(root, git)
}

/// Whether each line git gives the pre-push hook deletes a ref or names a commit `remote` holds;
/// no line, or one git cannot answer, publishes something, so the gates run.
#[must_use]
pub fn publishes_nothing(root: &Path, remote: &str, pushed: &str) -> bool {
    let mut refs = pushed.lines().peekable();
    !remote.is_empty() && refs.peek().is_some() && refs.all(|line| held_by(root, remote, line))
}

/// Whether one pushed ref, `<ref> <id> <remote ref> <remote id>`, carries no commit that the
/// remote's tip or the tracking refs of `remote` lack.
fn held_by(root: &Path, remote: &str, line: &str) -> bool {
    let unset = |id: &str| !id.is_empty() && id.bytes().all(|digit| digit == b'0');
    let [_, ours, _, theirs] = line.split(' ').collect::<Vec<_>>()[..] else {
        return false;
    };
    let commit = format!("{ours}^{{commit}}");
    let tracked = format!("--remotes={remote}");
    let mut args = vec!["rev-list", "-n", "1", &commit, "--not", &tracked];
    args.extend((!unset(theirs)).then_some(theirs));
    let none_new = |out: exec::Output| out.success() && out.stdout.trim().is_empty();
    unset(ours) || exec::run("git", &args, root).is_ok_and(none_new)
}

/// Outpost's own head and its remote's tip, joined to `git`; `git` alone where Outpost holds none.
fn outpost_tips(root: &Path, git: String) -> Option<String> {
    let Some(home) = outpost_home(root) else {
        return Some(git);
    };
    let head = outpost_tip(&exec::run("outpost", &["log", "--oneline", "-n", "1"], &home).ok()?)?;
    let remote = remote_tip(&home)
        .ok()?
        .unwrap_or_else(|| "none".to_string());
    Some(format!("{git} {head} {remote}"))
}

/// The id of Outpost's newest commit, the first word `outpost log --oneline` prints.
fn outpost_tip(out: &exec::Output) -> Option<String> {
    let first = out.stdout.lines().next()?.split_whitespace().next();
    out.success().then_some(first?.to_string())
}

/// The files this change touched, relative to the root: since the fork from the upstream, or in CI
/// the commit under test. A local file nothing tracks yet counts, as it will once it is committed.
/// # Errors
/// When no repository holds the tree, or its tool fails.
pub fn changed(root: &Path, held: Option<Kind>, host: Host) -> Result<Vec<String>, String> {
    let git = |root: &Path| match host {
        Host::Ci => git_committed(root),
        Host::Local => git_local(root),
    };
    let outpost = |root: &Path| outpost_changed(root, || remote_tip(root));
    by_holder(held, NO_REPOSITORY, root, git, outpost)
}

/// The files the repository holds that differ from its last commit, relative to the root: edited,
/// staged or deleted. A file it does not hold is none of them.
/// # Errors
/// When no repository holds the tree, or its tool fails.
pub fn dirty(root: &Path, held: Option<Kind>) -> Result<Vec<String>, String> {
    let differ = by_holder(
        held,
        NO_REPOSITORY,
        root,
        |root| diff(root, Kind::Git, &["HEAD"]),
        |root| diff(root, Kind::Outpost, &[]),
    )?;
    let holds: std::collections::HashSet<String> = tracked(root, held)?.into_iter().collect();
    Ok(differ
        .into_iter()
        .filter(|path| holds.contains(path))
        .collect())
}

/// The files under the root that the repository neither holds nor ignores. Outpost keeps no such
/// list chock reads, so a tree it holds alone names none.
/// # Errors
/// When no repository holds the tree, or its tool fails.
pub fn untracked(root: &Path, held: Option<Kind>) -> Result<Vec<String>, String> {
    by_holder(held, NO_REPOSITORY, root, git_untracked, |_| Ok(Vec::new()))
}

/// The files `listed` names, such as [`tracked`] or [`dirty`], and then the [`untracked`] ones.
/// # Errors
/// When either list cannot be read.
pub fn and_untracked(
    root: &Path,
    held: Option<Kind>,
    listed: Lister,
) -> Result<Vec<String>, String> {
    let mut files = listed(root, held)?;
    files.extend(untracked(root, held)?);
    Ok(files)
}

/// A list of the files of a tree that a repository holds.
pub type Lister = fn(&Path, Option<Kind>) -> Result<Vec<String>, String>;

/// What the local tree changed since its fork, with each file that git does not track yet.
fn git_local(root: &Path) -> Result<Vec<String>, String> {
    let mut found = match git_fork(root)? {
        Some(fork) => diff(root, Kind::Git, &[fork.as_str()])?,
        // Before the first commit, every file is the change.
        None => tracked(root, Some(Kind::Git))?,
    };
    found.extend(git_untracked(root)?);
    found.sort();
    found.dedup();
    Ok(found)
}

/// What the commit under test changed. A CI checkout has no upstream, so the commit is compared
/// with its parent. A repository's first commit has none, and every file it holds is the change.
fn git_committed(root: &Path) -> Result<Vec<String>, String> {
    let commit = exec::tool(root, "git", &["cat-file", "-p", "HEAD"])?;
    if has_parent(&commit.stdout) {
        diff(root, Kind::Git, &["HEAD^1", "HEAD"])
    } else {
        tracked(root, Some(Kind::Git))
    }
}

/// Whether a raw commit names a parent. A shallow checkout cuts the parent off and still names it
/// here, so a commit that names none is the repository's first.
fn has_parent(commit: &str) -> bool {
    commit
        .lines()
        .take_while(|line| !line.is_empty())
        .any(|line| line.starts_with("parent "))
}

/// What reads the answer of a tool as the paths it lists.
type Reader = fn(&exec::Output) -> Result<Vec<String>, String>;

/// `diff --name-only` in the tool of `kind`, over these revisions; one alone in git, or none, is
/// compared with the working tree.
fn diff(root: &Path, kind: Kind, revisions: &[&str]) -> Result<Vec<String>, String> {
    let (tool, args, read): (&str, &[&str], Reader) = match kind {
        Kind::Git => ("git", &["diff", "--name-only", "--relative", "-z"], |out| {
            read_nul(out, NOT_CHANGED)
        }),
        Kind::Outpost => ("outpost", &["diff", "--name-only"], read_diff),
    };
    read(&exec::tool(root, tool, &[args, revisions].concat())?)
}

/// The files under the root that git neither tracks nor ignores.
fn git_untracked(root: &Path) -> Result<Vec<String>, String> {
    let args = ["ls-files", "--others", "--exclude-standard", "-z"];
    read_untracked(&exec::tool(root, "git", &args)?)
}

/// The paths of `git ls-files --others`; where git answered, too many of them is the one error.
fn read_untracked(out: &exec::Output) -> Result<Vec<String>, String> {
    let read = read_nul(out, "git could not list the files it does not track");
    read.map_err(|why| {
        if out.success() {
            format!(
                "git neither tracks nor ignores more than {MAX_TRACKED} files here, which chock \
                 will not enumerate"
            )
        } else {
            why
        }
    })
}

/// Whether git holds `root` on a branch that tracks an upstream, where the change set starts at the
/// fork; without one it holds only what is not yet committed.
#[must_use]
pub fn has_upstream(root: &Path) -> bool {
    let args = ["rev-parse", "--verify", "--quiet", "@{upstream}"];
    succeeds("git", &args, root)
}

/// Where the local change starts: the fork from the upstream, or HEAD on a branch without one.
/// `None` in a repository that has no commit yet.
fn git_fork(root: &Path) -> Result<Option<String>, String> {
    let args = ["merge-base", "@{upstream}", "HEAD"];
    let fork = exec::tool(root, "git", &args)?;
    if fork.success() {
        return Ok(Some(fork.stdout.trim().to_string()));
    }
    git_head(root)
}

/// The commit HEAD names in git, or `None` where the tree is not git's or has no commit yet.
#[must_use]
pub fn head(root: &Path, held: Option<Kind>) -> Option<String> {
    if held != Some(Kind::Git) {
        return None;
    }
    git_said(root, &["rev-parse", "--verify", "--quiet", "HEAD"]).map(|id| id.trim().to_string())
}

/// `HEAD` where the repository has a commit.
fn git_head(root: &Path) -> Result<Option<String>, String> {
    let head = exec::tool(root, "git", &["rev-parse", "--verify", "--quiet", "HEAD"])?;
    Ok(head.success().then(|| "HEAD".to_string()))
}

/// What git says where it cannot list the changed files.
const NOT_CHANGED: &str = "git could not list the changed files; a CI checkout needs two commits \
                           (`fetch-depth: 2`)";

/// The working tree against HEAD, and HEAD against the remote's `tip` where a remote is set.
fn outpost_changed(root: &Path, tip: impl FnOnce() -> Tip) -> Result<Vec<String>, String> {
    let mut found = diff(root, Kind::Outpost, &[])?;
    if let Some(tip) = tip()? {
        found.extend(diff(root, Kind::Outpost, &[&tip])?);
    }
    Ok(found)
}

/// `outpost diff --name-only`: one path to a line.
fn read_diff(out: &exec::Output) -> Result<Vec<String>, String> {
    let out = answered(out, "outpost could not list the changed files")?;
    enumerated(out.stdout.lines().filter(|path| !path.is_empty()))
}

fn read_git_log(out: &exec::Output) -> Result<Vec<(String, String)>, String> {
    let out = answered(out, "git could not list the commits since upstream")?;
    Ok(split_git_log(&out.stdout))
}

/// `%x00` between the hash and the message, `%x01` after each commit, so a message holding blank
/// lines and colons cannot be mistaken for a boundary.
fn split_git_log(log: &str) -> Vec<(String, String)> {
    log.split('\u{1}')
        .filter_map(|entry| entry.trim_start_matches('\n').split_once('\u{0}'))
        .map(|(commit, message)| (commit.to_string(), message.to_string()))
        .collect()
}

/// Outpost's commits since `tip`, without agent turns, which Outpost wrote and nobody can rewrite.
fn outpost_unpushed(root: &Path, tip: Tip) -> Result<Vec<(String, String)>, String> {
    let Some(tip) = tip? else {
        return Ok(Vec::new());
    };
    let depth = HISTORY.to_string();
    let log = exec::tool(root, "outpost", &["log", "--json", "-n", &depth])?;
    let agent = exec::tool(
        root,
        "outpost",
        &["log", "--only-agent", "--json", "-n", &depth],
    )?;
    read_outpost_log(&log, &agent, &tip)
}

fn read_outpost_log(
    log: &exec::Output,
    agent: &exec::Output,
    tip: &str,
) -> Result<Vec<(String, String)>, String> {
    let log = answered(log, "outpost could not read the log")?;
    let agent = answered(agent, "outpost could not list the agent commits")?;
    since(&log.stdout, &agent.stdout, tip)
}

/// How far back to look for the remote's tip; past it, `since` is an error rather than a prefix.
const HISTORY: usize = 200;

/// The commit the remote's branch is at, or `None` when no remote is configured.
type Tip = Result<Option<String>, String>;

/// The tip of the same-named remote branch, or `None` when no remote is configured.
fn remote_tip(root: &Path) -> Tip {
    let current = exec::tool(root, "outpost", &["branch", "--show-current"])?;
    let listed = exec::tool(root, "outpost", &["branch", "-r", REMOTE, "--json"])?;
    read_remote_tip(&current, &listed)
}

/// The remote name every outpost clone gets. No command lists remotes, so this is a convention.
const REMOTE: &str = "origin";

const NO_REMOTE: &str = "No remote named";

/// `None` when no remote is configured. Any other failure is an error, since chock then cannot
/// tell what is published.
fn read_remote_tip(current: &exec::Output, listed: &exec::Output) -> Tip {
    let current = answered(current, "outpost could not name the current branch")?;
    if !listed.success() {
        if listed.stderr.contains(NO_REMOTE) {
            return Ok(None);
        }
        return Err(reason(
            "outpost could not reach the remote, so chock cannot tell what is published",
            listed,
        ));
    }
    let branch = current.stdout.trim();
    let branches: Vec<Branch> = serde_json::from_str(&listed.stdout)
        .map_err(|e| format!("outpost printed branches chock cannot read: {e}"))?;
    Ok(branches
        .into_iter()
        .find(|b| b.name == branch || b.name == format!("{REMOTE}/{branch}"))
        .map(|b| b.commit_id))
}

/// The commits between the remote's tip and HEAD, with the agent's own turns left out.
fn since(log_json: &str, agent_json: &str, tip: &str) -> Result<Vec<(String, String)>, String> {
    let commits: Vec<Commit> = serde_json::from_str(log_json)
        .map_err(|e| format!("outpost printed a log chock cannot read: {e}"))?;
    let agent: Vec<Commit> = serde_json::from_str(agent_json)
        .map_err(|e| format!("outpost printed a log chock cannot read: {e}"))?;
    let written_by_agent: Vec<&str> = agent.iter().map(|c| c.id.as_str()).collect();
    // An agent list as long as the log means the filter was ignored; subtracting it drops all.
    if !commits.is_empty() && written_by_agent.len() >= commits.len() {
        return Err(
            "outpost answered `--only-agent` with the whole log, so chock cannot tell which \
             commits a person wrote"
                .to_string(),
        );
    }
    let mut found = Vec::new();
    for commit in commits {
        if commit.id == tip {
            return Ok(found);
        }
        if !written_by_agent.contains(&commit.id.as_str()) {
            found.push((commit.id, commit.message));
        }
    }
    Err(format!(
        "the remote's tip is not in the last {HISTORY} commits, so chock cannot tell which are unpushed"
    ))
}

const NO_REPOSITORY: &str = "no repository here, so nothing says what changed";

#[derive(Deserialize)]
struct Commit {
    id: String,
    #[serde(default)]
    message: String,
}

#[derive(Deserialize)]
struct Branch {
    name: String,
    commit_id: String,
}

/// Every Rust file under `root` that differs between `rev` and the working tree and is still
/// there, relative to `root`.
/// # Errors
/// When git cannot run, or cannot compare with `rev`.
pub fn rust_changed_since(root: &Path, rev: &str) -> Result<Vec<String>, String> {
    let filter = ["--relative", "--diff-filter=d", rev, "--", "*.rs"];
    let args = [&["diff", "--name-only"][..], &filter].concat();
    let out = exec::tool(root, "git", &args)?;
    if !out.success() {
        return Err(reason(&format!("git could not compare with `{rev}`"), &out));
    }
    let paths = out.stdout.lines().filter(|path| !path.is_empty());
    Ok(paths.map(str::to_string).collect())
}

/// The text `rev` holds for a file named from `root`, or none when it holds no such file.
/// # Errors
/// When git cannot run, or cannot read the file at `rev`.
pub fn text_at(root: &Path, rev: &str, path: &str) -> Result<Option<String>, String> {
    let out = exec::tool(root, "git", &["show", &format!("{rev}:./{path}")])?;
    read_text_at(&out).map_err(|why| format!("git could not read `{path}` at `{rev}`: {why}"))
}

/// Git exits the same for a path the revision lacks as for any other failure, so its words tell
/// the two apart. A capture cut short is no file.
fn read_text_at(out: &exec::Output) -> Result<Option<String>, String> {
    let lacks = ["does not exist", "exists on disk, but not in"];
    match out.success() {
        true if out.truncated => Err("the file is larger than chock reads".to_string()),
        true => Ok(Some(out.stdout.clone())),
        false if lacks.iter().any(|said| out.stderr.contains(said)) => Ok(None),
        false => Err(out.why_it_failed().to_string()),
    }
}

fn reason(what: &str, out: &exec::Output) -> String {
    format!("{what}: {}", out.why_it_failed())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::{git, put};

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn dirty_names_each_held_file_that_differs_from_the_last_commit() {
        type Lister = fn(&Path, Option<Kind>) -> Result<Vec<String>, String>;
        let files = [("src/a.rs", ""), ("src/b.rs", ""), ("src/c.rs", "")];
        let root = crate::testdir::repo("vcs-dirty", &files);
        std::fs::remove_file(root.join("src/c.rs")).unwrap();
        put(&root, &[("src/a.rs", "edited"), ("src/new.rs", "")]);
        let asked: [(&str, Lister, Kind, &[&str]); 3] = [
            ("dirty", dirty, Kind::Git, &["src/a.rs", "src/c.rs"]),
            ("untracked", untracked, Kind::Git, &["src/new.rs"]),
            ("untracked", untracked, Kind::Outpost, &[]),
        ];
        for (name, lister, kind, files) in asked {
            let listed = lister(&root, Some(kind)).unwrap();
            assert_eq!(listed, files, "{name} {kind:?}");
            assert_eq!(lister(&root, None).unwrap_err(), NO_REPOSITORY, "{name}");
        }
        // Outpost may be absent on this machine; asking it answers either way, and never panics.
        let _ = dirty(&root, Some(Kind::Outpost));
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn the_message_git_is_composing_is_named_by_git_and_nowhere_else() {
        let root = repo("vcs-editmsg");
        let path = root.join(".git").join("COMMIT_EDITMSG");
        // The helper's own commit left one; start with none.
        std::fs::remove_file(&path).unwrap();
        assert_eq!(message_being_composed(&root), None);
        std::fs::write(&path, "A subject being composed\n").unwrap();
        assert_eq!(message_being_composed(&root), Some(path));
        // A tree git does not hold has none, whatever files it holds.
        let bare = crate::testdir::make("vcs-editmsg-bare");
        pretend_outpost_holds(&bare);
        assert_eq!(message_being_composed(&bare), None);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn the_commits_a_push_would_carry_are_the_ones_the_upstream_lacks() {
        let root = repo("vcs-upstream");
        let bare = crate::testdir::make("vcs-upstream-remote");
        let git = |args: &[&str], at: &Path| {
            let done = std::process::Command::new("git")
                .args(args)
                .current_dir(at)
                .output()
                .unwrap();
            assert!(done.status.success(), "{args:?}: {done:?}");
        };
        git(&["init", "--bare", "-q", "."], &bare);
        git(
            &["remote", "add", "origin", &bare.display().to_string()],
            &root,
        );
        git(&["push", "-q", "-u", "origin", "HEAD"], &root);
        assert_eq!(unpushed(&root, Some(Kind::Git)).unwrap(), Vec::new());
        std::fs::write(root.join("b.txt"), "b\n").unwrap();
        git(&["add", "b.txt"], &root);
        git(
            &["commit", "-q", "-m", "A commit the remote has not seen"],
            &root,
        );
        let held = unpushed(&root, Some(Kind::Git)).unwrap();
        assert_eq!(
            held.iter().map(|(_, m)| m.trim()).collect::<Vec<_>>(),
            vec!["A commit the remote has not seen"]
        );
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_tree_both_systems_hold_names_both_of_them() {
        let dir = crate::testdir::make("vcs-holders");
        assert_eq!(holders(&dir), Vec::new());
        // A sole holder is the answer without counting, so this runs without outpost installed.
        pretend_outpost_holds(&dir);
        assert_eq!(
            (holders(&dir), live_holder(&dir)),
            (vec![Kind::Outpost], Some(Kind::Outpost))
        );
        put(&dir, &[(".git", "gitdir: elsewhere\n")]);
        assert_eq!(holders(&dir), vec![Kind::Git, Kind::Outpost]);
        assert_eq!(Kind::of(&dir), Some(Kind::Git));
    }

    #[test]
    fn each_system_names_the_ignore_file_it_actually_reads() {
        assert_eq!(Kind::Git.ignore_file(), ".gitignore");
        assert_eq!(Kind::Outpost.ignore_file(), ".outpostignore");
    }

    #[test]
    fn a_declared_hook_standing_is_read_even_where_outpost_refused() {
        let refused = exec::Output::of(
            Some(1),
            r#"{"local":[],"declared":[],"standing":"changed"}"#,
            "",
        );
        assert_eq!(standing(&refused), Some("changed".to_string()));
        assert_eq!(
            standing(&exec::Output {
                stdout: "not json".to_string(),
                ..refused
            }),
            None
        );
    }

    /// A scratch directory sits inside chock's repository, whose config `git config` would write.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_directory_that_is_no_repository_is_refused_by_every_question_and_never_written_to() {
        let dir = crate::testdir::make("vcs-not-a-repo");
        assert!(tracked(&dir, None).is_err());
        assert!(unpushed(&dir, None).is_err());
        let hook = ["chock-pre-commit", "pre-commit", ".chock/hooks/pre-commit"];
        assert!(!declare_hook(&dir, hook[0], hook[1], hook[2]));
        assert!(!point_hooks_at(&dir, ".chock/hooks"));
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn a_declared_hook_is_recorded_without_touching_the_hooks_directory() {
        let root = repo("vcs-declared");
        assert!(declare_hook(
            &root,
            "chock-pre-commit",
            "pre-commit",
            ".chock/hooks/pre-commit"
        ));
        for (key, want) in [
            ("event", "pre-commit"),
            ("command", ".chock/hooks/pre-commit"),
        ] {
            let key = format!("hook.chock-pre-commit.{key}");
            assert_eq!(git(&root, &["config", "--get", &key]).trim(), want, "{key}");
        }
        assert_eq!(
            hooks_path(&root),
            None,
            "the hooks directory was taken over"
        );
        let declared = git_hook_declarations(&root).ok();
        let hook = pre_commit(".chock/hooks/pre-commit");
        assert_eq!(declared, runs_declared_hooks(&root).then(|| vec![hook]));
    }

    /// chock's pre-commit hook as git config declares it, running `command`.
    fn pre_commit(command: &str) -> GitHook {
        GitHook {
            name: "chock-pre-commit".to_string(),
            events: vec!["pre-commit".to_string()],
            command: Some(command.to_string()),
        }
    }

    #[test]
    fn a_git_old_enough_to_lack_declared_hooks_is_told_from_one_that_has_them() {
        assert!(declares_hooks(&said(
            "git version 2.55.0.782.g1630431f32\n"
        )));
        assert!(declares_hooks(&said("git version 2.54.0\n")));
        assert!(!declares_hooks(&said("git version 2.43.0\n")));
        assert!(!declares_hooks(&said("git version 1.9.5\n")));
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn the_installed_git_is_asked_whether_it_runs_declared_hooks() {
        let here = Path::new(".");
        let asked = exec::run("git", &["--version"], here).unwrap();
        assert_eq!(runs_declared_hooks(here), declares_hooks(&asked));
    }

    /// Assuming it does would declare a hook nothing runs.
    #[test]
    fn a_git_whose_version_cannot_be_read_is_not_assumed_to_declare_hooks() {
        assert!(!declares_hooks(&said("not a version\n")));
        assert!(!declares_hooks(&refused("not a git repository")));
    }

    #[test]
    fn a_git_that_runs_declared_hooks_is_told_apart_from_one_that_does_not() {
        assert_eq!(
            read_version(&said("git version 2.55.0.782.g1630431f32\n")),
            Some((2, 55))
        );
        assert_eq!(read_version(&said("git version 2.54.0\n")), Some((2, 54)));
        assert_eq!(read_version(&said("git version 2.43.0\n")), Some((2, 43)));
        assert!(Some((2, 55)) >= Some(DECLARED_HOOKS_SINCE));
        assert!(Some((2, 43)) < Some(DECLARED_HOOKS_SINCE));
    }

    #[test]
    fn a_version_that_cannot_be_read_is_not_taken_for_a_newer_git() {
        assert_eq!(read_version(&said("not a version\n")), None);
        assert_eq!(read_version(&said("git version two\n")), None);
        assert_eq!(read_version(&refused("not a git directory")), None);
    }

    #[test]
    fn a_repository_with_more_files_than_chock_enumerates_is_refused() {
        let err = enumerated(std::iter::repeat_n("src/f.rs", MAX_TRACKED + 1)).unwrap_err();
        assert_eq!(
            err,
            format!(
                "this repository tracks more than {MAX_TRACKED} files, which chock will not enumerate"
            )
        );
    }

    /// A list cut short would leave new debt out of the change, so no failure reads as none.
    #[test]
    fn untracked_files_that_git_cannot_list_are_refused_and_a_list_is_read_whole() {
        let err = read_untracked(&refused("fatal: not a git repository")).unwrap_err();
        assert!(
            err.starts_with("git could not list the files it does not track: "),
            "{err}"
        );
        assert!(err.contains("not a git repository"), "{err}");
        assert_eq!(
            read_untracked(&said("a.rs\0b/c.rs\0")),
            Ok(vec!["a.rs".to_string(), "b/c.rs".to_string()])
        );
        assert_eq!(read_untracked(&said("")), Ok(Vec::new()));
    }

    /// Miri still checks the limit itself, in the test of `enumerated` above.
    #[test]
    #[cfg_attr(
        miri,
        ignore = "splitting 50,001 names took over seven minutes under Miri"
    )]
    fn untracked_files_that_pass_the_limit_are_refused() {
        let many = "a.rs\0".repeat(MAX_TRACKED + 1);
        assert_eq!(
            read_untracked(&said(&many)).unwrap_err(),
            format!(
                "git neither tracks nor ignores more than {MAX_TRACKED} files here, which chock \
                 will not enumerate"
            )
        );
    }

    #[test]
    fn a_repository_at_the_limit_is_still_enumerated_whole() {
        // Empty names between the ends copy without an allocation, which Miri makes costly.
        let between = std::iter::repeat_n("", MAX_TRACKED - 2);
        let many = std::iter::once("src/first.rs")
            .chain(between)
            .chain(["src/last.rs"]);
        let want: Vec<&str> = many.clone().collect();
        assert_eq!(enumerated(many).unwrap(), want);
    }

    #[test]
    fn an_ordinary_listing_comes_back_in_the_order_it_arrived() {
        let held = enumerated(["src/b.rs", "src/a.rs"].into_iter()).unwrap();
        assert_eq!(held, vec!["src/b.rs".to_string(), "src/a.rs".to_string()]);
    }

    /// A directory that holds `children`, or a file where it holds none.
    fn node(name: &str, children: Vec<Node>) -> Node {
        let node = Named {
            name: name.to_string(),
        };
        let node = if children.is_empty() {
            Entry::File { node }
        } else {
            Entry::Directory { node }
        };
        Node { node, children }
    }

    fn walked(tree: &Node) -> Vec<String> {
        let mut found = Vec::new();
        paths(tree, "", &mut found);
        found
    }

    /// Writes `files` and commits them, and only them, as `message`.
    fn committed(root: &Path, files: &[(&str, &str)], message: &str) {
        put(root, files);
        let mut add = vec!["add"];
        add.extend(files.iter().map(|(path, _)| *path));
        git(root, &add);
        git(root, &["commit", "--quiet", "-m", message]);
    }

    /// The files `changed` names for a tree git holds.
    fn git_changed(root: &Path, host: Host) -> Vec<String> {
        changed(root, Some(Kind::Git), host).unwrap()
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn the_rust_files_that_differ_from_a_revision_are_named_from_the_directory_asked() {
        let root = repo("vcs-sweep");
        let files = [("sub/b.rs", "fn g() {}\n"), ("sub/notes.md", "notes\n")];
        committed(&root, &files, "third");
        put(
            &root,
            &[("sub/b.rs", "fn g() { }\n"), ("sub/notes.md", "more\n")],
        );
        assert_eq!(
            rust_changed_since(&root, "HEAD~2").unwrap(),
            ["a.rs", "sub/b.rs"]
        );
        assert_eq!(rust_changed_since(&root, "HEAD").unwrap(), ["sub/b.rs"]);
        assert_eq!(
            rust_changed_since(&root.join("sub"), "HEAD~2").unwrap(),
            ["b.rs"]
        );
        std::fs::remove_file(root.join("a.rs")).unwrap();
        assert_eq!(rust_changed_since(&root, "HEAD~2").unwrap(), ["sub/b.rs"]);
        let err = rust_changed_since(&root, "no-such-rev").unwrap_err();
        assert!(
            err.starts_with("git could not compare with `no-such-rev`: "),
            "{err}"
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn a_file_s_text_at_a_revision_is_read_and_a_file_the_revision_lacks_is_none() {
        let root = repo("vcs-text-at");
        committed(&root, &[("sub/b.rs", "fn g() {}\n")], "third");
        let first = Some("fn f() -> u8 { 1 }\n".to_string());
        assert_eq!(text_at(&root, "HEAD~2", "a.rs"), Ok(first));
        let sub = root.join("sub");
        assert_eq!(
            text_at(&sub, "HEAD", "b.rs"),
            Ok(Some("fn g() {}\n".to_string()))
        );
        assert_eq!(text_at(&root, "HEAD~1", "sub/b.rs"), Ok(None));
        assert_eq!(text_at(&root, "HEAD", "never.rs"), Ok(None));
        let err = text_at(&root, "no-such-rev", "a.rs").unwrap_err();
        let said = "git could not read `a.rs` at `no-such-rev`: ";
        assert!(err.starts_with(said), "{err}");
    }

    #[test]
    fn a_capture_of_a_file_cut_short_is_an_error_and_not_the_file() {
        let whole = exec::Output::of(Some(0), "fn f() {}\n", "");
        assert_eq!(read_text_at(&whole), Ok(Some("fn f() {}\n".to_string())));
        let cut = exec::Output {
            truncated: true,
            ..exec::Output::of(Some(0), "fn f() {", "")
        };
        let err = "the file is larger than chock reads".to_string();
        assert_eq!(read_text_at(&cut), Err(err));
        let on_disk = "fatal: path 'b.rs' exists on disk, but not in 'HEAD~1'";
        assert_eq!(
            read_text_at(&exec::Output::of(Some(128), "", on_disk)),
            Ok(None)
        );
        let lacks = "fatal: path 'b.rs' does not exist in 'HEAD'";
        assert_eq!(
            read_text_at(&exec::Output::of(Some(128), "", lacks)),
            Ok(None)
        );
        let cut_lack = exec::Output {
            truncated: true,
            ..exec::Output::of(Some(128), "", lacks)
        };
        assert_eq!(read_text_at(&cut_lack), Ok(None));
    }

    /// A tag or a delete publishes nothing the remote lacks; a new commit, a remote with no
    /// tracking refs, a line that does not read, or no line at all does.
    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn a_push_publishes_nothing_only_when_the_remote_holds_each_commit() {
        let root = repo("vcs-publishes");
        git(&root, &["init", "--bare", "--quiet", "remote.git"]);
        std::fs::write(root.join(".git/info/exclude"), "remote.git/\n").unwrap();
        git(&root, &["remote", "add", "origin", "remote.git"]);
        git(
            &root,
            &["push", "--quiet", "origin", "HEAD:refs/heads/main"],
        );
        git(&root, &["tag", "-a", "-m", "v1", "v1"]);
        let id = |rev: &str| exec::run("git", &["rev-parse", rev], &root).unwrap().stdout;
        let zero = "0".repeat(40);
        let tag = format!("refs/tags/v1 {} refs/tags/v1 {zero}\n", id("v1").trim());
        let gone = format!("(delete) {zero} refs/heads/old {}", id("HEAD"));
        assert!(publishes_nothing(&root, "origin", &format!("{tag}{gone}")));
        std::fs::write(root.join("a.rs"), "fn f() -> u8 { 3 }\n").unwrap();
        git(&root, &["commit", "--quiet", "-am", "third"]);
        let new = format!(
            "refs/heads/main {} refs/heads/main {}",
            id("HEAD").trim(),
            id("HEAD~")
        );
        for (remote, pushed, why) in [
            ("origin", format!("{tag}{new}"), "a new commit"),
            ("elsewhere", tag.clone(), "a remote with no tracking refs"),
            ("", tag.clone(), "no remote named"),
            (
                "origin",
                format!("{tag}refs/heads/main x\n"),
                "a line that does not read",
            ),
            ("origin", String::new(), "no line"),
        ] {
            assert!(!publishes_nothing(&root, remote, &pushed), "{why}");
        }
        assert!(
            !held_by(&root, "origin", "refs/heads/main x"),
            "a line of two words"
        );
    }

    /// A commit leaves out a change nobody staged and a file nobody added, but not what chock writes.
    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn a_commit_leaves_out_an_unstaged_change_and_a_file_nobody_added() {
        let root = repo("vcs-leaves-out");
        assert_eq!(leaves_out(&root, &[]), Vec::<String>::new());
        std::fs::write(root.join("a.rs"), "fn f() -> u8 { 3 }\n").unwrap();
        assert!(unstaged(&root, "a.rs"));
        assert_eq!(leaves_out(&root, &[]), ["a.rs"]);
        git(&root, &["add", "a.rs"]);
        assert!(!unstaged(&root, "a.rs") && leaves_out(&root, &[]).is_empty());
        std::fs::write(root.join("own.json"), "{}\n").unwrap();
        assert_eq!(leaves_out(&root, &[]), ["own.json"]);
        assert_eq!(leaves_out(&root, &["own.json"]), Vec::<String>::new());
    }

    /// A change to a tracked file that chock writes is not left out, at the top or below it.
    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn a_tracked_file_chock_writes_is_no_change_the_commit_leaves_out() {
        let root = repo("vcs-leaves-out-own");
        let below = root.join("sub");
        let locks = [(".chock/run.lock", "1\n"), ("sub/.chock/run.lock", "1\n")];
        committed(&root, &locks, "locks");
        let own = [".chock/run.lock"];
        put(&root, &[(".chock/run.lock", "2\n")]);
        assert_eq!(leaves_out(&root, &[]), [".chock/run.lock"]);
        assert_eq!(leaves_out(&root, &own), Vec::<String>::new());
        put(&below, &[(".chock/run.lock", "2\n")]);
        assert!(!leaves_out(&below, &[]).is_empty() && leaves_out(&below, &own).is_empty());
    }

    /// HEAD is the commit git names, and `None` before the first commit or where git does not hold
    /// the tree. Mutant: dropping the `Kind::Git` check asks git in a tree Outpost holds.
    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn head_is_the_commit_git_names_and_none_before_the_first_or_outside_git() {
        let root = repo("vcs-head");
        let commit = git(&root, &["rev-parse", "HEAD"]).trim().to_string();
        assert!(
            commit.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "{commit}"
        );
        assert_eq!(head(&root, Some(Kind::Git)), Some(commit));
        assert_eq!(head(&root, Some(Kind::Outpost)), None);
        assert_eq!(head(&root, None), None);
        assert_eq!(head(&unborn("vcs-head-empty"), Some(Kind::Git)), None);
    }

    /// A repository whose two commits each change `a.rs`.
    fn repo(name: &str) -> crate::testdir::Scratch {
        let root = unborn(name);
        for (n, message) in [(1, "first"), (2, "second")] {
            committed(
                &root,
                &[("a.rs", &format!("fn f() -> u8 {{ {n} }}\n"))],
                message,
            );
        }
        root
    }

    /// A crate two levels below a repository root with an upstream, and two unpushed commits: one
    /// inside the crate and one outside it.
    fn nested(name: &str) -> (crate::testdir::Scratch, std::path::PathBuf) {
        let root = repo(name);
        let bare = root.join("remote.git");
        git(&root, &["init", "--bare", "--quiet", "remote.git"]);
        // The remote sits inside the work tree, so git is told that it is no untracked work.
        std::fs::create_dir_all(root.join(".git/info")).unwrap();
        std::fs::write(root.join(".git/info/exclude"), "remote.git/\n").unwrap();
        git(
            &root,
            &["remote", "add", "origin", &bare.display().to_string()],
        );
        git(&root, &["push", "--quiet", "-u", "origin", "HEAD"]);
        committed(&root, &[("crates/c/src/lib.rs", "")], "In the crate");
        let rest = [("a.rs", "fn f() -> u8 { 3 }\n")];
        committed(&root, &rest, "In the rest of the tree");
        let crate_dir = root.join("crates/c");
        (root, crate_dir)
    }

    /// A reworded commit keeps its tree and not its id, and a push moves the upstream alone. A
    /// branch with no upstream says so rather than failing.
    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn the_tips_change_with_a_reworded_head_or_a_moved_upstream() {
        let (root, _) = nested("vcs-tips");
        let first = tips(&root).unwrap();
        git(&root, &["commit", "--amend", "--quiet", "-m", "Reworded"]);
        let reworded = tips(&root).unwrap();
        assert_ne!(reworded, first);
        git(&root, &["push", "--quiet", "origin", "HEAD"]);
        let pushed = tips(&root).unwrap();
        assert_ne!(pushed, reworded);
        let head = |tips: &str| tips.split(' ').next().map(str::to_string);
        assert_eq!(head(&pushed), head(&reworded), "only the upstream moved");
        let alone = tips(&repo("vcs-tips-alone")).unwrap();
        assert!(alone.ends_with(" none"), "{alone}");
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn where_outpost_holds_the_tree_its_edits_since_head_change_and_tips_carry_its_head() {
        // Skipped where outpost is not installed; `read_diff` is held without it.
        let Some(root) = outpost_repo("vcs-tips-outpost") else {
            return;
        };
        outpost_commit(&root, "", "first");
        let first = tips(&root).unwrap();
        assert!(first.ends_with(" none"), "{first}");
        let log = exec::run("outpost", &["log", "--json", "-n", "1"], &root).unwrap();
        let mut log: Vec<Commit> = serde_json::from_str(&log.stdout).unwrap();
        let base = log.pop().unwrap().id;
        put(&root, &[("a.rs", "fn f() {}\n")]);
        assert_eq!(
            changed(&root, Some(Kind::Outpost), Host::Local).unwrap(),
            ["a.rs"]
        );
        outpost_commit(&root, "fn f() {}\n", "second");
        let second = tips(&root).unwrap();
        assert_ne!(second, first, "a new outpost commit moves its own head");
        // No remote can be made here, so the first commit stands in for the remote's tip.
        let tip = || Ok(Some(base.clone()));
        assert_eq!(outpost_changed(&root, tip).unwrap(), ["a.rs"]);
        let unpushed = outpost_unpushed(&root, tip()).unwrap();
        let said: Vec<String> = unpushed.into_iter().map(|(_, said)| said).collect();
        assert_eq!(said, ["second"]);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn a_crate_below_its_repository_root_is_read_as_its_own_part_of_it() {
        let (root, crate_dir) = nested("vcs-nested");
        assert_eq!(
            holders(&crate_dir),
            Vec::new(),
            "nothing sits at the crate itself"
        );
        assert_eq!(live_holder(&crate_dir), Some(Kind::Git));
        assert_eq!(
            tracked(&crate_dir, Some(Kind::Git)).unwrap(),
            ["src/lib.rs"]
        );
        let messages = |at: &Path| -> Vec<String> {
            unpushed(at, Some(Kind::Git))
                .unwrap()
                .into_iter()
                .map(|(_, message)| message.trim().to_string())
                .collect()
        };
        assert_eq!(messages(&crate_dir), ["In the crate"]);
        assert_eq!(messages(&root), ["In the rest of the tree", "In the crate"]);
        // Scratch sits inside this repository, and git's ceiling keeps it from being found there.
        assert_eq!(live_holder(&crate::testdir::make("vcs-nested-none")), None);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn the_root_a_clone_starts_from_is_found_for_either_system_and_none_without_one() {
        let root = repo("vcs-repository-root");
        let inner = root.join("crates/inner");
        std::fs::create_dir_all(&inner).unwrap();
        let top = repository_root(&inner, Some(Kind::Git)).unwrap();
        assert_eq!(top.canonicalize().unwrap(), root.canonicalize().unwrap());
        let held = crate::testdir::make("vcs-outpost-root");
        pretend_outpost_holds(&held);
        std::fs::create_dir_all(held.join("sub")).unwrap();
        assert_eq!(
            repository_root(&held.join("sub"), Some(Kind::Outpost)),
            Some(held.to_path_buf())
        );
        assert_eq!(repository_root(&root, None), None);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn a_git_tree_is_recognised_and_a_bare_directory_is_not() {
        let root = repo("vcs-kind");
        assert_eq!(Kind::of(&root), Some(Kind::Git));
        assert_eq!(Kind::of(&crate::testdir::make("vcs-none")), None);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn a_worktree_walks_the_outpost_repository_of_its_main_checkout_and_none_other() {
        let main = repo("vcs-worktree");
        git(&main, &["worktree", "add", "--quiet", "wt"]);
        let tree = main.join("wt");
        std::fs::create_dir_all(tree.join(".outpost")).unwrap();
        assert_eq!(outpost_home(&tree), None);
        pretend_outpost_holds(&main);
        let home = outpost_home(&tree).and_then(|dir| dir.canonicalize().ok());
        assert_eq!(home, main.canonicalize().ok());
        assert_eq!(outpost_home(&main), Some(main.to_path_buf()));
    }

    #[test]
    fn outposts_head_is_the_first_word_of_its_newest_commit_and_none_when_the_log_failed() {
        let log = "5e3e261 0.20.0: Windows records\n4a1b2c3 earlier\n";
        assert_eq!(
            outpost_tip(&exec::Output::of(Some(0), log, "")).as_deref(),
            Some("5e3e261")
        );
        assert_eq!(outpost_tip(&exec::Output::of(Some(1), log, "")), None);
        assert_eq!(outpost_tip(&exec::Output::of(Some(0), "", "")), None);
    }

    #[test]
    fn the_main_checkout_is_the_parent_of_a_common_dir_named_dot_git() {
        let common = said("/w/corbin/.git\n");
        assert_eq!(main_checkout(&common), Some("/w/corbin".into()));
        for out in [said("/w/remote.git\n"), refused("/w/corbin/.git\n")] {
            assert_eq!(main_checkout(&out), None, "{out:?}");
        }
    }

    /// `.cargo/config.toml` sets a git ceiling at the scratch root.
    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn git_run_in_a_scratch_directory_cannot_reach_the_repository_around_it() {
        let dir = crate::testdir::make("vcs-fenced");
        let out = exec::run("git", &["rev-parse", "--git-dir"], &dir).unwrap();
        assert_eq!(
            (out.success(), out.stdout.trim()),
            (false, ""),
            "{}",
            out.stderr
        );
    }

    /// A mutant that clears a spawn's environment clears that ceiling too; `testdir` keeps an empty
    /// repository at the scratch root, where such a git stops.
    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn git_without_the_ceiling_stops_at_the_scratch_root() {
        let dir = crate::testdir::make("vcs-unceiled");
        let asked = ["rev-parse", "--show-toplevel"];
        let out = exec::run_env("git", &asked, &dir, &[("GIT_CEILING_DIRECTORIES", "")]).unwrap();
        let top = std::path::Path::new(out.stdout.trim()).canonicalize();
        assert_eq!(
            top.ok(),
            dir.parent().unwrap().canonicalize().ok(),
            "{}",
            out.stderr
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn the_changed_files_are_those_since_the_upstream_fork_and_in_ci_those_of_the_commit() {
        let (root, crate_dir) = nested("vcs-changed");
        put(&crate_dir, &[("src/lib.rs", "pub fn f() {}\n")]);
        assert_eq!(git_changed(&crate_dir, Host::Local), ["src/lib.rs"]);
        let both = ["a.rs", "crates/c/src/lib.rs"];
        assert_eq!(git_changed(&root, Host::Local), both);
        assert_eq!(git_changed(&root, Host::Ci), ["a.rs"]);
        assert_eq!(git_changed(&crate_dir, Host::Ci), Vec::<String>::new());
        assert!(changed(&root, None, Host::Local).is_err());
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn a_branch_without_an_upstream_changes_only_what_is_not_committed() {
        type Step<'a> = (&'a [(&'a str, &'a str)], &'a [&'a str]);
        let root = repo("vcs-changed-local");
        // A file nothing tracks yet is part of the change; one that git ignores is not.
        let ignored = [
            (".git/info/exclude", "kept.log\n"),
            ("kept.log", ""),
            ("new.rs", ""),
        ];
        let edited = [("a.rs", "fn f() -> u8 { 4 }\n")];
        let steps: [Step<'_>; 3] = [
            (&[], &[]),
            (&edited, &["a.rs"]),
            (&ignored, &["a.rs", "new.rs"]),
        ];
        for (files, named) in steps {
            put(&root, files);
            assert_eq!(git_changed(&root, Host::Local), named, "{files:?}");
        }
    }

    /// A repository with a name for its committer and no commit.
    fn unborn(name: &str) -> crate::testdir::Scratch {
        let root = crate::testdir::make(name);
        git(&root, &["init", "--quiet"]);
        git(&root, &["config", "user.email", "t@example.com"]);
        git(&root, &["config", "user.name", "t"]);
        root
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn a_ci_checkout_cut_off_from_its_parent_cannot_say_what_changed() {
        let root = repo("vcs-changed-shallow");
        // What `fetch-depth: 1` leaves: the commit is there, and git may not read past it.
        let head = git(&root, &["rev-parse", "HEAD"]);
        put(&root, &[(".git/shallow", &head)]);
        let why = changed(&root, Some(Kind::Git), Host::Ci).unwrap_err();
        assert!(why.contains("fetch-depth: 2"), "{why}");
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn in_ci_the_first_commit_of_a_repository_changes_every_file_it_holds() {
        let root = unborn("vcs-changed-first");
        committed(&root, &[("a.rs", ""), ("b.rs", "")], "only");
        assert_eq!(git_changed(&root, Host::Ci), ["a.rs", "b.rs"]);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn before_the_first_commit_every_file_is_the_change() {
        let root = unborn("vcs-changed-unborn");
        put(&root, &[("b.rs", "")]);
        git(&root, &["add", "b.rs"]);
        put(&root, &[("a.rs", "")]);
        assert_eq!(git_changed(&root, Host::Local), ["a.rs", "b.rs"]);
    }

    #[test]
    fn a_commit_names_its_parent_in_its_header_and_not_in_its_message() {
        let first = "tree 4b825dc\nauthor t\n\nparent of all later work\n";
        assert!(!has_parent(first), "the message is no header");
        assert!(has_parent(
            "tree 4b825dc\nparent 9fceb02\nauthor t\n\nsecond\n"
        ));
        assert!(!has_parent(""));
    }

    /// Writes `text` to `a.rs` and commits it in the Outpost repository at `root`.
    fn outpost_commit(root: &Path, text: &str, message: &str) {
        put(root, &[("a.rs", text)]);
        let run = |args: &[&str]| exec::run("outpost", args, root).unwrap();
        assert!(run(&["add", "."]).success() && run(&["commit", "-m", message]).success());
    }

    #[test]
    fn an_outpost_diff_is_read_one_path_to_a_line_and_a_refusal_is_an_error() {
        let read = read_diff(&said("src/a.rs\n\nsrc/b.rs\n")).unwrap();
        assert_eq!(read, ["src/a.rs", "src/b.rs"]);
        assert!(read_diff(&refused("no repository")).is_err());
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn a_branch_with_no_upstream_reports_no_unpushed_commits_rather_than_all_of_them() {
        let none = unpushed(&repo("vcs-unpushed"), Some(Kind::Git)).unwrap();
        assert!(none.is_empty(), "{none:?}");
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn a_bare_outpost_directory_is_not_taken_for_a_repository() {
        let root = crate::testdir::make("vcs-outpost-bare");
        std::fs::create_dir_all(root.join(".outpost")).unwrap();
        assert_eq!(holders(&root), Vec::new());
        assert_eq!(live_holder(&root), None);
        // Asked anyway, every question is refused.
        all_refused(&[
            tracked(&root, None).err(),
            unpushed(&root, None).err(),
            commits(&root, None).err(),
        ]);
    }

    /// Asserts that each question was refused.
    fn all_refused(answers: &[Option<String>]) {
        assert!(answers.iter().all(Option::is_some), "{answers:?}");
    }

    /// A repository `outpost init` made, or `None` where outpost is not installed.
    fn outpost_repo(name: &str) -> Option<crate::testdir::Scratch> {
        made_by("outpost", name)
    }

    /// `outpost_repo` with the program as a parameter, so a test can reach the absent-tool arm.
    fn made_by(program: &str, name: &str) -> Option<crate::testdir::Scratch> {
        let dir = crate::testdir::make(name);
        let made = std::process::Command::new(program)
            .args(["init"])
            .current_dir(&dir)
            .output()
            .ok()?;
        assert!(made.status.success(), "{program} init");
        Some(dir)
    }

    /// CI runners have no outpost, so this arm decides whether the outpost tests run.
    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn a_tool_nothing_installed_makes_no_repository_rather_than_failing() {
        assert!(made_by("outpost-that-nothing-installs", "vcs-no-such-tool").is_none());
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn a_repository_holding_no_commit_refuses_every_question_rather_than_answering_empty() {
        // Skipped where outpost is not installed.
        if let Some(root) = outpost_repo("vcs-outpost-empty") {
            assert_eq!(holders(&root), vec![Kind::Outpost]);
            let held = Some(Kind::Outpost);
            all_refused(&[tracked(&root, held).err(), commits(&root, held).err()]);
            // No remote and no branch, so there is nothing published to compare against.
            assert_eq!(unpushed(&root, Some(Kind::Outpost)).unwrap(), Vec::new());
            // Nothing declared here, which outpost reports rather than refusing.
            assert_eq!(declared_hook_standing(&root), Some("absent".to_string()));
        }
    }

    /// Out of outpost's reach, an empty answer would read as clean, so each question is refused.
    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn an_outpost_out_of_reach_refuses_every_question_rather_than_answering_empty() {
        let gone = crate::testdir::make("vcs-outpost-gone").join("gone");
        let held = Some(Kind::Outpost);
        all_refused(&[
            tracked(&gone, held).err(),
            changed(&gone, held, Host::Local).err(),
            unpushed(&gone, held).err(),
        ]);
        assert_eq!(declared_hook_standing(&gone), None);
    }

    #[test]
    fn the_longer_history_is_the_live_one_and_level_reads_as_git() {
        assert_eq!(live(Some(41), Some(46)), Kind::Outpost);
        assert_eq!(live(Some(1277), Some(213)), Kind::Git);
        // Level means an up-to-date mirror, so either answer is the same.
        assert_eq!(live(Some(9), Some(9)), Kind::Git);
    }

    /// With both silent, the gates fail with the tool's own reason.
    #[test]
    fn a_history_that_cannot_be_counted_is_not_the_live_one() {
        assert_eq!(live(None, Some(1)), Kind::Outpost);
        assert_eq!(live(Some(1), None), Kind::Git);
        assert_eq!(live(None, None), Kind::Git);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn a_tree_both_hold_is_read_as_whichever_of_them_answers() {
        let root = repo("vcs-both");
        pretend_outpost_holds(&root);
        assert_eq!(holders(&root), vec![Kind::Git, Kind::Outpost]);
        assert_eq!(live_holder(&root), Some(Kind::Git));
        assert!(tracked(&root, Some(Kind::Git)).is_ok());
    }

    #[test]
    fn a_hooks_path_is_read_only_when_git_both_answered_and_named_one() {
        assert_eq!(
            read_hooks_path(&said(".chock/hooks\n")),
            Some(".chock/hooks".to_string())
        );
        for out in [said(""), said("   \n"), refused("not a repository")] {
            assert_eq!(read_hooks_path(&out), None, "{out:?}");
        }
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn a_real_declared_hook_reaches_machine_health_without_being_executed() {
        let dir = repo("declared-health");
        for (key, value) in [
            ("event", "pre-commit"),
            ("command", "chock-missing-fixture-command"),
        ] {
            git(
                &dir,
                &["config", &format!("hook.chock-pre-commit.{key}"), value],
            );
        }
        let rows = crate::setup::doctor::machine_health(
            &dir,
            &crate::setup::pins::AdditionalPins::default(),
        );
        assert!(
            rows.iter()
                .any(|row| row.command.contains("chock-pre-commit") && row.is_failure()),
            "{rows:?}"
        );
    }

    #[test]
    fn declarations_require_version_support_but_empty_lists_do_not_query_it() {
        let hook = pre_commit("chock hook pre-commit");
        assert_eq!(
            confirm_declared_hooks(Vec::new(), || Err("must not query".into())),
            Ok(Vec::new())
        );
        assert_eq!(
            confirm_declared_hooks(vec![hook.clone()], || Ok(said("git version 2.54.0\n"))),
            Ok(vec![hook.clone()])
        );
        for version in ["git version 2.53.0\n", "not a version"] {
            assert_eq!(confirm_declared_hooks(vec![hook.clone()], || Ok(said(version))), Err("cannot confirm Git supports the configured hook declarations; Git 2.54 or later is required".into()));
        }
        assert_eq!(
            confirm_declared_hooks(vec![hook], || Err("query failed".into())),
            Err("query failed".into())
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn pointing_a_real_repository_at_hooks_reports_the_persisted_setting() {
        let dir = repo("point-hooks");
        assert!(point_hooks_at(&dir, ".chock/fixture-hooks"));
        assert_eq!(hooks_path(&dir), Some(".chock/fixture-hooks".into()));
    }

    #[test]
    fn nul_delimited_declarations_keep_multiline_commands_whole() {
        let out = said(
            "hook.other.command\nignored\0hook.chock-pre-commit.event\npre-commit\0hook.chock-pre-commit.command\nchock hook pre-commit\0",
        );
        assert_eq!(
            read_git_hook_declarations(&out).unwrap(),
            vec![pre_commit("chock hook pre-commit")]
        );
        let out = said("hook.chock-pre-push.command\nfirst\nsecond\0");
        assert_eq!(
            read_git_hook_declarations(&out).unwrap(),
            vec![GitHook {
                name: "chock-pre-push".to_string(),
                events: Vec::new(),
                command: Some("first\nsecond".to_string()),
            }]
        );
    }

    #[test]
    fn an_absent_declaration_is_distinct_from_failed_or_truncated_config_output() {
        assert_eq!(
            read_git_hook_declarations(&refused("")).unwrap(),
            Vec::new()
        );
        assert!(
            read_git_hook_declarations(&refused("cannot read config"))
                .unwrap_err()
                .contains("cannot read config")
        );
        for text in [
            "",
            "hook.chock-pre-push.command\nx",
            "no separator\0",
            "hook.chock-other\nx\0",
            "hook.chock-pre-push.unknown\nx\0",
        ] {
            assert!(read_git_hook_declarations(&said(text)).is_err(), "{text:?}");
        }
        let mut out = said("hook.chock-pre-commit.event\npre-commit\0");
        out.truncated = true;
        assert_eq!(
            read_git_hook_declarations(&out),
            Err("Git hook declarations were truncated".to_string())
        );
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_declaration_query_cannot_read_an_ancestor_repository() {
        let dir = crate::testdir::make("hook-no-repository");
        assert_eq!(git_hook_declarations(&dir).unwrap(), Vec::new());
    }

    fn said(stdout: &str) -> exec::Output {
        exec::Output::of(Some(0), stdout, "")
    }

    fn refused(stderr: &str) -> exec::Output {
        exec::Output::of(Some(1), "", stderr)
    }

    #[test]
    fn a_log_that_failed_is_refused_rather_than_read_as_no_commits() {
        assert!(read_git_log(&refused("no upstream")).is_err());
        assert!(read_outpost_log(&refused("no log"), &said("[]"), "aaa").is_err());
        assert!(read_outpost_log(&said("[]"), &refused("no log"), "aaa").is_err());
    }

    /// An unread log also parses as nothing, so only this catches an inverted success check.
    #[test]
    fn a_log_that_succeeded_is_read_rather_than_refused() {
        let json = two_commits();
        assert_eq!(
            read_outpost_log(&said(&json), &said("[]"), "aaa").unwrap(),
            named_commits(&[("bbb", "second")])
        );
        assert_eq!(
            read_git_log(&said("aaa\u{0}Subject\n\u{1}")).unwrap(),
            named_commits(&[("aaa", "Subject\n")])
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn the_commits_behind_head_are_counted_in_the_repository_that_holds_them() {
        let root = repo("vcs-commits");
        assert_eq!(commits(&root, Some(Kind::Git)), Ok(2));
        // An empty commit, counted from below the top: still the two that change a file.
        git(
            &root,
            &["commit", "--quiet", "--allow-empty", "-m", "third"],
        );
        std::fs::create_dir(root.join("below")).unwrap();
        assert_eq!(commits(&root.join("below"), Some(Kind::Git)), Ok(2));
        assert_eq!(
            commits(&crate::testdir::make("vcs-uncounted"), None),
            Err("no repository here, so nothing says how many commits there are".to_string())
        );
    }

    #[test]
    fn a_commit_count_is_read_from_what_each_system_printed() {
        assert_eq!(read_git_count(&said("1277\n")), Ok(1277));
        assert_eq!(
            read_outpost_count(&said("ddeb556 turn 207\n3eb1e41 turn 204\n\n")),
            Ok(2)
        );
    }

    #[test]
    fn a_history_that_could_not_be_counted_is_refused_rather_than_counted_as_empty() {
        assert!(read_git_count(&refused("not a git repository")).is_err());
        assert!(read_outpost_count(&refused("no repository here")).is_err());
    }

    #[test]
    fn a_history_chock_had_to_truncate_is_refused_rather_than_counted_short() {
        let mut cut = said("ddeb556 turn 207\n");
        cut.truncated = true;
        assert!(read_outpost_count(&cut).is_err());
    }

    #[test]
    fn a_count_that_is_not_a_number_is_refused_rather_than_read_as_no_commits() {
        assert!(
            read_git_count(&said("HEAD\n"))
                .unwrap_err()
                .starts_with("git printed a commit count chock cannot read")
        );
    }

    #[test]
    fn an_agent_log_that_succeeded_is_read_rather_than_refused() {
        let all = log(&[("bbb", &["aaa"], "a person"), ("aaa", &[], "first")]);
        let agent = log(&[("bbb", &["aaa"], "a person")]);
        assert_eq!(
            read_outpost_log(&said(&all), &said(&agent), "aaa").unwrap(),
            Vec::<(String, String)>::new()
        );
    }

    #[test]
    fn a_repository_with_no_remote_has_no_tip_rather_than_an_error() {
        assert_eq!(
            read_remote_tip(&said("main"), &refused("No remote named 'origin' is set.")).unwrap(),
            None
        );
    }

    #[test]
    fn a_tree_that_cannot_name_its_own_branch_is_refused_before_the_remote_is_asked() {
        let err = read_remote_tip(&refused("not a repository"), &said("[]")).unwrap_err();
        assert!(err.contains("could not name the current branch"), "{err}");
    }

    #[test]
    fn a_remote_that_could_not_be_reached_or_read_is_refused_rather_than_read_as_no_remote() {
        let err = read_remote_tip(
            &said("main"),
            &refused("Network error: error sending request"),
        )
        .unwrap_err();
        assert!(err.contains("could not reach the remote"), "{err}");
        let err = read_remote_tip(&said("main"), &said("{")).unwrap_err();
        assert!(err.contains("printed branches chock cannot read"), "{err}");
    }

    /// Commits as a log reader answers them: each id with its message.
    fn named_commits(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        let owned = |(id, message): &(&str, &str)| (id.to_string(), message.to_string());
        pairs.iter().map(owned).collect()
    }

    /// The outpost log of `bbb`, "second", on `aaa`, "first".
    fn two_commits() -> String {
        log(&[("bbb", &["aaa"], "second"), ("aaa", &[], "first")])
    }

    fn log(commits: &[(&str, &[&str], &str)]) -> String {
        let entries: Vec<String> = commits
            .iter()
            .map(|(id, parents, message)| {
                let parents: Vec<String> = parents.iter().map(|p| format!("\"{p}\"")).collect();
                format!(
                    "{{\"id\":\"{id}\",\"parent_ids\":[{}],\"message\":{}}}",
                    parents.join(","),
                    serde_json::to_string(message).unwrap()
                )
            })
            .collect();
        format!("[{}]", entries.join(","))
    }

    #[test]
    fn the_remote_tip_is_found_whether_the_branch_carries_the_remote_name_or_not() {
        let plain = r#"[{"name":"main","commit_id":"aaa","is_current":false}]"#;
        let prefixed = r#"[{"name":"origin/main","commit_id":"bbb","is_current":false}]"#;
        assert_eq!(
            read_remote_tip(&said("main"), &said(plain)).unwrap(),
            Some("aaa".to_string())
        );
        assert_eq!(
            read_remote_tip(&said("main"), &said(prefixed)).unwrap(),
            Some("bbb".to_string())
        );
    }

    #[test]
    fn a_branch_the_remote_does_not_have_leaves_nothing_to_compare_against() {
        let json = r#"[{"name":"main","commit_id":"aaa","is_current":false}]"#;
        assert_eq!(
            read_remote_tip(&said("feature"), &said(json)).unwrap(),
            None
        );
    }

    #[test]
    fn a_filter_that_answered_with_the_whole_log_is_refused_rather_than_subtracted() {
        let all = two_commits();
        let err = since(&all, &all, "aaa").unwrap_err();
        assert!(err.contains("`--only-agent` with the whole log"), "{err}");
    }

    #[test]
    fn a_filter_that_named_some_of_the_log_is_still_subtracted() {
        let all = two_commits();
        let agent = log(&[("bbb", &["aaa"], "second")]);
        assert_eq!(since(&all, &agent, "aaa").unwrap(), vec![]);
    }

    #[test]
    fn the_commits_since_the_remote_tip_stop_at_it_and_leave_out_what_an_agent_wrote() {
        let (person, turn) = ("a person wrote this", "[claude-code] turn 136");
        let by_agent = log(&[("bbb", &["aaa"], turn)]);
        let both = [("ccc", "third"), ("bbb", "second")];
        let cases = [
            ("third", "second", "[]", &both[..]),
            (person, turn, by_agent.as_str(), &[("ccc", person)]),
        ];
        for (third, second, agent, kept) in cases {
            let all = log(&[
                ("ccc", &["bbb"], third),
                ("bbb", &["aaa"], second),
                ("aaa", &[], "first"),
            ]);
            let found = since(&all, agent, "aaa").unwrap();
            assert_eq!(found, named_commits(kept), "agent log {agent}");
        }
    }

    #[test]
    fn a_tip_beyond_the_history_read_or_a_log_that_does_not_parse_is_refused() {
        let all = log(&[("ccc", &["bbb"], "third"), ("bbb", &["aaa"], "second")]);
        assert!(since(&all, "[]", "zzz").is_err());
        let unread = "outpost printed a log chock cannot read";
        assert!(since("{", "[]", "zzz").unwrap_err().starts_with(unread));
        assert!(since(&all, "{", "zzz").unwrap_err().starts_with(unread));
    }

    #[test]
    fn each_commit_is_read_out_of_the_git_log_with_its_own_message() {
        let log = "aaa\u{0}Subject one\n\nbody one\n\u{1}\nbbb\u{0}Subject two\n\u{1}";
        assert_eq!(
            split_git_log(log),
            named_commits(&[
                ("aaa", "Subject one\n\nbody one\n"),
                ("bbb", "Subject two\n")
            ])
        );
    }

    #[test]
    fn a_tree_yields_every_file_under_the_directory_holding_it() {
        let src = node("src", vec![node("lib.rs", vec![]), node("main.rs", vec![])]);
        let tree = node("", vec![src]);
        assert_eq!(walked(&tree), ["src/lib.rs", "src/main.rs"]);
    }

    #[test]
    fn a_file_at_the_root_is_named_without_a_leading_slash() {
        let tree = node("", vec![node("Cargo.toml", vec![])]);
        assert_eq!(walked(&tree), ["Cargo.toml"]);
    }

    #[test]
    fn nesting_is_followed_to_any_depth() {
        let deep = node("b", vec![node("c.rs", vec![])]);
        let tree = node("", vec![node("a", vec![deep])]);
        assert_eq!(walked(&tree), ["a/b/c.rs"]);
    }

    #[test]
    fn a_node_that_is_neither_a_file_nor_a_directory_is_stepped_over() {
        let commit = Node {
            node: Entry::Other(serde::de::IgnoredAny),
            children: vec![node("", vec![node("x.rs", vec![])])],
        };
        assert_eq!(walked(&commit), ["x.rs"]);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn a_tree_with_no_repository_under_it_is_not_claimed_by_either() {
        let dir = crate::testdir::make("vcs-none");
        assert_eq!(live_holder(&dir), None);
        assert!(tracked(&dir, None).is_err());
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_git_checkout_is_answered_by_git_and_an_outpost_one_by_outpost() {
        let git = crate::testdir::make("vcs-git");
        std::fs::create_dir_all(git.join(".git")).unwrap();
        // A worktree's `.git` is a file, and it is still a git checkout.
        let worktree = crate::testdir::make("vcs-worktree");
        put(&worktree, &[(".git", "gitdir: /elsewhere\n")]);
        let outpost = crate::testdir::make("vcs-outpost");
        pretend_outpost_holds(&outpost);
        for (dir, kind, command) in [
            (&git, Kind::Git, "git"),
            (&worktree, Kind::Git, "git"),
            (&outpost, Kind::Outpost, "outpost"),
        ] {
            assert_eq!(Kind::of(dir), Some(kind), "{}", dir.display());
            assert_eq!(kind.command(), command);
        }
    }

    fn ran(stdout: &str, code: Option<i32>) -> exec::Output {
        exec::Output::of(code, stdout, "no repository")
    }

    #[test]
    fn git_separates_paths_by_nul_so_a_newline_in_one_stays_in_it() {
        let listed = ran("src/a.rs\0src/odd\nname.rs\0", Some(0));
        let read = read_nul(&listed, NOT_LISTED).unwrap();
        assert_eq!(read, ["src/a.rs", "src/odd\nname.rs"]);
    }

    #[test]
    fn a_git_that_found_no_repository_is_an_error_not_an_empty_tree() {
        assert_eq!(
            read_nul(&ran("", Some(128)), NOT_LISTED),
            Err("git ls-files read no repository here: no repository".to_string())
        );
    }

    #[test]
    fn an_outpost_that_failed_is_an_error_not_an_empty_tree() {
        assert_eq!(
            read_outpost(&ran("", Some(1))),
            Err("outpost could not read the tree: no repository".to_string())
        );
    }

    #[test]
    fn a_tree_wrapped_in_the_nodes_outpost_adds_is_still_read() {
        let tree = r#"{
          "node": {"Commit": {"node": {"hash": "aa", "message": "m"}}},
          "children": [{
            "node": {"Directory": {"node": {"name": ""}}},
            "children": [{
              "node": {"VNode": {"node": {"hash": "bb"}}},
              "children": [
                {"node": {"File": {"node": {"name": "Cargo.toml"}}}},
                {
                  "node": {"Directory": {"node": {"name": "src"}}},
                  "children": [{
                    "node": {"VNode": {"node": {"hash": "cc"}}},
                    "children": [{"node": {"File": {"node": {"name": "lib.rs"}}}}]
                  }]
                }
              ]
            }]
          }]
        }"#;
        assert_eq!(
            read_outpost(&ran(tree, Some(0))).unwrap(),
            vec!["Cargo.toml".to_string(), "src/lib.rs".to_string()]
        );
    }

    #[test]
    fn a_tree_that_lists_each_entry_with_its_path_gives_its_files() {
        let listed = serde_json::json!([
            {"path": "src", "name": "src", "kind": "Dir", "mode": 16384, "id": "aa", "meta": null},
            {"path": "src/lib.rs", "name": "lib.rs", "kind": "File", "mode": 33188, "id": "bb"},
            {"path": "Cargo.toml", "name": "Cargo.toml", "kind": "File", "size": 1, "id": "cc"}
        ]);
        assert_eq!(files_in(listed).unwrap(), ["src/lib.rs", "Cargo.toml"]);
        let pathless = serde_json::json!([{"name": "lib.rs", "kind": "File"}]);
        let err = files_in(pathless).unwrap_err().to_string();
        assert!(err.contains("missing field `path`"), "{err}");
    }

    #[test]
    fn a_tree_outpost_printed_in_a_shape_chock_does_not_know_stops_the_gate() {
        assert!(
            read_outpost(&ran("not json", Some(0)))
                .unwrap_err()
                .starts_with("outpost printed a tree chock cannot read")
        );
    }

    #[test]
    fn joining_leaves_out_the_empty_half_whichever_half_it_is() {
        assert_eq!(join("", "Cargo.toml"), "Cargo.toml");
        assert_eq!(join("src", ""), "src");
        assert_eq!(join("src", "lib.rs"), "src/lib.rs");
        assert_eq!(join("", ""), "");
    }

    /// git names a commit's index from the top of the work tree; an index outside this
    /// repository's git directory gives none.
    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn a_commit_index_is_one_in_this_repository_s_git_directory() {
        let root = crate::testdir::repo("vcs-commit-index", &[("src/a.rs", "")]);
        let other = crate::testdir::repo("vcs-commit-index-other", &[("src/a.rs", "")]);
        let held = commit_index_at(&root.join("src"), Path::new(".git/index")).unwrap();
        let real = |path: &Path| std::fs::canonicalize(path).unwrap();
        assert_eq!(real(&held), real(&root.join(".git/index")));
        let absolute = root.join(".git/index.lock");
        assert_eq!(commit_index_at(&root, &absolute), Some(absolute));
        assert_eq!(commit_index_at(&root, &other.join(".git/index")), None);
        assert_eq!(commit_index_at(&root, Path::new("src/index")), None);
        assert_eq!(commit_index_at(&root, Path::new("index")), None);
        let named = ["ls-files", "--error-unmatch", "src/a.rs"];
        assert!(git_on(&root, None, &named));
        assert!(
            !git_on(&root, Some(&root.join(".git/empty")), &named),
            "an empty index"
        );
    }
}
