//! What every gate is handed: the root, the record, and what the project's config decides.

use std::path::PathBuf;

use super::FirstRun;
use crate::gates;
use crate::project::config::Config;
use crate::run::baseline::Baseline;

/// Where a run happens: on a person's machine, or in CI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Host {
    /// A person's machine, where a run writes the records.
    Local,
    /// CI, which writes no record and fails a gain the record does not hold.
    Ci,
}

/// What every gate is handed, filled once from the config and the machine, so a test can set any
/// of it. A gate edits no source; `init`'s ignores cover what its tool leaves behind.
#[derive(Debug, Clone)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag is one switch of the run, and code outside `run` builds this struct"
)]
pub struct Ctx {
    /// The root of the tree the run checks.
    pub root: PathBuf,
    /// The recorded debt that each gate compares its read with.
    pub baseline: Baseline,
    /// How many chock runs this one is nested inside.
    pub depth: u32,
    /// How many jobs a spawned tool may run at once, from this machine's memory, not its cores.
    pub jobs: usize,
    /// The command that runs the suite, and the tools it calls.
    pub runner: Runner,
    /// The command that writes the coverage report.
    pub coverage: Coverage,
    /// How wide a commit subject and how long its body may be.
    pub message: crate::gates::repo::commits::Limits,
    /// Members nobody receives, such as fuzz harnesses and benchmarks.
    pub not_shipped: Vec<String>,
    /// One `outpost check --json` shared by every gate in a run, so the tree is read once.
    pub checked: std::sync::Arc<std::sync::OnceLock<Result<crate::gates::outpost::Check, String>>>,
    /// Which packages `miri` runs over; empty is the whole workspace.
    pub miri: crate::project::config::Scope,
    /// Every file under the root, walked once and shared by every gate.
    pub listing: std::sync::Arc<std::sync::OnceLock<Result<crate::project::Listing, String>>>,
    /// Which repository's history the gates read, where both git and Outpost hold the tree.
    pub vcs: Option<crate::project::vcs::Kind>,
    /// The suite's first run, shared by `test` and `idempotent` so a green tree runs it once.
    pub suite: FirstRun,
    /// The coverage run that tested nothing, where the suite then ran on its own for `test`.
    pub covered: std::sync::Arc<std::sync::OnceLock<crate::exec::Output>>,
    /// The feature flags cargo builds with.
    pub features: Vec<String>,
    /// The target and profile flags in cargo's spelling; empty is the host and default profiles.
    pub build: Vec<String>,
    /// The project's own declared checks.
    pub commands: Vec<crate::project::config::Command>,
    /// Phrases the project refuses in its source.
    pub forbidden: Vec<crate::project::config::Forbidden>,
    /// Rust files `mutest` leaves alone, each with its reason.
    pub not_mutated: Vec<crate::project::config::Unmutated>,
    /// Leaks the project reviewed and accepted, which `history` does not report.
    pub accepted: Vec<crate::project::config::Accepted>,
    /// Paths and crates only some files or packages may use.
    pub seams: Vec<crate::project::config::Seam>,
    /// Calls whose first argument one file reads.
    pub owners: Vec<crate::project::config::Owner>,
    /// Calls that need another call in the same function.
    pub calls: Vec<crate::project::config::Paired>,
    /// The project's own credential shapes.
    pub secrets: Vec<crate::project::config::Secret>,
    /// Ratchets held to zero rather than to their record.
    pub strict: Vec<String>,
    /// Ratchets held to zero in each file the change touched.
    pub clean_when_touched: Vec<String>,
    /// The files the change touched, read once where a gate first asks.
    pub changed: std::sync::Arc<std::sync::OnceLock<Result<Vec<String>, String>>>,
    /// Whether this is CI's run, which writes no record and fails a gain the record does not hold.
    pub ci: bool,
    /// Whether a gate that narrows a local run to the change must measure the whole tree.
    pub whole: bool,
    /// Whether every gate is judged again, with no verdict recalled; the new one is still kept.
    pub no_cache: bool,
    /// The part of the Miri suite this run takes, from `--miri-partition`; `None` is all of it.
    pub miri_part: Option<crate::gates::tools::miri::Part>,
    /// The part of the suite the `test` gate runs, from `--package` and `--filter`.
    pub scope: Scope,
    /// The command the suite runs under, from `test_wrapper`; empty runs it directly.
    pub test_wrapper: Vec<String>,
    /// Flags mutest takes after chock's own, from `mutest_args`.
    pub mutest_args: Vec<String>,
    /// Whether a whole-crate mutest run gives every test a verdict, from `mutest_exhaustive`.
    pub exhaustive: bool,
    /// How `profile` holds each lint table to the lint floor, from `lint_floor`.
    pub lint_floor: Option<bool>,
    /// Where chock finds the command of a tool it downloaded for itself.
    pub tools: crate::gates::proofs::Tools,
}

