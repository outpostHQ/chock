//! The steps around a run of the gates. Before it, the suite runs once where it can, and a push
//! tests the members its change reaches; after it, the records move and a commit carries passes.

use std::collections::BTreeSet;
use std::path::Path;

use super::{Asker, Tier, VERSION};
use crate::gates::coverage::crap;
use crate::project::config::Config;
use crate::project::vcs;
use crate::project::workspace::{Metadata, Package};
use crate::run::report::{Gating, Run};
use crate::run::verdicts::committed;
use crate::run::{self, Ctx, Reach};

/// The files that every member reads, so a change to one reaches every member.
const EVERYWHERE: [&str; 8] = [
    "Cargo.toml",
    "Cargo.lock",
    "rust-toolchain",
    "rust-toolchain.toml",
    ".cargo/config",
    ".cargo/config.toml",
    ".config/nextest.toml",
    crate::project::config::FILE,
];

/// Where `test` and `coverage` both run, and the runner and the coverage command are chock's own,
/// the coverage run gives the `test` verdict too, so the suite runs once.
pub(super) fn one_suite(mut ctx: Ctx, chosen: &[&run::Gate], config: Option<&Config>) -> Ctx {
    let named = |name: &str| chosen.iter().any(|gate| gate.name == name);
    let own = config.is_none_or(|set| set.runner.is_none() && set.coverage.is_none());
    // A push's members narrow both commands alike; a filter narrows the runner's alone.
    let whole = ctx.build.is_empty() && ctx.scope.filter.is_none();
    ctx.coverage.serves_tests = own && whole && named("test") && named("coverage");
    ctx
}

/// At a push, the suite runs for the members the change reaches; CI and `chock run` run it for all.
#[expect(clippy::print_stderr, reason = "the hook tells the user on stderr")]
pub(super) fn reached_at_push(mut ctx: Ctx, tier: Tier, chosen: &[&run::Gate]) -> Ctx {
    if let Some((packages, reach)) = at_push(&ctx, tier, chosen) {
        let names = packages.join(", ");
        eprintln!("chock: the push tests {names}, which the change reaches");
        ctx.scope.packages = packages;
        ctx.scope.reach = Some(reach);
    }
    ctx
}

/// The members a push tests and where they lie, or `None` where it tests every member: outside a
/// push, where a gate of the suite runs a command chock cannot narrow, or with no upstream.
fn at_push(ctx: &Ctx, tier: Tier, chosen: &[&run::Gate]) -> Option<(Vec<String>, Reach)> {
    let runs = |name: &str| chosen.iter().any(|gate| gate.name == name);
    let asked = tier == Tier::Pushing && ctx.scope == run::Scope::default();
    let suite = run::SUITE.iter().any(|name| runs(name));
    let narrowed = asked && suite && narrowable(ctx, &runs) && vcs::has_upstream(&ctx.root);
    let changed = narrowed.then(|| ctx.changed().ok()).flatten()?;
    reached(&Metadata::of(&ctx.root).ok()?, &ctx.root, changed)
}

/// Whether each gate of the suite in the run can be narrowed. A record that a narrowed run would
/// write first, without the other members, keeps the run whole.
fn narrowable(ctx: &Ctx, runs: &dyn Fn(&str) -> bool) -> bool {
    let command = crate::gates::tools::suite::narrowable;
    let tests = !(runs("test") || runs("idempotent")) || command(&ctx.runner.argv);
    let covers = runs("coverage") || runs("crap");
    let recorded = ctx.baseline.has("coverage") && command(&ctx.coverage.argv);
    let scored = ctx.root.join(crap::baseline()).is_file();
    tests && (!covers || recorded) && (!runs("crap") || scored)
}

/// The members the change reaches, by name, and where each member lies; `None` where it reaches
/// all or none, or touches a file that every member reads or that no member holds.
fn reached(metadata: &Metadata, root: &Path, changed: &[String]) -> Option<(Vec<String>, Reach)> {
    // The change set is the workspace's only where the workspace lies at the root.
    let at_root = crate::project::relative(root, Path::new(&metadata.workspace_root)).is_empty();
    let owners = at_root.then(|| metadata.owners(root))?;
    let mut reached = BTreeSet::new();
    for file in changed.iter().filter(|file| !bookkeeping(file)) {
        let owner = owners.iter().find(|(dir, _)| Reach::under(file, dir));
        let (_, package) = owner.filter(|_| !EVERYWHERE.contains(&file.as_str()))?;
        reached.insert(package.name.as_str());
    }
    let uses = |package: &Package, reached: &BTreeSet<&str>| {
        let by_path = package
            .dependencies
            .iter()
            .filter(|dep| dep.source.is_none());
        by_path
            .map(|dep| dep.name.as_str())
            .any(|name| reached.contains(name))
    };
    // Each member that depends on a reached one, directly or through another member.
    let unreached = |reached: &BTreeSet<&str>, package: &Package| {
        !reached.contains(package.name.as_str()) && uses(package, reached)
    };
    while let Some((_, more)) = owners
        .iter()
        .find(|(_, package)| unreached(&reached, package))
    {
        reached.insert(more.name.as_str());
    }
    let some = !reached.is_empty() && reached.len() < owners.len();
    let dirs = owners.into_iter().map(|(dir, package)| {
        let held = reached.contains(package.name.as_str());
        (dir, held)
    });
    let dirs: Vec<(String, bool)> = dirs.collect();
    let names = reached.iter().map(ToString::to_string).collect();
    some.then(|| (names, Reach::of(dirs)))
}

