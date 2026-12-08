//! The test suite under miri, an interpreter that detects undefined behaviour. Most of this file
//! separates a setup failure from a finding and names the setting to change.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::exec;
use crate::project::workspace::Metadata;
use crate::run::report::Finding;
use crate::run::verdicts::Reads;
use crate::run::{Ctx, Gate, Group, Kind, Outcome};

mod groups;

/// Runs the suite under Miri, which detects undefined behaviour.
pub const GATE: Gate = Gate::new(
    "miri",
    Group::OptIn,
    Kind::Binary(checked),
    "the suite runs clean under an interpreter that detects undefined behaviour",
)
// Asked through the nightly that holds it, so a new nightly is a new key.
.reading(Reads::tree_and(&["cargo +nightly miri", "cargo-nextest"]).and_tests())
.building();

/// One part of the work, from `--miri-partition=K/N` or `--mutest-partition=K/N`, so CI can run the
/// parts at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Part {
    /// Which part this is, K, from 1.
    pub index: u32,
    /// How many parts the suite is split into, N.
    pub of: u32,
}

impl Part {
    /// `K/N` with K from 1 to N, the form of nextest's `count:` partition, given to `flag`.
    /// # Errors
    /// Text that is not K/N with K from 1 to N.
    pub fn parse(flag: &str, text: &str) -> Result<Self, String> {
        let wrong = || format!("`{flag}` takes K/N with K from 1 to N, not `{text}`");
        let (index, of) = text.split_once('/').ok_or_else(wrong)?;
        let index: u32 = index.parse().map_err(|_| wrong())?;
        let of: u32 = of.parse().map_err(|_| wrong())?;
        let part = (1..=of).contains(&index).then_some(Self { index, of });
        part.ok_or_else(wrong)
    }
}

fn checked(ctx: &Ctx) -> Result<Outcome, String> {
    let prepared = asked(ctx).and_then(|asked| limited(ctx, &asked).map(|made| (asked, made)));
    let ready = prepared.and_then(|made| timed(ctx).map(|cut| (made, cut)));
    let run = runner(ctx);
    ready.and_then(|((asked, (_limit, args)), cut)| suite(ctx, &asked, &args, &run, cut.as_ref()))
}

/// This run's part and the time the record holds for each test of the system it interprets.
fn timed(ctx: &Ctx) -> Result<Option<groups::Cut>, String> {
    let system = crate::run::parts::system(ctx.build_flag("--target"));
    let times = || crate::run::parts::recorded(&ctx.root, GATE.name, system);
    ctx.miri_part
        .map(|part| times().map(|held| (part, held)))
        .transpose()
}

/// How the suite runs one cargo command under miri, on the nightly the project pins.
fn runner(ctx: &Ctx) -> impl Fn(&[String], Duration) -> exec::Ran + Sync + '_ {
    let members = named_members(ctx);
    let nightly = crate::gates::cargo::toolchain::nightly(&ctx.root);
    move |argv: &[String], idle| interpret(ctx, &argued(argv, &nightly, members.as_ref()), idle)
}

/// `argv` on the nightly the project pins, taking only the features of the members it named.
fn argued(argv: &[String], nightly: &str, members: Option<&Metadata>) -> Vec<String> {
    let argv: Vec<String> = argv.iter().map(|word| on(word, nightly)).collect();
    super::suite::for_named(&argv, members)
}

/// The workspace's metadata where the project named the packages miri runs, which take only the
/// features they can; `None` where it named none.
fn named_members(ctx: &Ctx) -> Option<Metadata> {
    let packages = ctx.miri.packages.as_ref();
    let named = packages.is_some_and(|named| !named.is_empty());
    let text = named.then(|| crate::project::metadata(&ctx.root).ok());
    text.flatten()
        .and_then(|text| serde_json::from_str(&text).ok())
}

/// The word, with `+nightly` as the nightly the project pins where it pins one.
fn on(word: &str, nightly: &str) -> String {
    if word == "+nightly" { nightly } else { word }.to_string()
}

/// One cargo command under miri, stopped after its longest wait for progress: its output, or why
/// it stopped.
type Interpret<'a> = dyn Fn(&[String], Duration) -> exec::Ran + Sync + 'a;

/// Runs one command under miri; opt-in, since interpreting costs tens of times a normal run.
fn interpret(ctx: &Ctx, args: &[String], idle: Duration) -> exec::Ran {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let flags = miriflags(&ctx.miri);
    let env = [("MIRIFLAGS", flags.as_str())];
    let pace: Option<exec::Pace> = Some((moving, idle));
    exec::run_full("cargo", &words, &ctx.root, exec::ALL, &env, &mut (), pace)
}