impl Ctx {
    /// Every capability at its neutral setting. A run overrides it from the config; a test sets
    /// what it needs.
    #[must_use]
    pub fn for_root(root: PathBuf, baseline: Baseline) -> Self {
        Self {
            root,
            baseline,
            depth: 0,
            jobs: 1,
            runner: default_runner(),
            coverage: default_coverage(),
            message: crate::gates::repo::commits::Limits::default(),
            not_shipped: Vec::new(),
            checked: std::sync::Arc::default(),
            miri: crate::project::config::Scope::default(),
            listing: std::sync::Arc::default(),
            vcs: None,
            suite: std::sync::Arc::default(),
            covered: std::sync::Arc::default(),
            features: Vec::new(),
            build: Vec::new(),
            commands: Vec::new(),
            forbidden: Vec::new(),
            not_mutated: Vec::new(),
            accepted: Vec::new(),
            seams: Vec::new(),
            owners: Vec::new(),
            calls: Vec::new(),
            secrets: Vec::new(),
            strict: Vec::new(),
            clean_when_touched: Vec::new(),
            changed: std::sync::Arc::default(),
            ci: false,
            whole: false,
            no_cache: false,
            miri_part: None,
            scope: Scope::default(),
            test_wrapper: Vec::new(),
            mutest_args: Vec::new(),
            exhaustive: false,
            lint_floor: None,
            tools: crate::gates::proofs::Tools::here(),
        }
    }

    /// Every field a project's config decides. The caller sets the root, the record, and the
    /// repository, without which `commits` and `hygiene` measure nothing.
    #[must_use]
    pub fn from_config(config: Option<&Config>) -> Self {
        Self {
            depth: crate::exec::depth(),
            jobs: crate::exec::budget::of_this_machine(crate::exec::budget::PER_JOB_MB),
            runner: runner_for(config),
            coverage: coverage_for(config),
            message: crate::gates::repo::commits::Limits::of(config.and_then(|set| set.message)),
            not_shipped: config
                .and_then(|set| set.not_shipped.clone())
                .unwrap_or_default(),
            miri: config.and_then(|set| set.miri.clone()).unwrap_or_default(),
            features: config.map_or_default(Config::cargo_features),
            build: config.map_or_default(Config::cargo_build),
            commands: config
                .and_then(|set| set.commands.clone())
                .unwrap_or_default(),
            forbidden: config
                .and_then(|set| set.forbidden.clone())
                .unwrap_or_default(),
            not_mutated: config
                .and_then(|set| set.not_mutated.clone())
                .unwrap_or_default(),
            accepted: config
                .and_then(|set| set.history.clone())
                .unwrap_or_default()
                .accepted,
            seams: config.and_then(|set| set.seams.clone()).unwrap_or_default(),
            owners: config
                .and_then(|set| set.owners.clone())
                .unwrap_or_default(),
            calls: config.and_then(|set| set.calls.clone()).unwrap_or_default(),
            secrets: config
                .and_then(|set| set.secrets.clone())
                .unwrap_or_default(),
            strict: config
                .and_then(|set| set.strict.clone())
                .unwrap_or_default(),
            clean_when_touched: config
                .and_then(|set| set.clean_when_touched.clone())
                .unwrap_or_default(),
            test_wrapper: config
                .and_then(|set| set.test_wrapper.clone())
                .unwrap_or_default(),
            mutest_args: config
                .and_then(|set| set.mutest_args.clone())
                .unwrap_or_default(),
            exhaustive: config.and_then(|set| set.mutest_exhaustive) == Some(true),
            lint_floor: config.and_then(|set| set.lint_floor),
            ..Self::for_root(PathBuf::new(), Baseline::default())
        }
    }