/// A file that no test reads: chock's and Outpost's own state, build output, and the coverage
/// report. chock's config is not one, since it names the features and the commands.
fn bookkeeping(file: &str) -> bool {
    let first = file.split('/').next().unwrap_or_default();
    let state = first == ".chock" && file != crate::project::config::FILE;
    state || matches!(first, ".outpost" | "target") || crate::project::PRODUCED.contains(&file)
}

impl Asker {
    /// How the end of the run treats a record: a commit's hook stages what it writes.
    fn gating(self) -> Gating {
        if self == Asker::Commit {
            Gating::Commit
        } else {
            Gating::Other
        }
    }
}

/// Moves the records a run measured; a commit that passed also carries the passes this clone holds.
#[expect(clippy::print_stderr, reason = "the hook tells the user on stderr")]
pub(super) fn settled(ctx: &Ctx, result: &Run, asker: Asker, config: Option<&Config>) {
    let gating = asker.gating();
    run::report::settle(&ctx.root, &ctx.baseline, &result.gates, VERSION, gating);
    let passed = gating == Gating::Commit && result.verdict().code() == 0;
    if let Some(said) = passed.then(|| carry(ctx, config)).flatten() {
        eprintln!("chock: {said}");
    }
}

/// The passes this clone holds for the tree it commits, written into the commit. Where the commit
/// leaves out a change, only those of gates that name their files and read none of the change.
fn carry(ctx: &Ctx, config: Option<&Config>) -> Option<String> {
    let left = run::baseline::left_out(&ctx.root);
    let mut gates = super::select(&[], config).unwrap_or_default();
    gates.retain(|gate| left.is_empty() || reads_none_of(gate, &left));
    let carried = run::verdicts::kept_passes(&gates, ctx);
    committed::carry(&ctx.root, &carried, vcs::commit_index(&ctx.root).as_deref())
}