/// The suite in groups, one interpreter each, as many at once as the lane's cores. nextest runs a
/// failed group again and names each test. With no list to group, one nextest run.
#[expect(
    clippy::print_stderr,
    reason = "the timing line goes to stderr while the run goes on"
)]
fn suite(
    ctx: &Ctx,
    asked: &[String],
    args: &[String],
    run: &Interpret<'_>,
    cut: Option<&groups::Cut>,
) -> Result<Outcome, String> {
    let started = std::time::Instant::now();
    let listed = run(&groups::listing(args), exec::deadline())
        .ok()
        .filter(exec::Output::success);
    let Some((listed, grouped)) =
        listed.and_then(|out| groups::grouped(&out.stdout).map(|grouped| (out, grouped)))
    else {
        return judge(
            &ctx.root,
            &run(args, exec::deadline()).map_err(|failed| advice(&failed))?,
        );
    };
    let grouped = groups::parted(grouped, cut);
    let recorded = crate::run::recorded_tests(&ctx.root, GATE.name);
    let (lanes, built) = (
        groups::slowest_first(&grouped, &recorded),
        started.elapsed(),
    );
    let at_once = exec::budget::interpreters();
    // A group waits the whole deadline for its next test: one slow on this machine still ends.
    let ended = crate::run::workers::on_workers(&grouped, &lanes, at_once, &|group| {
        groups::ended(
            group,
            &run(&groups::command(group, asked), exec::deadline()),
        )
    });
    // nextest would meet the same refusal, so the suite ends here rather than paying for it twice.
    let ran = grouped.len();
    let (failed, stopped) = groups::left(grouped, &ended)?;
    let mut tests_ms = std::collections::BTreeMap::new();
    tests_ms.extend(ended.into_iter().flatten().filter_map(Result::ok).flatten());
    // Where the time went, so a slow run shows whether the build, the cores or the tests cost it.
    eprintln!(
        "chock: miri built and listed in {} s, then ran {} groups, {at_once} at once, through {} s \
         of tests",
        built.as_secs(),
        ran,
        tests_ms.values().sum::<u64>() / 1000
    );
    let outcome = if failed.is_empty() {
        super::verdict(&listed, &ctx.root)
    } else {
        judge(
            &ctx.root,
            &run(&groups::rerun(args, &failed), exec::deadline())
                .map_err(|failed| advice(&failed))?,
        )?
    };
    Ok(Outcome {
        tests_ms,
        ..with_stopped(outcome, &stopped)
    })
}

/// The outcome with each test chock stopped a group in. One that nextest named too is not twice.
fn with_stopped(mut outcome: Outcome, stopped: &[String]) -> Outcome {
    let named = |test: &&String| {
        outcome
            .findings
            .iter()
            .all(|found| found.item.as_ref() != Some(*test))
    };
    let fresh: Vec<Finding> = stopped
        .iter()
        .filter(named)
        .map(|test| Finding::at("", STOPPED).item(test))
        .collect();
    outcome.passed &= stopped.is_empty();
    outcome.findings.extend(fresh);
    outcome
}

/// nextest's verdict, or why miri never tested the code.
fn judge(root: &Path, out: &exec::Output) -> Result<Outcome, String> {
    if let Some(why) = never_ran(&out.stderr) {
        return Err(stopped_in(why, out));
    }
    Ok(judged(out, root))
}

/// Why miri never ran, with the tests nextest names as running when it stopped.
fn stopped_in(why: String, out: &exec::Output) -> String {
    let tests = super::suite::failing_tests(out);
    let named: Vec<String> = tests.iter().map(|test| format!("`{test}`")).collect();
    match named.as_slice() {
        [] => why,
        _ => format!("{why} It stopped in {}.", named.join(", ")),
    }
}

/// Progress under miri: any line but nextest's note that a test still runs, which a hung test
/// repeats each minute. So the per-test limit decides, not how many tests the run holds.
fn moving(line: &str) -> bool {
    let line = exec::strip_colour(line);
    let said = line.trim_start();
    !said.is_empty() && !said.starts_with("SLOW")
}

/// The seconds between two of nextest's notes that a test still runs.
const PERIOD_SECS: u64 = 60;

/// One test's limit under nextest, the tool's deadline less one period, so nextest names the test
/// before chock ends the run. A project's own `default-miri` setting still wins over this one.
fn per_test(deadline: Duration) -> String {
    let periods = (deadline.as_secs() / PERIOD_SECS).saturating_sub(1).max(1);
    format!(
        "[profile.default-miri]\nslow-timeout = {{ period = \"{PERIOD_SECS}s\", terminate-after = \
         {periods} }}\n"
    )
}

/// The per-test limit, in a file of this run's own, removed when the run ends.
struct Limit(PathBuf);

impl Drop for Limit {
    #[expect(
        clippy::print_stderr,
        reason = "a drop has no caller to hand the error to"
    )]
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_file(&self.0) {
            let path = self.0.display();
            eprintln!("chock: cannot remove miri's per-test limit {path}: {error}");
        }
    }
}

/// The arguments, with the limit written where nextest reads a tool's own settings.
fn limited(ctx: &Ctx, asked: &[String]) -> Result<(Limit, Vec<String>), String> {
    let failed = |error: std::io::Error| format!("cannot write miri's per-test limit: {error}");
    let path = crate::project::document::scratch_path(&ctx.root, "miri-limit", ".toml");
    let path = path.map_err(failed)?;
    // A new file only, so a path already there, or a link planted there, is never written through.
    let mut file = std::fs::File::create_new(&path).map_err(failed)?;
    let limit = Limit(path);
    file.write_all(per_test(exec::deadline()).as_bytes())
        .map_err(failed)?;
    let mut args = invocation(&ctx.miri, asked);
    args.extend(
        ctx.miri_part
            .map(|part| format!("--partition=count:{}/{}", part.index, part.of)),
    );
    args.push(format!("--tool-config-file=chock:{}", limit.0.display()));
    Ok((limit, args))
}