    /// The record a gate's sites are named against: none where the project holds it to zero.
    #[must_use]
    pub fn record(&self, gate: &str) -> crate::run::baseline::Series {
        if self.strict.iter().any(|name| name == gate) {
            return crate::run::baseline::Series::default();
        }
        self.baseline.gate(gate)
    }

    /// `record`, less each file this change touched where `clean_when_touched` holds the gate to
    /// zero, so every site in such a file is named.
    #[must_use]
    pub fn named_against(&self, gate: &str) -> crate::run::baseline::Series {
        let mut held = self.record(gate);
        if self.clean_when_touched.iter().any(|name| name == gate) {
            let touched = self.changed().unwrap_or_default();
            held.0.retain(|key, _| {
                let file = crate::run::baseline::file_of(key);
                !touched.iter().any(|path| path == file)
            });
        }
        held
    }

    /// The name and text of each file outside the skipped directories that `keep` takes.
    /// # Errors
    /// The text says which walk or which file read failed.
    pub fn texts(
        &self,
        keep: &dyn Fn(&str, &std::path::Path) -> bool,
    ) -> Result<Vec<(String, String)>, String> {
        let entered = |dir: &str| !crate::project::SKIPPED.contains(&dir);
        let files = crate::project::walked(&self.listing, &self.root, &entered, keep)?;
        let read = |path: PathBuf| {
            let shown = crate::project::relative(&self.root, &path);
            let text = std::fs::read_to_string(&path);
            text.map(|text| (shown.clone(), text))
                .map_err(|e| format!("could not read {shown}: {e}"))
        };
        files.into_iter().map(read).collect()
    }

    /// Where this run happens, from `ci`.
    #[must_use]
    pub fn host(&self) -> Host {
        if self.ci { Host::Ci } else { Host::Local }
    }

    /// The files the change touched, from the repository that holds the tree.
    /// # Errors
    /// The text says why the repository could not list the changed files.
    pub fn changed(&self) -> Result<&[String], String> {
        self.changed
            .get_or_init(|| crate::project::vcs::changed(&self.root, self.vcs, self.host()))
            .as_deref()
            .map_err(Clone::clone)
    }

    /// Features, then target and profile, for a tool that takes cargo's own flags.
    #[must_use]
    pub fn cargo_args(&self) -> Vec<&str> {
        self.features
            .iter()
            .chain(&self.build)
            .map(String::as_str)
            .collect()
    }

    /// The project's feature flags, then its build flags, as cargo is asked for them.
    #[must_use]
    pub fn cargo_flags(&self) -> Vec<String> {
        [self.features.as_slice(), self.build.as_slice()].concat()
    }

    /// One configured build flag's value, such as the triple after `--target`.
    #[must_use]
    pub fn build_flag(&self, flag: &str) -> Option<&str> {
        self.build
            .array_windows()
            .find(|[name, _]| name == flag)
            .map(|[_, value]| value.as_str())
    }

    /// `program` and `args` under the project's `test_wrapper`, which then runs them.
    #[must_use]
    pub fn wrapped<'a>(&'a self, program: &'a str, args: &[&'a str]) -> (&'a str, Vec<&'a str>) {
        let Some((first, rest)) = self.test_wrapper.split_first() else {
            return (program, args.to_vec());
        };
        let mut words: Vec<&str> = rest.iter().map(String::as_str).collect();
        words.push(program);
        words.extend(args);
        (first.as_str(), words)
    }

    /// Refused for a tool that cannot be told the configured target or profile: it would measure a
    /// build the project does not ship and report it as this one.
    /// # Errors
    /// The text names the tool and the build flags it cannot take.
    pub fn default_build(&self, tool: &str) -> Result<(), String> {
        if self.build.is_empty() {
            return Ok(());
        }
        Err(format!(
            "{tool} cannot be told the configured `{}`, so it would measure another build",
            self.build.join(" ")
        ))
    }
}

/// Where chock reads the coverage report from, substituted into the command that writes it.
pub const LCOV: &str = "{lcov}";

/// What writes the report where a project does not name its own command. Enough for a suite that
/// runs in one process; a suite that drives its own binary instruments several and needs its own.
#[must_use]
pub fn default_coverage() -> Coverage {
    // Not `--all-targets`: a `harness = false` bench refuses nextest's listing.
    let argv =
        "cargo llvm-cov nextest --workspace --no-tests=pass --no-fail-fast --lcov --output-path";
    let argv: Vec<String> = argv.split(' ').chain([LCOV]).map(str::to_string).collect();
    Coverage {
        // chock's own command, so chock knows what it calls. A project with its own must say.
        tools: ["cargo", "cargo-llvm-cov", "cargo-nextest"]
            .map(str::to_string)
            .to_vec(),
        ..argv.into()
    }
}