/// Whether the gate names the only files it reads and `left` holds none of them, so its pass on
/// the work tree is a pass on the commit too.
fn reads_none_of(gate: &run::Gate, left: &[String]) -> bool {
    let files = gate.reads.and_then(|reads| reads.files);
    files.is_some_and(|keep| !left.iter().any(|path| keep(std::path::Path::new(path))))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A gate that names its files carries its pass past a change it does not read; a gate that
    /// may read any file, or reads the change, does not.
    #[test]
    fn a_pass_is_carried_past_a_change_left_out_only_by_a_gate_that_reads_none_of_it() {
        let left = ["HANDOFF.md".to_string(), "proofs/a.v".to_string()];
        let gate = |name: &str| crate::gates::find(name).unwrap();
        assert!(reads_none_of(gate("workflows"), &left) && reads_none_of(gate("toolchain"), &left));
        let workflow = [".github/workflows/ci.yml".to_string()];
        assert!(
            !reads_none_of(gate("workflows"), &workflow),
            "it reads the change"
        );
        assert!(!reads_none_of(gate("lines"), &left), "it may read any file");
    }

    /// A workspace at `/w` of a root package and three members: `b` uses `a`, `c` uses `b`, and
    /// `d` uses nothing; a registry crate named `a` is no member.
    fn workspace() -> Metadata {
        let package = |name: &str, dir: &str, uses: &[(&str, bool)]| {
            let deps: Vec<String> = (uses.iter())
                .map(|(dep, by_path)| {
                    let source = if *by_path {
                        "null"
                    } else {
                        r#""registry+https://github.com/rust-lang/crates.io-index""#
                    };
                    format!(r#"{{"name":"{dep}","source":{source}}}"#)
                })
                .collect();
            format!(
                r#"{{"id":"{name}","name":"{name}","manifest_path":"/w{dir}/Cargo.toml","dependencies":[{}]}}"#,
                deps.join(",")
            )
        };
        let packages = [
            package("top", "", &[]),
            package("a", "/crates/a", &[]),
            package("b", "/crates/b", &[("a", true)]),
            package("c", "/crates/c", &[("b", true)]),
            package("d", "/crates/d", &[("a", false)]),
        ];
        let ids = r#""top","a","b","c","d""#;
        let json = format!(
            r#"{{"workspace_root":"/w","workspace_members":[{ids}],"packages":[{}]}}"#,
            packages.join(",")
        );
        Metadata::parse(&json).unwrap()
    }

    fn reach(changed: &[&str]) -> Option<Vec<String>> {
        let changed: Vec<String> = changed.iter().map(|file| (*file).to_string()).collect();
        reached(&workspace(), Path::new("/w"), &changed).map(|(names, _)| names)
    }

    /// A change reaches the member that holds it and each member that depends on that one.
    #[test]
    fn a_change_reaches_its_member_and_each_member_that_depends_on_it() {
        let names = |names: &[&str]| Some(names.iter().map(|it| (*it).to_string()).collect());
        assert_eq!(reach(&["crates/a/src/lib.rs"]), names(&["a", "b", "c"]));
        assert_eq!(reach(&["crates/c/src/lib.rs"]), names(&["c"]));
        assert_eq!(
            reach(&["crates/d/tests/t.rs", ".chock/cache.jsonl"]),
            names(&["d"]),
            "a crate of the registry named `a` is no member, and chock's state reaches nothing"
        );
        assert_eq!(reach(&["src/main.rs"]), names(&["top"]), "the root package");
        assert_eq!(
            reach(&["crates/ab/x.rs"]),
            names(&["top"]),
            "no prefix match"
        );
    }

    /// The whole workspace runs where the change reaches every member or none, or touches a file
    /// every member reads.
    #[test]
    fn a_change_to_what_every_member_reads_or_to_no_member_runs_them_all() {
        for every in EVERYWHERE {
            assert_eq!(reach(&["crates/c/src/lib.rs", every]), None, "{every}");
        }
        assert_eq!(reach(&[]), None, "nothing changed");
        assert_eq!(reach(&[".outpost/x", "target/y", "lcov.info"]), None);
        assert_eq!(
            reach(&["src/main.rs", "crates/a/x.rs", "crates/d/x.rs"]),
            None,
            "every member"
        );
        let elsewhere = reached(&workspace(), Path::new("/w/crates/a"), &[]);
        assert!(elsewhere.is_none(), "the root is not the workspace's");
    }

    /// A push tests the members its change reaches where chock can narrow each command of the
    /// suite and holds the records that a narrowed run leaves alone; another run tests them all.
    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn a_push_tests_the_members_its_change_reaches_where_each_command_narrows() {
        let member = |name: &str| format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n");
        let (a, b, scores) = (member("a"), member("b"), crap::baseline());
        let workspace = "[workspace]\nmembers = [\"a\", \"b\"]\nresolver = \"2\"\n";
        let files = [
            ("Cargo.toml", workspace),
            ("a/Cargo.toml", &a),
            ("b/Cargo.toml", &b),
        ];
        let sources = [
            ("a/src/lib.rs", ""),
            ("b/src/lib.rs", ""),
            (scores.as_str(), "{}"),
        ];
        let dir = crate::testdir::repo("around-push", &[&files[..], &sources].concat());
        let git = |args: &[&str]| crate::exec::run("git", args, &dir).unwrap().success();
        assert!(git(&["branch", "base"]) && git(&["branch", "--set-upstream-to=base"]));
        std::fs::write(dir.join("b/src/lib.rs"), "pub fn b() {}\n").unwrap();
        let who = ["-c", "user.email=t@example.com", "-c", "user.name=t"];
        assert!(git(&[&who[..], &["commit", "-qam", "b"]].concat()));
        let held = || {
            let mut ctx = Ctx::at(&dir);
            ctx.vcs = Some(vcs::Kind::Git);
            ctx
        };
        let recorded = || {
            let mut ctx = held();
            ctx.baseline
                .set("coverage", crate::run::baseline::Series::new());
            ctx
        };
        let suite = ["test", "coverage", "crap"].map(|name| crate::gates::find(name).unwrap());
        let tested = |ctx: Ctx, tier: Tier| reached_at_push(ctx, tier, &suite).scope;
        let pushed = tested(recorded(), Tier::Pushing);
        assert_eq!(pushed.packages, ["b"]);
        assert!(
            pushed
                .reach
                .is_some_and(|reach| !reach.holds("a/src/lib.rs"))
        );
        let mut made = recorded();
        made.runner.argv = vec!["make".to_string(), "test".to_string()];
        // make cannot narrow, a run with no coverage record stays whole, and a commit is no push.
        let whole = [
            (made, Tier::Pushing),
            (held(), Tier::Pushing),
            (recorded(), Tier::Committing),
        ];
        let packages = whole.map(|(ctx, tier)| tested(ctx, tier).packages);
        assert_eq!(packages, [Vec::<String>::new(), vec![], vec![]]);
    }

    /// A file is judged where its own member is reached: the deepest directory above it decides.
    #[test]
    fn a_file_is_judged_where_the_change_reaches_its_own_member() {
        let changed = ["crates/b/src/lib.rs".to_string()];
        let (_, reach) = reached(&workspace(), Path::new("/w"), &changed).unwrap();
        assert!(reach.holds("crates/b/src/lib.rs"));
        assert!(reach.holds("crates/c/src/lib.rs"), "c depends on b");
        assert!(!reach.holds("crates/a/src/lib.rs"));
        assert!(
            !reach.holds("src/main.rs"),
            "the root package is not reached"
        );
        assert!(
            Reach::default().holds("src/main.rs"),
            "no reach judges every file"
        );
    }
}