/// The suite's verdict, naming each failed test: a failed assertion prints no span chock reads.
fn judged(out: &exec::Output, root: &Path) -> Outcome {
    let stopped = super::suite::timed_out_tests(out);
    let mut outcome = super::verdict(out, root);
    outcome
        .findings
        .extend(super::suite::failing_tests(out).iter().map(|test| {
            let why = if stopped.contains(test) {
                STOPPED
            } else {
                FAILED
            };
            Finding::at("", why).item(test)
        }));
    outcome
}

const FAILED: &str = "failed under miri; `cargo +nightly miri nextest run` with this test's name \
                      prints why";

const STOPPED: &str = "ran past its limit under miri, so it was stopped: the limit is \
                       CHOCK_TIMEOUT, or under nextest the one in the project's \
                       `[profile.default-miri]`; raise it where the test is only slow, or give \
                       the test a smaller input when `cfg(miri)` holds";

/// The feature and build flags to pass on; a cargo profile is refused, since miri cannot take one.
fn asked(ctx: &Ctx) -> Result<Vec<String>, String> {
    if ctx.build_flag("--profile").is_some() {
        return Err("miri interprets its own build and cannot be told a cargo profile".to_string());
    }
    Ok(ctx.cargo_flags())
}

/// `--no-fail-fast`, so the run lists every test the interpreter rejects and not only the first.
/// `--tests` builds only the targets that hold tests: miri cannot build an example `cdylib`.
fn invocation(scope: &crate::project::config::Scope, features: &[String]) -> Vec<String> {
    let mut args = [
        "+nightly",
        "miri",
        "nextest",
        "run",
        "--no-tests=fail",
        "--no-fail-fast",
        "--tests",
    ]
    .map(String::from)
    .to_vec();
    args.extend(scoped(scope));
    args.extend_from_slice(features);
    args
}

/// The remedy for a failed run: a per-test limit or longer deadline if it hung, else install miri.
fn advice(failed: &exec::ExecError) -> String {
    if failed.hung() {
        format!(
            "{failed}; no test finished in that time, so a build stalled or a test hangs with no \
             `terminate-after` in the project's `[profile.default-miri]`: set one there, or \
             raise {}",
            exec::TIMEOUT
        )
    } else {
        format!("{failed} — this gate needs miri: `rustup +nightly component add miri`")
    }
}

/// The package arguments: named packages win over exclusions; with neither, the whole workspace.
fn scoped(scope: &crate::project::config::Scope) -> Vec<String> {
    let named = scope.packages.as_deref().unwrap_or_default();
    let args: Vec<&str> = if named.is_empty() {
        let left_out = scope.exclude.as_deref().unwrap_or_default().iter();
        let left_out = left_out.flat_map(|package| ["--exclude", package.as_str()]);
        std::iter::once("--workspace").chain(left_out).collect()
    } else {
        (named.iter())
            .flat_map(|package| ["-p", package.as_str()])
            .collect()
    };
    args.into_iter().map(str::to_string).collect()
}

/// The reason for a nightly with no Miri, or no nightly at all; `fixes::repair` reads it back.
pub const ABSENT: &str = "Miri is not installed on the `nightly` toolchain";

/// Whether cargo says it has no Miri to start: the component is missing, or the whole toolchain.
fn absent(stderr: &str) -> bool {
    stderr.contains("'cargo-miri' is not installed") || crate::gates::fixes::no_nightly(stderr)
}

/// Why miri never tested the code, if it did not: it is not installed, it crashed, it cannot build
/// a target, or it hit an operation it cannot emulate.
fn never_ran(stderr: &str) -> Option<String> {
    if absent(stderr) {
        return Some(ABSENT.to_string());
    }
    crashed(stderr)
        .or_else(|| unbuildable(stderr))
        .or_else(|| unemulated(stderr))
}

/// What follows `marker` on the first line of `stderr` that holds it.
fn after<'a>(stderr: &'a str, marker: &str) -> Option<&'a str> {
    (stderr.lines()).find_map(|line| line.split_once(marker).map(|(_, rest)| rest.trim()))
}

/// A crash of the interpreter itself, which says nothing of the code it ran.
fn crashed(stderr: &str) -> Option<String> {
    let what = after(stderr, "internal compiler error: ").or_else(|| {
        (stderr.contains("the compiler unexpectedly panicked"))
            .then(|| after(stderr, "panicked at ").unwrap_or("the interpreter panicked"))
    })?;
    Some(format!(
        "miri crashed, so it stopped before finishing: {what}. The fault is in the nightly \
         toolchain, not in the code: run the gate on a nightly of another day."
    ))
}

/// A target miri cannot build, such as a `cdylib`, which stops the run before any test.
fn unbuildable(stderr: &str) -> Option<String> {
    let line = (stderr.lines()).find(|line| line.contains("does not support these crate types"))?;
    let what = line
        .split_once("error: ")
        .map_or(line, |(_, said)| said)
        .trim();
    Some(format!(
        "miri cannot build a target of the suite, so it never ran: {what}. {}",
        instead(what)
    ))
}