/// The command and its invocation-local measurement stay together when a context is cloned.
#[derive(Debug, Clone)]
pub struct Coverage {
    /// The command that writes the coverage report, with `LCOV` where the report goes.
    pub argv: Vec<String>,
    /// The commands `argv` calls, which chock cannot see in a project's own command.
    pub tools: Vec<String>,
    pub(crate) report: std::sync::Arc<std::sync::OnceLock<Result<gates::coverage::Report, String>>>,
    /// Whether this run's one coverage run also gives the `test` verdict: where the runner and the
    /// command are chock's own and both gates run, they run the same suite.
    pub serves_tests: bool,
}

impl From<Vec<String>> for Coverage {
    fn from(argv: Vec<String>) -> Self {
        Self {
            argv,
            tools: Vec::new(),
            report: std::sync::Arc::default(),
            serves_tests: false,
        }
    }
}

/// What runs the suite where a project does not name its own command. `--no-fail-fast`, since
/// nextest otherwise stops at the first failure and the run would list fewer than exist.
#[must_use]
pub fn default_runner() -> Runner {
    let argv = "cargo nextest run --workspace --no-tests=fail --no-fail-fast";
    Runner {
        argv: argv.split(' ').map(str::to_string).collect(),
        // chock's own runner, so chock knows what it calls. A project with its own must say.
        tools: vec!["cargo".to_string(), "cargo-nextest".to_string()],
    }
}

/// Custom commands are complete argv; only commands chock owns receive Cargo feature flags.
#[must_use]
pub fn runner_for(config: Option<&crate::project::config::Config>) -> Runner {
    let own = own_command(config, |set| {
        [set.runner.as_ref(), set.runner_tools.as_ref()]
    });
    own.map_or_else(
        || {
            // nextest's own `--profile` is a nextest profile; cargo's is `--cargo-profile` there.
            let build = config.map_or_default(Config::cargo_build).into_iter();
            let flags = build.map(|flag| {
                if flag == "--profile" {
                    "--cargo-profile".to_string()
                } else {
                    flag
                }
            });
            let chock = default_runner();
            Runner {
                argv: chocks(config, chock.argv, flags.collect()),
                ..chock
            }
        },
        |(argv, tools)| Runner { argv, tools },
    )
}

/// The command and tools the project names in the fields `pick` reads, after its wrapper.
fn own_command(
    config: Option<&Config>,
    pick: fn(&Config) -> [Option<&Vec<String>>; 2],
) -> Option<(Vec<String>, Vec<String>)> {
    config.and_then(|set| {
        let [argv, tools] = pick(set);
        Some((
            under_wrapper(config, argv?.clone()),
            tools.cloned().unwrap_or_default(),
        ))
    })
}

/// chock's own `argv`, then the project's Cargo feature flags and `more`, after its wrapper.
fn chocks(config: Option<&Config>, argv: Vec<String>, more: Vec<String>) -> Vec<String> {
    let features = config.map_or_default(Config::cargo_features);
    under_wrapper(
        config,
        argv.into_iter().chain(features).chain(more).collect(),
    )
}

/// `argv` after the project's `test_wrapper`, which then runs it.
fn under_wrapper(config: Option<&Config>, argv: Vec<String>) -> Vec<String> {
    let wrapper = config.and_then(|set| set.test_wrapper.clone());
    wrapper
        .unwrap_or_default()
        .into_iter()
        .chain(argv)
        .collect()
}

/// The coverage command the config names, or chock's own when it names none.
#[must_use]
pub fn coverage_for(config: Option<&crate::project::config::Config>) -> Coverage {
    let own = own_command(config, |set| {
        [set.coverage.as_ref(), set.coverage_tools.as_ref()]
    });
    if let Some((argv, tools)) = own {
        return Coverage {
            tools,
            ..argv.into()
        };
    }
    let mut coverage = default_coverage();
    // `cargo llvm-cov nextest` documents no way to be told either, so it would cover the host.
    if config.is_some_and(|set| !set.cargo_build().is_empty()) {
        coverage.report = std::sync::Arc::new(std::sync::OnceLock::from(Err(
            "the default coverage command cannot be told the configured target or profile; name \
             the command that writes the report in `coverage`"
                .to_string(),
        )));
    }
    coverage.argv = chocks(config, std::mem::take(&mut coverage.argv), Vec::new());
    coverage
}