/// An operation miri cannot emulate, such as starting a process.
fn unemulated(stderr: &str) -> Option<String> {
    let what = after(stderr, "unsupported operation: ")?;
    Some(format!(
        "miri cannot emulate something the suite does, so it stopped before finishing: {what}. \
         {}",
        instead(what)
    ))
}

/// The setting to change: the flags when the refusal names one, else the packages miri runs over.
fn instead(what: &str) -> String {
    match flag_named(what) {
        Some(flag) => format!(
            "{flag} is what refused, and the flags are the project's to set in .chock/config.json: \
             `\"miri\": {{\"flags\": [\"-Zmiri-disable-isolation\", \"-Zmiri-tree-borrows\"]}}`."
        ),
        None => "Name the crates it can run over in .chock/config.json: \
                 `\"miri\": {\"packages\": [\"a\", \"b\"]}`, or `\"exclude\"` the ones it cannot. \
                 For one test, write `#[cfg_attr(miri, ignore)]` above it."
            .to_string(),
    }
}

/// The `-Zmiri-` flag a refusal quotes, in backticks or bare; any other switch is ignored.
fn flag_named(what: &str) -> Option<&str> {
    let rest = what.find("-Zmiri-").and_then(|at| what.get(at..))?;
    rest.split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
        .next()
}

/// Default flags. Isolation is off so a suite may read files and the clock; strict provenance is
/// the rule being checked.
const MIRIFLAGS: &str = "-Zmiri-disable-isolation -Zmiri-strict-provenance";

/// The project's flags, replacing the defaults so a project can drop one; an empty list gets the
/// defaults.
fn miriflags(scope: &crate::project::config::Scope) -> String {
    match scope.flags.as_deref().unwrap_or_default() {
        [] => MIRIFLAGS.to_string(),
        flags => flags.join(" "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gates::testing::said;

    /// The suite's runner starts cargo with the words it is given, beside miri's flags.
    #[test]
    #[cfg_attr(any(miri, mutest), ignore = "Miri and CI mutest cannot start cargo")]
    fn the_runner_starts_cargo_with_the_words_it_is_given() {
        let ctx = Ctx::at(Path::new(env!("CARGO_MANIFEST_DIR")));
        let said = runner(&ctx)(&["--version".to_string()], Duration::from_secs(60)).unwrap();
        assert!(said.stdout.starts_with("cargo "), "{}", said.stdout);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn a_target_reaches_the_interpreter_and_a_profile_is_refused() {
        let mut ctx = Ctx::at(Path::new("/w")).building(&["--target", "x86_64-unknown-linux-gnu"]);
        assert_eq!(
            asked(&ctx).unwrap(),
            ["--all-features", "--target", "x86_64-unknown-linux-gnu"]
        );
        ctx.build.extend(["--profile", "dist"].map(String::from));
        ctx.miri.packages = Some(vec!["fixture".to_string()]);
        assert_eq!(
            asked(&ctx).unwrap_err(),
            "miri interprets its own build and cannot be told a cargo profile"
        );
        assert_eq!(
            checked(&ctx).unwrap_err(),
            "miri interprets its own build and cannot be told a cargo profile",
            "refused before the interpreter starts"
        );
    }

    /// Only a project that names its packages has the workspace read for their features.
    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn only_named_packages_have_the_workspace_read() {
        let dir = crate::gates::testing::one_crate("miri-members", "");
        let mut ctx = Ctx::at(&dir);
        let fixture = Some(vec!["fixture".to_string()]);
        for (packages, read) in [(None, false), (Some(Vec::new()), false), (fixture, true)] {
            ctx.miri.packages = packages.clone();
            assert_eq!(named_members(&ctx).is_some(), read, "{packages:?}");
        }
    }

    #[test]
    fn the_nightly_word_becomes_the_pinned_nightly_and_no_other_word_changes() {
        let night = "+nightly-2026-11-17";
        let argv = ["+nightly".to_string(), "miri".to_string()];
        assert_eq!(argued(&argv, night, None), [night, "miri"]);
    }

    #[test]
    fn the_interpreter_receives_scope_and_feature_flags_together() {
        let scope = crate::project::config::Scope {
            packages: Some(vec!["fixture".to_string()]),
            ..crate::project::config::Scope::default()
        };
        let flags = ["--no-default-features", "--features", "testkit"].map(String::from);
        assert_eq!(
            invocation(&scope, &flags).join(" "),
            "+nightly miri nextest run --no-tests=fail --no-fail-fast --tests -p fixture \
             --no-default-features --features testkit"
        );
    }

    #[test]
    fn a_test_that_ends_or_a_crate_that_builds_is_progress_and_a_slow_note_is_not() {
        assert!(moving(
            "        PASS [   2.104s] (3/9) chock vcs::tests::reads"
        ));
        assert!(moving("   Compiling chock v0.2.0"));
        assert!(moving(
            "     TIMEOUT [ 300.004s] (2/2) chock vcs::tests::slow"
        ));
        assert!(!moving("        SLOW [> 60.000s] chock vcs::tests::slow"));
        assert!(!moving(
            "\u{1b}[33m        SLOW\u{1b}[0m [>120.000s] chock vcs::tests::slow"
        ));
        assert!(!moving("   "));
        assert!(!moving(""));
    }

    #[test]
    fn a_deadline_reached_is_told_apart_from_a_component_that_is_not_installed() {
        let said = advice(&stopped(exec::Stage::Hung, "it waited"));
        assert!(
            said.starts_with("gave up waiting for cargo: it waited; "),
            "{said}"
        );
        assert!(said.contains("terminate-after"), "{said}");
        assert!(said.contains(exec::TIMEOUT), "{said}");
        assert!(!said.contains("component add"), "{said}");

        let said = advice(&stopped(exec::Stage::Spawn, "no such file"));
        assert!(
            said.starts_with("could not start cargo: no such file "),
            "{said}"
        );
        assert!(said.contains("component add miri"), "{said}");
        assert!(!said.contains(exec::TIMEOUT), "{said}");
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn the_per_test_limit_is_a_file_of_the_runs_own_and_goes_when_the_run_ends() {
        let root = crate::testdir::make("miri-limit");
        let (limit, args) = limited(&Ctx::at(&root), &["--all-features".to_string()]).unwrap();
        let named = args.last().unwrap();
        let path = named.strip_prefix("--tool-config-file=chock:").unwrap();
        assert_eq!(Path::new(path), limit.0);
        assert!(limit.0.starts_with(root.join("target/test-scratch")));
        let wrote = std::fs::read_to_string(&limit.0).unwrap();
        assert_eq!(wrote, per_test(exec::deadline()));
        assert!(args.contains(&"--all-features".to_string()));
        let kept = limit.0.clone();
        drop(limit);
        assert!(!kept.exists(), "removed when the run ends");
        drop(Limit(kept.clone()));
        assert!(!kept.exists(), "a file already gone is only reported");
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_part_of_the_suite_goes_to_nextest_as_its_partition() {
        let root = crate::testdir::make("miri-part");
        let mut ctx = Ctx::at(&root);
        let (_whole_limit, whole) = limited(&ctx, &[]).unwrap();
        assert!(
            !whole.iter().any(|arg| arg.starts_with("--partition")),
            "{whole:?}"
        );
        ctx.miri_part = Some(Part { index: 2, of: 12 });
        let (_part_limit, part) = limited(&ctx, &[]).unwrap();
        assert!(
            part.contains(&"--partition=count:2/12".to_string()),
            "{part:?}"
        );
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_limit_that_cannot_be_written_stops_the_gate_before_the_interpreter() {
        let root = crate::testdir::tree("miri-limit-blocked", &[("target", "a file")]);
        let said = limited(&Ctx::at(&root), &[]).err().unwrap();
        assert!(
            said.starts_with("cannot write miri's per-test limit: "),
            "{said}"
        );
        let said = limited(&Ctx::at(Path::new("w")), &[]).err().unwrap();
        assert!(said.ends_with("is not under a project root"), "{said}");
    }

    /// Five minutes stopped a test on a slow CI machine that a faster machine ended in 90 s.
    #[test]
    fn one_test_has_the_deadline_less_one_period_so_nextest_names_it_before_the_run_ends() {
        let after = |secs: u64| {
            let wrote = per_test(Duration::from_secs(secs));
            let (head, periods) = wrote.split_once(", terminate-after = ").unwrap();
            assert_eq!(
                head,
                "[profile.default-miri]\nslow-timeout = { period = \"60s\""
            );
            periods.strip_suffix(" }\n").unwrap().to_string()
        };
        assert_eq!(after(exec::TIMEOUT_SECS), "29");
        assert_eq!(after(600), "9");
        assert_eq!(after(179), "1");
        assert_eq!(after(60), "1", "never no limit");
        assert_eq!(after(0), "1");
    }

    #[test]
    fn a_test_the_limit_stopped_or_that_failed_is_named_though_it_printed_no_span() {
        assert!(STOPPED.contains(exec::TIMEOUT), "{STOPPED}");
        // The second is as CI printed a failed assertion, so the gate is not unable to run.
        for (stderr, want) in [
            (
                "     TIMEOUT [1740.004s] (2/2) chock vcs::tests::slow\n",
                format!("chock vcs::tests::slow: {STOPPED}"),
            ),
            (
                "        FAIL [  14.322s] (117/299) chock watch::tests::reused\nerror: test run failed\n",
                format!("chock watch::tests::reused: {FAILED}"),
            ),
        ] {
            let outcome = judged(&exec::Output::of(Some(100), "", stderr), Path::new("/w"));
            assert!(!outcome.passed, "{stderr}");
            assert_eq!(Finding::rendered(&outcome.findings), [want], "{stderr}");
        }
    }

    /// cargo as chock failed to run it at `stage`, with what the failure quotes.
    pub(super) fn stopped(stage: exec::Stage, reason: &str) -> exec::ExecError {
        exec::ExecError {
            program: "cargo".to_string(),
            stage,
            reason: reason.to_string(),
            printed: None,
        }
    }

    /// What chock quotes of a group it stopped while the group ran test `b`.
    const IN_B: &str = "no progress for 1800s; cleanup requested\nstdout (partial capture) \
                        (bounded output):\ntest a ... ok <0.100s>\ntest b ... ";

    const LISTED: &str = r#"{"rust-suites": {"chock": {"package-name": "chock",
        "binary-name": "chock", "kind": "lib", "testcases": {
        "a": {"ignored": false, "filter-match": {"status": "matches"}},
        "b": {"ignored": false, "filter-match": {"status": "matches"}}}}}}"#;

    /// `suite` against canned answers: the list, each group (`None` stops it), then nextest's run.
    fn suite_with(
        list: &exec::Output,
        group: Option<&exec::Output>,
        nextest: &exec::Output,
    ) -> (Result<Outcome, String>, Vec<Vec<String>>) {
        let group = group.ok_or(stopped(exec::Stage::Hung, "stopped"));
        suite_as(list, &group, &Ok(nextest))
    }

    /// `suite_with`, where a group or nextest's run may also end as a run chock could not finish.
    fn suite_as(
        list: &exec::Output,
        group: &Result<&exec::Output, exec::ExecError>,
        nextest: &Result<&exec::Output, exec::ExecError>,
    ) -> (Result<Outcome, String>, Vec<Vec<String>>) {
        let asked = std::sync::Mutex::new(Vec::new());
        let run = |argv: &[String], idle: Duration| {
            asked.lock().unwrap().push(argv.to_vec());
            assert_eq!(idle, exec::deadline(), "a group waits as long as nextest");
            let word = |at: usize| argv.get(at).map_or("", String::as_str);
            match (word(2), word(3)) {
                ("nextest", "list") => Ok(list.clone()),
                ("test", _) => group.clone().cloned(),
                _ => nextest.clone().cloned(),
            }
        };
        let args = invocation(&crate::project::config::Scope::default(), &[]);
        let ctx = Ctx::at(Path::new("/w"));
        let outcome = suite(&ctx, &[], &args, &run, None);
        (outcome, asked.into_inner().unwrap())
    }

    /// A part takes the times of the system its target names; a whole run takes none.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_part_takes_the_times_of_the_system_its_target_names() {
        let times = r#"{"miri": {"windows": {"chock t": 5}}}"#;
        let root = crate::testdir::tree("miri-timed", &[(crate::run::parts::FILE, times)]);
        let mut ctx = Ctx::at(&root).building(&["--target", "x86_64-pc-windows-msvc"]);
        assert_eq!(timed(&ctx), Ok(None));
        ctx.miri_part = Some(Part { index: 1, of: 2 });
        let held = [("chock t".to_string(), 5)].into();
        assert_eq!(timed(&ctx), Ok(Some((Part { index: 1, of: 2 }, held))));
    }

    /// The findings of a suite that ended and failed, each rendered.
    fn failed(outcome: Result<Outcome, String>) -> Vec<String> {
        let outcome = outcome.unwrap();
        assert!(!outcome.passed, "{:?}", outcome.findings);
        Finding::rendered(&outcome.findings)
    }

    fn verbs(asked: &[Vec<String>]) -> Vec<&str> {
        let fourth = asked.iter().map(|argv| argv.get(3).unwrap());
        fourth.map(String::as_str).collect()
    }

    /// The last two words of the command at `index`.
    fn tail(asked: &[Vec<String>], index: usize) -> &[String] {
        asked.get(index).unwrap().rchunks(2).next().unwrap()
    }

    /// The filter of a nextest run over both tests.
    const BOTH: &str = "(binary_id(=chock) & (test(=a) | test(=b)))";

    /// nextest ran once more, after the list and the group, over the tests `filter` names.
    fn reran(asked: &[Vec<String>], filter: &str) {
        assert_eq!(verbs(asked), ["list", "-p", "run"]);
        assert_eq!(tail(asked, 2), ["-E", filter]);
    }

    /// Groups that pass are the whole run, and a group miri cannot emulate ends the suite; in
    /// both, one group holds both tests and nextest never starts.
    #[test]
    fn groups_that_pass_are_the_whole_run_and_nextest_never_starts() {
        let refused = "can't call foreign function `posix_spawn`";
        let stopped = said(1, "", &format!("error: unsupported operation: {refused}\n"));
        for (group, ended) in [(said(0, "", ""), Ok(true)), (stopped, Err(true))] {
            let (outcome, asked) = suite_with(&said(0, LISTED, ""), Some(&group), &said(1, "", ""));
            let passed = outcome.map(|outcome| outcome.passed);
            assert_eq!(
                passed.map_err(|why| why.contains(refused)),
                ended,
                "{}",
                group.stderr
            );
            assert_eq!(verbs(&asked), ["list", "-p"], "one group for both tests");
            assert_eq!(tail(&asked, 1), ["a", "b"]);
        }
    }

    #[test]
    fn a_group_that_fails_or_stops_runs_again_under_nextest_which_names_the_test() {
        let fail = "        FAIL [  1.000s] (1/2) chock a\n";
        for group in [Some(said(1, "", "")), None] {
            let (outcome, asked) =
                suite_with(&said(0, LISTED, ""), group.as_ref(), &said(100, "", fail));
            assert_eq!(failed(outcome), [format!("chock a: {FAILED}")]);
            reran(&asked, BOTH);
        }
    }

    /// nextest ran a stopped group again and waited a second deadline for the same test; a group
    /// stopped in its only test leaves nextest nothing to run.
    #[test]
    fn a_group_chock_stopped_names_its_test_and_nextest_runs_only_the_rest() {
        let one = LISTED.replace("\"a\": {\"ignored\": false,", "\"a\": {\"ignored\": true,");
        let rest = "(binary_id(=chock) & (test(=a)))";
        for (listed, left) in [(LISTED, Some(rest)), (one.as_str(), None)] {
            let hung = stopped(exec::Stage::Hung, IN_B);
            let (outcome, asked) =
                suite_as(&said(0, listed, ""), &Err(hung), &Ok(&said(0, "", "")));
            // The rest passed, and one test never ended.
            assert_eq!(failed(outcome), [format!("chock b: {STOPPED}")], "{left:?}");
            match left {
                Some(filter) => reran(&asked, filter),
                None => assert_eq!(verbs(&asked), ["list", "-p"]),
            }
        }
    }

    /// nextest's run of a failed group that hangs, or that miri never ran, says why as a first run
    /// would.
    #[test]
    fn a_rerun_that_hangs_or_never_runs_says_why() {
        let crash = said(101, "", "error: internal compiler error: boom\n");
        let hung = stopped(exec::Stage::Hung, "stopped");
        for (rerun, why) in [(Err(hung), "terminate-after"), (Ok(&crash), "miri crashed")] {
            let (outcome, _) = suite_as(&said(0, LISTED, ""), &Ok(&said(1, "", "")), &rerun);
            let refused = outcome.unwrap_err();
            assert!(refused.contains(why), "{refused}");
        }
    }

    #[test]
    fn a_group_that_ended_some_other_way_runs_whole_under_nextest() {
        let lost = stopped(exec::Stage::Wait, IN_B);
        let (outcome, asked) = suite_as(&said(0, LISTED, ""), &Err(lost), &Ok(&said(0, "", "")));
        assert!(outcome.unwrap().passed, "nextest ran both, and both passed");
        reran(&asked, BOTH);
    }

    #[test]
    fn a_stopped_test_that_nextest_names_too_is_one_finding_with_nextests_verdict() {
        let mut outcome = Outcome::failed(vec![Finding::at("", FAILED).item("chock b")]);
        outcome = with_stopped(outcome, &["chock b".to_string(), "chock c".to_string()]);
        assert_eq!(
            Finding::rendered(&outcome.findings),
            [format!("chock b: {FAILED}"), format!("chock c: {STOPPED}")]
        );
        let passed = with_stopped(Outcome::passed(), &[]);
        assert!(passed.passed && passed.findings.is_empty());
    }

    #[test]
    fn a_list_that_fails_or_holds_no_group_leaves_the_one_nextest_run() {
        for list in [said(101, LISTED, ""), said(0, "{}", "")] {
            let (outcome, asked) = suite_with(&list, Some(&said(0, "", "")), &said(0, "", ""));
            assert!(outcome.unwrap().passed);
            assert_eq!(verbs(&asked), ["list", "run"]);
        }
        let absent = said(101, "", "error: 'cargo-miri' is not installed");
        let (outcome, _) = suite_with(&absent, Some(&said(0, "", "")), &absent);
        assert_eq!(outcome.unwrap_err(), ABSENT);
    }

    #[test]
    fn miri_runs_over_the_packages_a_project_named_and_the_workspace_when_it_named_none() {
        use crate::project::config::Scope;
        let scope = |packages: Option<Vec<&str>>, exclude: Option<Vec<&str>>| {
            let owned = |names: Vec<&str>| names.into_iter().map(String::from).collect();
            scoped(&Scope {
                packages: packages.map(owned),
                exclude: exclude.map(owned),
                ..Scope::default()
            })
        };
        assert_eq!(scoped(&Scope::default()), vec!["--workspace".to_string()]);
        let named = Some(vec!["outpost-core", "app-core"]);
        let both = ["-p", "outpost-core", "-p", "app-core"];
        assert_eq!(scope(named, None), both);
        let excluded = ["--workspace", "--exclude", "outpost-tabular"];
        assert_eq!(scope(None, Some(vec!["outpost-tabular"])), excluded);
        // Both named: the package list wins.
        assert_eq!(scope(Some(vec!["a"]), Some(vec!["b"])), ["-p", "a"]);
        // An empty list means nothing was named.
        assert_eq!(scope(Some(vec![]), None), ["--workspace"]);
    }

    #[test]
    fn the_reason_miri_stopped_names_the_setting_that_scopes_it() {
        let stderr =
            "error: unsupported operation: can't call foreign function `mi_malloc_aligned`\n";
        let why = never_ran(stderr).unwrap();
        assert!(why.contains("mi_malloc_aligned"), "{why}");
        assert!(why.contains(r#""miri": {"packages": ["a", "b"]}"#), "{why}");
        assert!(
            why.ends_with("write `#[cfg_attr(miri, ignore)]` above it."),
            "{why}"
        );
    }

    #[test]
    fn a_refusal_that_names_a_flag_says_to_set_the_flags_and_not_to_drop_the_crate() {
        let stderr = "error: unsupported operation: integer-to-pointer casts and \
                      `ptr::with_exposed_provenance` are not supported with \
                      `-Zmiri-strict-provenance`\n";
        let why = never_ran(stderr).unwrap();
        assert!(
            why.contains("-Zmiri-strict-provenance is what refused"),
            "{why}"
        );
        assert!(why.contains(r#""miri": {"flags": ["#), "{why}");
        assert!(!why.contains("packages"), "{why}");
    }

    #[test]
    fn the_flag_a_refusal_quotes_is_read_out_of_whatever_punctuation_surrounds_it() {
        assert_eq!(
            flag_named("not supported with `-Zmiri-tree-borrows`"),
            Some("-Zmiri-tree-borrows")
        );
        assert_eq!(
            flag_named("-Zmiri-ignore-leaks, which"),
            Some("-Zmiri-ignore-leaks")
        );
        assert_eq!(flag_named("can't call foreign function `getppid`"), None);
        // Only a `-Zmiri-` switch counts.
        assert_eq!(flag_named("unsupported with -Zsanitizer=address"), None);
    }

    #[test]
    fn the_flags_a_project_names_are_what_miri_runs_with_and_an_empty_list_is_chocks_own() {
        use crate::project::config::Scope;
        let flagged = |flags: &[&str]| {
            miriflags(&Scope {
                flags: Some(flags.iter().map(ToString::to_string).collect()),
                ..Scope::default()
            })
        };
        assert_eq!(miriflags(&Scope::default()), MIRIFLAGS);
        let named = ["-Zmiri-disable-isolation", "-Zmiri-tree-borrows"];
        assert_eq!(
            flagged(&named),
            "-Zmiri-disable-isolation -Zmiri-tree-borrows"
        );
        // An empty list is not a run with no flags.
        assert_eq!(flagged(&[]), MIRIFLAGS);
    }

    #[test]
    fn a_nightly_without_miri_and_a_machine_without_nightly_are_one_reason_with_one_repair() {
        let component = "error: 'cargo-miri' is not installed for the toolchain 'nightly'.\n";
        let toolchain = "error: toolchain 'nightly-x86_64-unknown-linux-gnu' is not installed\n";
        for said in [component, toolchain] {
            assert_eq!(never_ran(said).as_deref(), Some(ABSENT), "{said}");
        }
        assert_eq!(
            crate::gates::fixes::repair(ABSENT),
            Some(
                "run `chock init --global`: it installs each nightly toolchain a gate starts, and Miri"
            )
        );
    }

    #[test]
    fn undefined_behaviour_is_not_read_as_a_reason_miri_never_ran() {
        let said = "error: Undefined Behavior: attempting a read access\n";
        assert_eq!(never_ran(said), None);
        assert_eq!(never_ran(""), None);
    }

    #[test]
    fn a_target_miri_cannot_build_is_a_run_that_never_started_and_names_the_target() {
        let target = "cannot produce cdylib for `cd` as `t` does not support these crate types";
        let why = never_ran(&format!("   Compiling cd\nerror: {target}\n")).unwrap();
        let said = format!("miri cannot build a target of the suite, so it never ran: {target}. ");
        assert!(why.starts_with(&said), "{why}");
    }

    /// The span of a crash points into `std`; read as a finding, it is undefined behaviour to fix.
    #[test]
    fn a_crash_of_the_interpreter_is_a_gate_that_could_not_run_and_names_the_test_it_was_in() {
        let internal = "error: internal compiler error: /rustc/3e92/value.rs:179:32: Signed value \
                        does not fit in 32 bits\n    --> library/std/src/sys/fs/unix.rs:2114:9\n";
        let panicked = "thread 'rustc' panicked at src/tools/miri/src/shims/x.rs:9:5:\nboom\n\
                        note: the compiler unexpectedly panicked. this is a bug.\n";
        let crash = "miri crashed, so it stopped before finishing:";
        let fault = "The fault is in the nightly toolchain, not in the code: run the gate on a \
                     nightly of another day.";
        for (said, what) in [
            (
                internal,
                "/rustc/3e92/value.rs:179:32: Signed value does not fit in 32 bits",
            ),
            (panicked, "src/tools/miri/src/shims/x.rs:9:5:"),
        ] {
            assert_eq!(never_ran(said).unwrap(), format!("{crash} {what}. {fault}"));
        }
        let failed = format!("        FAIL [   1.0s] chock cli::tests::stats\n{internal}");
        let why = judge(Path::new("/r"), &said(101, "", &failed)).unwrap_err();
        assert!(
            why.ends_with("of another day. It stopped in `chock cli::tests::stats`."),
            "{why}"
        );
    }

    /// The span miri prints points into `std`; read as a finding, it would blame the wrong file.
    #[test]
    fn a_syscall_miri_cannot_emulate_is_a_gate_that_could_not_run() {
        let said = "error: unsupported operation: socketpair: type 0x5 is unsupported\n   --> \
                    library/std/src/sys/net/connection/socket/unix.rs:135:25\n";
        let why = never_ran(said).unwrap();
        assert!(
            why.starts_with(
                "miri cannot emulate something the suite does, so it stopped before finishing: \
                 socketpair: type 0x5 is unsupported."
            ),
            "{why}"
        );
    }

    #[test]
    fn the_gate_names_how_to_rerun_itself_and_stays_out_of_the_default_set() {
        assert!(crate::run::rerun(GATE.name).contains(GATE.name));
        assert_eq!(GATE.group, Group::OptIn);
    }
}