/// The gates that a narrowed suite narrows: the run of the suite, and the coverage run.
pub(crate) const SUITE: [&str; 4] = ["test", "idempotent", "coverage", "crap"];

/// What `--package=NAME,...` and `--filter=TEXT` narrow `test` to, and `--mutate=FILE,...` or
/// `--mutest-partition=K/N` narrow `mutest` to; a push narrows the suite to the members it reaches.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Scope {
    /// The packages the suite runs, from `--package`, or the members a push reaches.
    pub packages: Vec<String>,
    /// The text that test names must hold, from `--filter`.
    pub filter: Option<String>,
    /// The files `mutest` mutates, from `--mutate`.
    pub mutate: Vec<String>,
    /// The part of the crate's files `mutest` mutates, from `--mutest-partition`.
    pub part: Option<crate::gates::tools::miri::Part>,
    /// Where the members lie that a push reaches, so `coverage` and `crap` judge their files alone.
    pub reach: Option<Reach>,
}

impl Scope {
    /// The part that narrows `gate`, as a verdict key names it; `None` where it runs all of it.
    #[must_use]
    pub fn named_for(&self, gate: &str) -> Option<String> {
        let listed = |names: &[String]| (!names.is_empty()).then(|| names.join(","));
        let part = self
            .part
            .map(|part| format!("{}-of-{}", part.index, part.of));
        let suite: &[&str] = &["test", "idempotent"];
        let parts: Vec<String> = [
            ("package", listed(&self.packages), &SUITE[..]),
            ("filter", self.filter.clone(), suite),
            ("mutate", listed(&self.mutate), &["mutest"]),
            ("part", part, &["mutest"]),
        ]
        .into_iter()
        .filter(|(_, _, gates)| gates.contains(&gate))
        .filter_map(|(name, value, _)| value.map(|value| format!("{name}={value}")))
        .collect();
        (!parts.is_empty()).then(|| parts.join(":"))
    }
}

/// Where the members lie, and which of them a push reaches, so that `coverage` and `crap` judge
/// only the files of the members that the run tested.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Reach {
    /// Each member's directory under the root, the deepest first, and whether the change reaches it.
    dirs: Vec<(String, bool)>,
}

impl Reach {
    /// The reach of these member directories, each marked reached or not.
    #[must_use]
    pub fn of(mut dirs: Vec<(String, bool)>) -> Self {
        dirs.sort_by_key(|(dir, _)| std::cmp::Reverse(dir.len()));
        Self { dirs }
    }

    /// Whether the change reaches the member that holds `file`, a path under the root. A file that
    /// no member holds is judged, as a run of every member judges it.
    #[must_use]
    pub fn holds(&self, file: &str) -> bool {
        let owner = self.dirs.iter().find(|(dir, _)| Self::under(file, dir));
        owner.is_none_or(|(_, reached)| *reached)
    }

    /// Whether `file` is under `dir`; every file is under the root, `""`.
    #[must_use]
    pub fn under(file: &str, dir: &str) -> bool {
        let rest = file.strip_prefix(dir);
        dir.is_empty() || rest.is_some_and(|rest| rest.starts_with('/'))
    }
}

/// What runs the suite, and the commands it calls that chock cannot see. A script is in the tree;
/// the clippy and kani it calls are not, so a change to one makes a kept verdict stale.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Runner {
    /// The command that runs the suite.
    pub argv: Vec<String>,
    /// The commands `argv` calls, which chock cannot see in a project's own command.
    pub tools: Vec<String>,
}

#[cfg(test)]
impl Ctx {
    /// A test's context at `root`, holding an empty record.
    pub(crate) fn at(root: &std::path::Path) -> Self {
        Self::for_root(root.to_path_buf(), Baseline::empty("0.1.0"))
    }

    /// A test's context at `root`, which a git repository holds.
    pub(crate) fn in_git(root: &std::path::Path) -> Self {
        let mut ctx = Self::at(root);
        ctx.vcs = Some(crate::project::vcs::Kind::Git);
        ctx
    }

    /// This context with every feature on and with `build`, as a project's config sets them.
    pub(crate) fn building(mut self, build: &[&str]) -> Self {
        self.features = vec!["--all-features".to_string()];
        self.build = crate::testdir::owned(build);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::config::{Accepted, History};

    #[test]
    fn a_verdict_key_names_each_narrowing_of_the_suite() {
        let part = Some(crate::gates::tools::miri::Part { index: 2, of: 4 });
        let scope = Scope {
            packages: vec!["a".to_string()],
            part,
            ..Scope::default()
        };
        assert_eq!(scope.named_for("test").as_deref(), Some("package=a"));
        assert_eq!(scope.named_for("mutest").as_deref(), Some("part=2-of-4"));
        assert_eq!(Scope::default().named_for("test"), None);
    }

    /// A file that is not text stops the read, and the error names it.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_file_that_does_not_read_as_text_is_named() {
        let dir = crate::testdir::make("context-texts");
        std::fs::write(dir.join("a.bin"), [0xff, 0xfe]).unwrap();
        let read = Ctx::at(&dir).texts(&|_, _| true).unwrap_err();
        assert!(read.starts_with("could not read a.bin: "), "{read}");
    }

    #[test]
    fn the_leaks_a_project_accepted_reach_the_history_gate() {
        let fixture = Accepted::fixture();
        let config = Config {
            history: Some(History {
                accepted: vec![fixture.clone()],
            }),
            ..Config::of(["history"])
        };
        assert_eq!(Ctx::from_config(Some(&config)).accepted, vec![fixture]);
        assert_eq!(Ctx::from_config(None).accepted, Vec::<Accepted>::new());
    }

    #[test]
    fn the_lint_floor_key_reaches_the_run_as_the_project_set_it() {
        for setting in [None, Some(true), Some(false)] {
            let config = Config {
                lint_floor: setting,
                ..Config::of(["profile"])
            };
            assert_eq!(Ctx::from_config(Some(&config)).lint_floor, setting);
        }
        assert_eq!(Ctx::from_config(None).lint_floor, None);
    }

    /// A project's own command hides what it calls, so the names it gives are all a key holds.
    #[test]
    fn the_tools_a_project_names_for_its_own_commands_reach_the_run() {
        let unnamed = Config::of(["test"]).own_commands();
        let named = unnamed.clone().naming_tools();
        assert_eq!(runner_for(Some(&named)).tools, ["cargo-nextest"]);
        assert_eq!(coverage_for(Some(&named)).tools, ["cargo-llvm-cov"]);
        assert_eq!(runner_for(Some(&unnamed)).tools, Vec::<String>::new());
        assert_eq!(coverage_for(Some(&unnamed)).tools, Vec::<String>::new());
    }

    /// chock knows what its own commands call, so a list for a command the project did not
    /// replace changes nothing.
    #[test]
    fn the_default_commands_keep_the_tools_chock_knows() {
        let listed = Config {
            runner_tools: Some(vec!["make".to_string()]),
            coverage_tools: Some(vec!["make".to_string()]),
            ..Config::of(["test"])
        };
        assert_eq!(runner_for(Some(&listed)).tools, default_runner().tools);
        assert_eq!(coverage_for(Some(&listed)).tools, default_coverage().tools);
        assert_eq!(
            default_coverage().tools,
            ["cargo", "cargo-llvm-cov", "cargo-nextest"]
        );
    }

    /// The suite's command and the coverage command for `config`, in that order.
    fn argvs(config: Option<&Config>) -> [Vec<String>; 2] {
        [runner_for(config).argv, coverage_for(config).argv]
    }

    /// chock's own two commands, each with `more` after its argv.
    fn chock_and(more: &[&str]) -> [Vec<String>; 2] {
        [default_runner().argv, default_coverage().argv].map(|mut argv| {
            argv.extend(more.iter().map(|arg| (*arg).to_string()));
            argv
        })
    }

    /// A project that names no command gets chock's; one that names its own gets it, even an empty
    /// one, since falling back would run chock's and report the answer as the project's own.
    #[test]
    fn a_command_the_project_names_is_carried_through_and_none_gets_the_default() {
        let own = |argv: &[&str]| {
            argv.iter()
                .map(|arg| (*arg).to_string())
                .collect::<Vec<_>>()
        };
        let runner = |argv: &[&str]| Config {
            runner: Some(own(argv)),
            ..Config::of(["test"])
        };
        let tap = ["bin/test-rust", "--tap"];
        let lcov = ["bin/coverage", "--lcov", "{lcov}"];
        let coverage = Config::of(["coverage"]).with_coverage(lcov);
        let cases = [
            ("no config", None, chock_and(&[])),
            ("no runner", Some(Config::of(["test"])), chock_and(&[])),
            (
                "its own runner",
                Some(runner(&tap)),
                [own(&tap), default_coverage().argv],
            ),
            (
                "an empty runner",
                Some(runner(&[])),
                [Vec::new(), default_coverage().argv],
            ),
            (
                "its own coverage",
                Some(coverage),
                [default_runner().argv, own(&lcov)],
            ),
        ];
        for (case, config, both) in cases {
            assert_eq!(argvs(config.as_ref()), both, "{case}");
        }
        assert_eq!(runner_for(None), default_runner());
    }

    #[test]
    fn a_target_and_profile_reach_the_runner_in_its_own_spelling_and_default_coverage_refuses() {
        let config = Config::targeting(["test", "coverage"], "wasm32-wasip1", "dist");
        let [runner, _] = chock_and(&["--target", "wasm32-wasip1", "--cargo-profile", "dist"]);
        assert_eq!(runner_for(Some(&config)).argv, runner);
        let refused = coverage_for(Some(&config));
        let why = refused
            .report
            .get()
            .and_then(|report| report.as_ref().err());
        assert_eq!(
            why.map(String::as_str),
            Some(
                "the default coverage command cannot be told the configured target or profile; \
                 name the command that writes the report in `coverage`"
            )
        );
        let named = config.with_coverage(["bin/coverage-rust", "{lcov}"]);
        assert!(coverage_for(Some(&named)).report.get().is_none());
    }

    #[test]
    fn default_compiler_commands_receive_features_without_rewriting_custom_commands() {
        let config = Config {
            no_default_features: Some(true),
            ..Config::featuring(["test", "coverage"], &["testkit"])
        };
        let flags = ["--no-default-features", "--features", "testkit"];
        assert_eq!(argvs(Some(&config)), chock_and(&flags));
        let custom = config.own_commands();
        let own = [vec!["bin/test-rust"], vec!["bin/coverage-rust", "{lcov}"]];
        assert_eq!(argvs(Some(&custom)), own);
        let none = Config {
            coverage: Some(Vec::new()),
            ..custom
        };
        assert_eq!(coverage_for(Some(&none)).argv, Vec::<String>::new());
    }

    /// A wrapper goes before chock's own commands and before a project's own.
    #[test]
    fn a_test_wrapper_runs_the_suite_and_the_coverage_command() {
        let wrapper = ["scripts/with-db".to_string(), "--".to_string()];
        let configured = Config {
            test_wrapper: Some(wrapper.to_vec()),
            ..Config::of(["test"])
        };
        let after = |argv: Vec<String>| [wrapper.to_vec(), argv].concat();
        assert_eq!(argvs(Some(&configured)), chock_and(&[]).map(after));
        let own = argvs(Some(&configured.clone().own_commands()));
        let suite = vec!["scripts/with-db", "--", "bin/test-rust"];
        assert_eq!(
            own,
            [
                suite,
                vec!["scripts/with-db", "--", "bin/coverage-rust", LCOV]
            ]
        );
        let ctx = Ctx::from_config(Some(&configured));
        assert_eq!(
            ctx.wrapped("cargo", &["mutest", "run"]),
            ("scripts/with-db", vec!["--", "cargo", "mutest", "run"])
        );
        let plain = Ctx::from_config(None);
        assert_eq!(
            plain.wrapped("cargo", &["mutest"]),
            ("cargo", vec!["mutest"])
        );
    }

    #[test]
    fn mutest_reads_its_flags_and_its_exhaustive_run_from_the_config() {
        let config = Config {
            mutest_args: Some(vec!["--timings".to_string()]),
            mutest_exhaustive: Some(true),
            ..Config::of(["mutest"])
        };
        let ctx = Ctx::from_config(Some(&config));
        assert_eq!(
            (ctx.mutest_args, ctx.exhaustive),
            (vec!["--timings".to_string()], true)
        );
        let off = Config {
            mutest_exhaustive: Some(false),
            ..config
        };
        assert!(!Ctx::from_config(Some(&off)).exhaustive);
        assert!(!Ctx::from_config(None).exhaustive);
    }
}
