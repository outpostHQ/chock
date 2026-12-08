//! The `mutest` gate. An eligible target that failed to build stops the run before any survivor is
//! compared; an ineligible one is only an advisory.

use std::path::{Path, PathBuf};

use crate::exec;
use crate::run::baseline::Series;
use crate::run::report::Finding;
use crate::run::{Ctx, Measurement};

use super::kills::Worktree;
use super::results::{Joined, Reads, Results};
use super::sandbox::Sandbox;
use super::scope;
use super::scripts;
use super::survivors::{self, Survivor};
use super::tool;
use crate::gates::tools::suite;

const CALL_GRAPH_DEPTH: &str = "3";
const TIMEOUT_LIMIT: u64 = 2;
/// What mutest prints when a test failed before any mutation, below a `test NAME ... fail` for each.
const STOPPED: &str = "not all tests passed, cannot continue";
/// How many of those tests a reason names.
const NAMED: usize = 5;
const SKIP: &str = " links no mutant crate, so no mutation can reach its tests";
const NOT_LINKED: &str = "not applicable to linked-crate mutation: no mutant crate is linked; \
                         this target was skipped, not mutation-covered. Ordinary integration tests remain required";

/// The whole crate, or on a local run only the Rust files the change touched.
pub(in crate::gates) fn measure(ctx: &Ctx) -> Result<Measurement, String> {
    measured(ctx, tool::usable)
}

/// `usable` is asked only where a run starts: the record is kept without the tool, and a run
/// needs one that takes chock's flags.
fn measured(ctx: &Ctx, usable: fn(&Path) -> Result<(), String>) -> Result<Measurement, String> {
    ctx.default_build("cargo mutest")?;
    let was = ctx.record(crate::gates::tools::MUTEST.name);
    let named = ctx.named_against(crate::gates::tools::MUTEST.name);
    match scope::of(ctx)? {
        Some(files) if files.is_empty() => Ok(scope::unchanged(was)),
        None => usable(&ctx.root).and_then(|()| whole(ctx, &named)),
        Some(files) => usable(&ctx.root).and_then(|()| scoped(ctx, &files, &was, &named)),
    }
}

/// Only `files`. Where their mutations alone pass the timeout limit, the whole crate instead: CI
/// holds the whole crate to that limit, so the local verdict is the one CI gives.
fn scoped(
    ctx: &Ctx,
    files: &[String],
    was: &Series,
    named: &Series,
) -> Result<Measurement, String> {
    mutated(
        ctx,
        Some(&scope::filter(files)),
        Reads::VerdictOnly,
        named,
        read_within,
    )
    .and_then(|only| scope::widened(only, was, files, || whole(ctx, named)))
}

/// The whole crate, less the files the project leaves unmutated.
fn whole(ctx: &Ctx, named: &Series) -> Result<Measurement, String> {
    let filter = scope::whole(ctx)?;
    let reads = if ctx.exhaustive {
        Reads::EachTest
    } else {
        Reads::VerdictOnly
    };
    mutated(ctx, filter.as_deref(), reads, named, read)
}

/// What a judge reads of a finished run: its output, its results, and the record.
type Finished<'a> = (&'a exec::Output, Survivors<'a>, &'a Series);

/// How a finished run's output and results are read.
type Judge<T> = fn(Finished<'_>) -> Result<T, String>;

/// Runs mutest over `filter`, and reads its results with `judge`.
fn mutated<T>(
    ctx: &Ctx,
    filter: Option<&str>,
    reads: Reads,
    was: &Series,
    judge: Judge<T>,
) -> Result<T, String> {
    let results = Results::create(&ctx.root)?.reading(reads, &ctx.mutest_args);
    let flag = results.flag();
    let argv = invocation(&ctx.features, &flag, filter, &added(ctx, &results));
    let before = suite::changes_and_new(ctx);
    let tree = Worktree::of(before.as_ref());
    let place = placed(ctx, &std::env::temp_dir())?;
    let (program, words) = ctx.wrapped("cargo", &argv);
    let measured = ran(ctx, (&place, program, words), &|output| {
        judge((output, &|| results.survivors(), was))
            .and_then(|measured| accounted(ctx, output, &results).map(|()| measured))
            .map_err(|error| results.with_stderr(output, &error))
    })
    .map_err(|error| {
        let copied = copied(&place, &ctx.root);
        format!(
            "{error}{}{}{copied}",
            results.unbuilt(&error),
            results.retained()
        )
    })?;
    recorded(ctx, results, before, tree).map(|()| measured)
}

/// What a judged run leaves: its results kept, the tree checked as unchanged, and its kills.
fn recorded(ctx: &Ctx, results: Results, before: Changes, tree: Worktree) -> Result<(), String> {
    let kills = results.kills();
    results.accept()?;
    left_alone(before, suite::changes_and_new(ctx))?;
    let commit = crate::project::vcs::head(&ctx.root, ctx.vcs);
    super::kills::write(&ctx.root, kills?, commit, tree)
}

/// Each changed or new file of the tree, and its time, where a repository lists them.
type Changes = Option<std::collections::BTreeMap<String, Option<u64>>>;

/// Most changed files a refusal names.
const LEFT_NAMED: usize = 10;

/// Refuses a run that left the tree changed: a test, mutated or not, wrote a file the repository
/// holds or added one it does not ignore, so the next run starts from another tree.
fn left_alone<V: PartialEq>(
    before: Option<std::collections::BTreeMap<String, V>>,
    after: Option<std::collections::BTreeMap<String, V>>,
) -> Result<(), String> {
    let (Some(before), Some(after)) = (before, after) else {
        return Ok(());
    };
    let changed = crate::project::differing(&before, &after);
    if changed.is_empty() {
        return Ok(());
    }
    let named: Vec<&str> = changed
        .iter()
        .take(LEFT_NAMED)
        .map(String::as_str)
        .collect();
    Err(format!(
        "the mutest run changed {} file(s) in the tree, so its result is not taken: {}; a test \
         must write under `target/`, and the tree must be restored before the next run",
        changed.len(),
        named.join(", ")
    ))
}

/// Where mutest runs, and what its environment gains there.
#[derive(Debug)]
struct Place {
    dir: PathBuf,
    env: Vec<(String, String)>,
}

/// A copy of the tree under `base` (the tree itself where no repository lists its files), after the
/// nextest profile's setup scripts ran in it, so a mutant reaches neither the tree nor its index.
fn placed(ctx: &Ctx, base: &Path) -> Result<Place, String> {
    let target =
        crate::project::workspace::Metadata::of(&ctx.root).map(|read| read.target_directory);
    let target = target.ok().filter(|dir| !dir.is_empty());
    let target = target.unwrap_or_else(|| ctx.root.join("target").display().to_string());
    let listed = crate::project::vcs::tracked;
    let files = crate::project::vcs::and_untracked(&ctx.root, ctx.vcs, listed).ok();
    let (dir, mut env) = match files {
        Some(files) => {
            let sandbox = Sandbox::level(&ctx.root, &files, base)?;
            let env = sandbox.environment(&target);
            (sandbox.root, env)
        }
        None => (ctx.root.clone(), Vec::new()),
    };
    let profile = std::env::var("NEXTEST_PROFILE").unwrap_or_else(|_| "default".to_string());
    let named = scripts::named(&dir, Path::new(&target), &profile)?;
    let file = crate::project::document::scratch_path(&ctx.root, "nextest-env", "")
        .map_err(|e| format!("cannot make a file for the setup scripts: {e}"))?;
    let exported = scripts::ran(&named, &dir, &env, &file)?;
    env.extend(exported);
    Ok(Place { dir, env })
}

/// What a failed run adds where it ran in a copy, which may lack a file the tree holds.
fn copied(place: &Place, root: &Path) -> String {
    if place.dir == root {
        return String::new();
    }
    format!(
        "; mutest ran in a copy of the tree at {}, which holds the files the repository tracks \
         or would add",
        place.dir.display()
    )
}

/// How a finished run's output is judged.
type Check<'a, T> = &'a dyn Fn(&exec::Output) -> Result<T, String>;

/// Where a command runs, then the command and its arguments.
type Call<'a> = (&'a Place, &'a str, Vec<&'a str>);

/// Runs a command at `place` with its progress watched, and judges its output with `check`.
#[cfg(target_os = "linux")]
fn ran<T>(ctx: &Ctx, (at, program, args): Call<'_>, check: Check<'_, T>) -> Result<T, String> {
    let mut watch = super::watch::Watch::create(&ctx.root)?;
    let more = watch
        .environment()?
        .map(|(name, value)| (name.to_string(), value));
    let output = paced(at.env.iter().cloned().chain(more), |env| {
        let pace: Option<exec::Pace> = Some((moving, exec::deadline()));
        exec::run_full(program, &args, &at.dir, exec::ALL, env, &mut watch, pace)
    })
    .map_err(|error| format!("{error}{}", watch.retained()))?;
    let measured = check(&output).map_err(|error| format!("{error}{}", watch.retained()))?;
    watch.accept()?;
    Ok(measured)
}

/// Runs a command at `place` under the deadline, and judges its output with `check`.
#[cfg(not(target_os = "linux"))]
fn ran<T>(_: &Ctx, (at, program, args): Call<'_>, check: Check<'_, T>) -> Result<T, String> {
    let pace: Option<exec::Pace> = Some((moving, exec::deadline()));
    let output = paced(at.env.iter().cloned(), |env| {
        exec::run_full(program, &args, &at.dir, exec::ALL, env, &mut (), pace)
    })
    .map_err(|error| error.to_string())?;
    check(&output)
}

/// What `run` gives with `more` and the lane's caps on test threads and on a driver's cargo jobs
/// as its environment.
fn paced<T>(
    more: impl IntoIterator<Item = (String, String)>,
    run: impl FnOnce(&[(&str, &str)]) -> T,
) -> T {
    let caps = [exec::budget::test_threads(), exec::budget::driver_jobs()];
    let caps = caps.map(|(name, value)| (name.to_string(), value));
    let pairs: Vec<_> = more.into_iter().chain(caps).collect();
    run(&exec::borrowed(&pairs))
}

/// Checks that every target cargo tests either wrote results or was named ineligible.
fn accounted(ctx: &Ctx, out: &exec::Output, results: &Results) -> Result<(), String> {
    let metadata = crate::project::metadata(&ctx.root)?;
    super::targets::all_written(
        &metadata,
        &results.targets()?,
        &suite::verdict_lines(out, skipped),
    )
}

// `--isolate all`: even a safe mutation can abort, e.g. a `Default::default` that calls itself.
// Mutants run in parallel, so survivors and each test's time come from `results`, not the text.
fn invocation<'a>(
    features: &'a [String],
    results: &'a str,
    filter: Option<&'a str>,
    more: &[&'a str],
) -> Vec<&'a str> {
    let mut argv = vec![
        "mutest",
        "run",
        "-Z",
        "write-json-eval-stream",
        "--call-graph-depth-limit",
        CALL_GRAPH_DEPTH,
        "--isolate",
        "all",
        "--parallel-mutants",
        results,
    ];
    #[cfg(target_os = "linux")]
    argv.push("--require-progress");
    argv.extend(more);
    argv.extend(filter);
    argv.extend(features.iter().map(String::as_str));
    argv
}

/// What chock adds after its own flags: `--exhaustive` where `results` reads each test's verdict,
/// then the project's own `mutest_args`.
fn added<'a>(ctx: &'a Ctx, results: &Results) -> Vec<&'a str> {
    let exhaustive = results.reads_each_test().then_some("--exhaustive");
    let own = ctx.mutest_args.iter().map(String::as_str);
    exhaustive.into_iter().chain(own).collect()
}

/// What a run's results name once joined, with their totals.
type Survivors<'a> = &'a dyn Fn() -> Result<Joined, String>;

/// What one run measured: its exit from its output, totals and survivors from what `results` read,
/// and where each telling survivor past the record `was` is.
pub(super) fn read((out, results, was): Finished<'_>) -> Result<Measurement, String> {
    let found = read_survivors(out, results)?;
    let mut findings = ineligible(out);
    let rerun = if confirmed(out) {
        Rerun::Confirmed
    } else {
        Rerun::Unconfirmed
    };
    findings.extend(timeouts(&found.timed_out, rerun));
    findings.extend(survivors::sites(&found.survivors, was));
    findings.extend(found.tests);
    Ok(Measurement::of(
        Series(survivors::telling(&found.survivors)),
        findings,
    ))
}

fn read_survivors(out: &exec::Output, results: Survivors<'_>) -> Result<Joined, String> {
    if out.truncated {
        return Err("mutest printed more than chock keeps; the survivors would be partial".into());
    }
    if let Some(reason) = failed_target(out) {
        return Err(reason);
    }
    let found = results();
    if found.as_ref().is_ok_and(|found| found.totals.is_none()) {
        return Err(unmeasured(out));
    }
    completed(out)?;
    survivor_counts(out, found?)
}

/// Every mutation the results name once joined. A finished run is still refused if more than
/// `TIMEOUT_LIMIT` percent of its mutations timed out.
fn survivor_counts(out: &exec::Output, found: Joined) -> Result<Joined, String> {
    let totals = found.totals.unwrap_or_default();
    if out.code == Some(2) && totals.undetected == 0 {
        return Err(
            "mutest's exit says it missed mutations but its totals count none; the result is incomplete"
                .to_string(),
        );
    }
    let gave_up = totals.timed_out;
    let attempted = totals.total;
    if untrusted(out, &totals) {
        return Err(format!(
            "mutest gave up on {gave_up} of {attempted} mutations, so the score is not \
             trustworthy; re-run on an idle machine"
        ));
    }
    Ok(found)
}

/// What mutest prints once it has re-run each timed-out mutation alone with a longer limit.
const CONFIRMED: &str = "timeouts confirmed:";

/// Progress under mutest: any line, such as `ran 3 out of 57 tests` after each mutation. So a
/// large crate stops only when nothing ends for the deadline, not when the run is long.
fn moving(line: &str) -> bool {
    !exec::strip_colour(line).trim().is_empty()
}

/// What mutest's re-run of its timeouts showed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rerun {
    /// mutest re-ran each timeout alone, so each one left is a hang and not load.
    Confirmed,
    /// No timeout ran alone, so load may explain each one.
    Unconfirmed,
}

/// Whether mutest re-ran its timeouts alone, so each one left is a hang and not load.
fn confirmed(out: &exec::Output) -> bool {
    out.stdout
        .lines()
        .any(|line| exec::strip_colour(line).trim_start().starts_with(CONFIRMED))
}

/// Whether the timeouts may come from load: past `TIMEOUT_LIMIT` percent, and none re-run alone.
fn untrusted(out: &exec::Output, totals: &survivors::Totals) -> bool {
    let limit = u128::from(totals.total).saturating_mul(u128::from(TIMEOUT_LIMIT));
    u128::from(totals.timed_out).saturating_mul(100) > limit && !confirmed(out)
}

/// `read` for a run of only some files, or `None` where their mutations alone pass the timeout
/// limit: that verdict is the whole crate's to give.
fn read_within((out, results, was): Finished<'_>) -> Result<Option<Measurement>, String> {
    let totals = results().ok().and_then(|found| found.totals);
    if totals.is_some_and(|totals| untrusted(out, &totals)) {
        Ok(None)
    } else {
        read((out, results, was)).map(Some)
    }
}

/// Each mutation a time limit alone stopped, as a lead: mutest counts it as detected, so no
/// survivor count shows it. Unless mutest re-ran it alone, only an idle machine can judge it.
fn timeouts(timed_out: &[Survivor], rerun: Rerun) -> Vec<Finding> {
    let lead = "timed out, so mutest counted it as detected";
    let next = after_timeout(rerun);
    let mut found = Vec::new();
    for mutation in timed_out {
        let (what, op, file) = (&mutation.what, &mutation.operator, &mutation.file);
        let said = format!("{lead}: {what} ({op}); {next}");
        found.push(Finding::at(file, &said).line(mutation.line).candidate());
    }
    found
}

/// What a timeout finding asks for: nothing more once mutest confirmed it alone.
fn after_timeout(rerun: Rerun) -> &'static str {
    match rerun {
        Rerun::Confirmed => "it timed out again when run alone with a longer limit, so it hangs",
        Rerun::Unconfirmed => "run again on an idle machine to judge it",
    }
}

fn unmeasured(out: &exec::Output) -> String {
    let skipped: Vec<String> = ineligible(out).iter().map(Finding::render).collect();
    let reason = if skipped.is_empty() {
        out.why_it_failed().to_string()
    } else {
        skipped.join("; ")
    };
    format!("mutest reported no mutation totals, so nothing was measured: {reason}")
}

/// Codes 2 and 3 describe evaluated mutations. Code 4 and abnormal exits describe an incomplete run,
/// even when another target has already produced a complete survivor list.
fn completed(out: &exec::Output) -> Result<(), String> {
    match out.code {
        Some(0 | 2 | 3) => Ok(()),
        code => Err(format!(
            "mutest did not finish (exit {code:?}); partial totals are not a complete measurement: {}",
            out.failure_details()
        )),
    }
}

/// Why mutest could not evaluate a target: a test harness that did not build, or tests that failed
/// before any mutation. It may arrive with exit zero, and it overrides any other target's totals.
fn failed_target(out: &exec::Output) -> Option<String> {
    let lines: Vec<String> = [&out.stdout, &out.stderr]
        .into_iter()
        .flat_map(|text| text.lines())
        .map(|line| exec::strip_colour(line).trim().to_string())
        .collect();
    let unbuilt = lines.iter().find(|line| {
        line.contains("the test harness of `")
            && line.contains("did not build, so none of its mutations were evaluated")
    });
    let failed_at = |end: usize| {
        (lines.get(end.checked_sub(1)?)?.strip_prefix("test ")?).strip_suffix(" ... fail")
    };
    let failing = |at: usize| {
        let (mut names, mut top) = (Vec::new(), at);
        while let Some(name) = failed_at(top) {
            names.push(name);
            // A failed test's output, when it printed any, sits between its header and its line.
            let header = format!("---- {name} stdout ----");
            let above = top.saturating_sub(1);
            top = (lines.iter().take(above).rposition(|line| *line == header)).unwrap_or(above);
        }
        names.reverse();
        let rest = match names.len().saturating_sub(NAMED) {
            0 => String::new(),
            more => format!(" and {more} more"),
        };
        format!(
            "{} test(s) failed when mutest ran the tests before any mutation, so it measured \
             nothing: {}{rest}",
            names.len(),
            names.get(..NAMED).unwrap_or(&names).join(", ")
        )
    };
    let stopped = lines.iter().position(|line| line == STOPPED);
    unbuilt
        .map(|line| format!("mutest failed to analyse an eligible target: {line}"))
        .or_else(|| stopped.map(failing))
}

/// An advisory per integration test mutest skipped. It changes no survivor baseline; the test gate
/// still runs those tests.
fn ineligible(out: &exec::Output) -> Vec<Finding> {
    suite::verdict_lines(out, skipped)
        .into_iter()
        .map(|name| Finding::at("", NOT_LINKED).item(&format!("integration test {name}")))
        .collect()
}

fn skipped(line: &str) -> Option<String> {
    let name = line.trim().strip_prefix("warning: integration test `")?;
    let (name, reason) = name.split_once('`')?;
    (reason == SKIP && !name.is_empty()).then(|| name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gates::testing::{assert_rendered, ran};
    use std::fmt::Write as _;

    #[test]
    fn a_run_that_left_the_tree_changed_is_refused_and_names_the_files() {
        let tree = |files: &[(&str, Option<u64>)]| Some(crate::testdir::keyed(files));
        let before = tree(&[("src/a.rs", Some(1))]);
        assert_eq!(left_alone(before.clone(), before.clone()), Ok(()));
        assert_eq!(left_alone(None, tree(&[("src/b.rs", None)])), Ok(()));
        assert_eq!(left_alone(before.clone(), None), Ok(()));
        let said = left_alone(before, tree(&[("src/a.rs", Some(2)), ("new.txt", Some(3))]));
        assert_eq!(
            said.unwrap_err(),
            "the mutest run changed 2 file(s) in the tree, so its result is not taken: new.txt, \
             src/a.rs; a test must write under `target/`, and the tree must be restored before \
             the next run"
        );
        let many: Vec<(String, Option<u64>)> =
            (0..12).map(|n| (format!("f{n:02}"), None)).collect();
        let named: Vec<(&str, Option<u64>)> = many.iter().map(|(p, h)| (p.as_str(), *h)).collect();
        let said = left_alone(tree(&[]), tree(&named)).unwrap_err();
        assert!(said.contains("changed 12 file(s)"), "{said}");
        assert!(said.contains("f09;") && !said.contains("f10"), "{said}");
    }

    const TOTALS: &str =
        "mutations: 90%. 9 detected (0 timed out; 0 crashed); 1 undetected; 10 total\n";
    const SKIPPED: &str = "warning: integration test `commands` links no mutant crate, so no mutation can reach its tests\n  = note: its tests are skipped\n";
    const FAILED: &str = "error: the test harness of `launch` in package `app-adapters` did not build, so none of its mutations were evaluated\n";

    fn survivor(operator: &str) -> Survivor {
        Survivor::in_a(operator, 7, "does a thing")
    }

    /// Totals as mutest's results count them.
    fn counts(undetected: u64, timed_out: u64, total: u64) -> survivors::Totals {
        survivors::Totals {
            undetected,
            timed_out,
            total,
        }
    }

    /// Stand-ins for the results of mutest, which can fail, so each one returns a `Result`.
    #[expect(
        clippy::unnecessary_wraps,
        reason = "each stands in for the results of mutest, which can fail"
    )]
    mod results_of {
        use super::{Joined, counts, survivor};

        /// The results of a run that missed one mutation of ten: its one survivor.
        pub(super) fn one() -> Result<Joined, String> {
            Ok(Joined {
                survivors: vec![survivor("eq_op_invert")],
                totals: Some(counts(1, 0, 10)),
                ..Joined::default()
            })
        }

        /// The results of a run in which mutest evaluated no target.
        pub(super) fn unevaluated() -> Result<Joined, String> {
            Ok(Joined::default())
        }
    }
    use results_of::{one, unevaluated};

    /// The results of a run, under `totals`, where `eq_op_invert` survived and `call_delete` timed
    /// out.
    fn timed_out(totals: survivors::Totals) -> Joined {
        Joined {
            survivors: vec![survivor("eq_op_invert")],
            timed_out: vec![survivor("call_delete")],
            tests: Vec::new(),
            totals: Some(totals),
        }
    }

    /// `results` with other totals.
    fn totalled(
        results: Survivors<'_>,
        totals: Option<survivors::Totals>,
    ) -> impl Fn() -> Result<Joined, String> + '_ {
        move || results().map(|found| Joined { totals, ..found })
    }

    fn counted(out: &exec::Output, results: Survivors<'_>) -> Result<Series, String> {
        read_survivors(out, results).map(|found| Series(survivors::telling(&found.survivors)))
    }

    fn unrecorded(out: &exec::Output, results: Survivors<'_>) -> Result<Measurement, String> {
        read((out, results, &Series::default()))
    }

    #[test]
    fn each_line_mutest_prints_shows_progress_and_a_blank_one_does_not() {
        assert!(moving("ran 3 out of 57 tests"));
        assert!(moving("\u{1b}[1m\u{1b}[92m   Compiling\u{1b}[0m chock"));
        assert!(!moving("   "));
        assert!(!moving("\u{1b}[0m"));
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn a_crate_cargo_cannot_read_measures_nothing_and_says_so() {
        let held = crate::testdir::Held::tree("mutest-unreadable", &[("Cargo.toml", "[")]);
        let refused = mutated(
            &held,
            None,
            Reads::VerdictOnly,
            &Series::default(),
            super::read,
        )
        .unwrap_err();
        // Linux watches mutest's progress, so there a run that never starts left no record first.
        #[cfg(target_os = "linux")]
        let said = "could not collect the exit of cargo: mutest wrote no progress records";
        #[cfg(not(target_os = "linux"))]
        let said = "mutest reported no mutation totals";
        assert!(refused.starts_with(said), "{refused}");
        let place = super::placed(&held, &held.root).unwrap();
        let call = (&place, "chock-no-such-program", Vec::new());
        let gone = super::ran(&held, call, &|_| Ok(()));
        let gone = gone.unwrap_err();
        assert!(
            gone.starts_with("could not start chock-no-such-program"),
            "{gone}"
        );
    }

    /// In a repository mutest runs in a copy outside it, built in the project's target; where no
    /// repository lists the files, in the tree.
    #[test]
    #[cfg_attr(any(miri, mutest), ignore = "Miri and CI mutest cannot start cargo")]
    fn mutest_runs_in_a_copy_of_a_repository_and_in_a_tree_no_repository_holds() {
        let files = [
            ("Cargo.toml", crate::gates::testing::FIXTURE),
            ("src/lib.rs", ""),
        ];
        let root = crate::testdir::repo("mutest-placed", &files);
        let base = crate::testdir::make("mutest-placed-base");
        let mut ctx = Ctx::in_git(&root);
        let copy = super::placed(&ctx, &base).unwrap();
        assert!(copy.dir.starts_with(&base), "{}", copy.dir.display());
        assert!(copy.dir.join("src/lib.rs").is_file());
        let built = copy.env.iter().find(|(name, _)| name == "CARGO_TARGET_DIR");
        assert!(
            built.is_some_and(|(_, dir)| !dir.is_empty()),
            "{:?}",
            copy.env
        );
        ctx.vcs = None;
        let here = super::placed(&ctx, &base).unwrap();
        assert_eq!((here.dir.as_path(), here.env.len()), (root.as_ref(), 0));
    }

    /// A root that can hold no scratch file stops the run before a setup script or mutest starts.
    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn a_root_that_holds_no_scratch_file_stops_before_mutest_starts() {
        let dir = crate::testdir::tree("mutest-file-root", &[("file", "")]);
        let refused = super::placed(&Ctx::at(&dir.join("file")), &dir).unwrap_err();
        assert!(
            refused.starts_with("cannot make a file for the setup"),
            "{refused}"
        );
    }

    /// A judged run removes its results and records its kills, with the state of the tree.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_judged_run_removes_its_results_and_records_its_kills() {
        let held = crate::testdir::Held::tree("mutest-recorded", &[]);
        let results = Results::create(&held.root).unwrap();
        let flag = results.flag();
        let made = PathBuf::from(flag.strip_prefix("--metadata-out-root-dir=").unwrap());
        recorded(&held, results, None, Worktree::Dirty).unwrap();
        assert!(!made.exists(), "{}", made.display());
        let record = std::fs::read_to_string(held.root.join(super::super::kills::FILE)).unwrap();
        assert!(record.contains("\"dirty\": true"), "{record}");
    }

    /// A failed run in a copy says where it ran; one in the tree itself says nothing more.
    #[test]
    fn a_failed_run_names_the_copy_only_where_it_ran_in_one() {
        let ran_in = |dir: &str| Place {
            dir: PathBuf::from(dir),
            env: Vec::new(),
        };
        let root = Path::new("w");
        assert_eq!(super::copied(&ran_in("w"), root), "");
        let said = super::copied(&ran_in("c"), root);
        assert!(said.contains("ran in a copy of the tree at c,"), "{said}");
    }

    /// A file as the root, so asking cargo which tool it has fails before a run starts.
    fn touched(files: &[&str]) -> Ctx {
        let was = Series::of(&[("src/a.rs#eq_op_invert", 1)]);
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        scope::changed_at(root, Some(was), crate::testdir::owned(files))
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn a_local_run_keeps_the_record_when_no_rust_file_moved_and_mutates_when_one_did() {
        let kept = measure(&touched(&["README.md"])).map(|measured| measured.series);
        assert_eq!(
            kept,
            Ok(touched(&[]).record(crate::gates::tools::MUTEST.name))
        );
        let whole = Ctx {
            whole: true,
            ..touched(&["README.md"])
        };
        for moved in [touched(&["src/a.rs"]), whole] {
            let asked = measure(&moved);
            assert!(
                asked
                    .as_ref()
                    .is_err_and(|error| error.starts_with("could not start cargo: ")),
                "{asked:?}"
            );
            let refused = measured(&moved, |_| Err("no tool".to_string()));
            assert_eq!(refused.err(), Some("no tool".to_string()));
            let started = measured(&moved, |_| Ok(()));
            assert!(
                started
                    .as_ref()
                    .is_err_and(|error| error.contains("mutest's results")),
                "{started:?}"
            );
        }
    }

    #[test]
    fn a_survivor_past_its_record_is_named_where_it_is_and_one_at_it_is_a_lead() {
        let out = ran(TOTALS, Some(2));
        let over = unrecorded(&out, &one).unwrap();
        assert_rendered(
            &over.findings,
            &["src/a.rs:7: no test caught: does a thing (eq_op_invert)"],
        );
        let was = Series([("src/a.rs#eq_op_invert".to_string(), 1)].into());
        let held = over
            .findings
            .into_iter()
            .map(Finding::candidate)
            .collect::<Vec<_>>();
        assert_eq!(read((&out, &one, &was)).unwrap().findings, held);
    }

    #[test]
    fn a_run_is_scored_by_its_survivors_unless_it_resolved_too_little_or_nothing() {
        let survived = vec![("src/a.rs#eq_op_invert", 1)];
        let gave_up = totalled(&one, Some(counts(1, 4, 10)));
        let halfway = totalled(&one, Some(counts(1, 1, 50)));
        let nearly = totalled(&one, Some(counts(1, 1, 100)));
        let detected = totalled(&unevaluated, Some(counts(0, 0, 10)));
        let named: Survivors<'_> = &one;
        let cases = [
            (TOTALS, 0, named, Ok(survived.clone())),
            (
                "mutations: 100.00%. 10 detected; 0 undetected; 10 total\n",
                0,
                &detected,
                Ok(vec![]),
            ),
            (
                "mutations: 90%. 5 detected (4 timed out; 0 crashed); 1 undetected; 10 total\n",
                3,
                &gave_up,
                Err(
                    "mutest gave up on 4 of 10 mutations, so the score is not trustworthy; \
                     re-run on an idle machine",
                ),
            ),
            (
                "mutations: 98%. 48 detected (1 timed out; 0 crashed); 1 undetected; 50 total\n",
                3,
                &halfway,
                Ok(survived.clone()),
            ),
            (
                "mutations: 99%. 98 detected (1 timed out; 0 crashed); 1 undetected; 100 total\n",
                0,
                &nearly,
                Ok(survived),
            ),
            (
                "",
                1,
                &unevaluated,
                Err("mutest reported no mutation totals, so nothing was measured: it broke"),
            ),
        ];
        for (totals, code, results, want) in cases {
            let series = counted(&ran(totals, Some(code)), results);
            let rows = series
                .as_ref()
                .map(crate::testdir::rows)
                .map_err(String::as_str);
            assert_eq!(rows, want, "{totals}");
        }
    }

    const CONFIRMED_PAST: &str = "mutations: 90%. 5 detected (4 timed out; 0 crashed); 1 undetected; 10 total\n\
         \u{1b}[1mtimeouts confirmed: 6 re-run alone; 2 detected, 0 undetected, 0 crashed, 4 timed out again\u{1b}[0m\n";

    #[test]
    fn timeouts_mutest_confirmed_alone_are_hangs_and_the_run_is_scored() {
        let past = totalled(&one, Some(counts(1, 4, 10)));
        let series = counted(&ran(CONFIRMED_PAST, Some(3)), &past).unwrap();
        assert_eq!(series.get("src/a.rs#eq_op_invert"), Some(1));
        let within = read_within((&ran(CONFIRMED_PAST, Some(3)), &past, &Series::default()));
        assert!(
            within.unwrap().is_some(),
            "confirmed hangs need no whole-crate run"
        );
        let hangs = "it timed out again when run alone with a longer limit, so it hangs";
        timeout_said(CONFIRMED_PAST, counts(1, 4, 10), hangs);
    }

    /// What a run that printed `text` makes of the one timeout among `totals`: a lead, which ends
    /// in `next`, then a lead to the survivor the record holds.
    fn timeout_said(text: &str, totals: survivors::Totals, next: &str) -> Measurement {
        let timed = || Ok(timed_out(totals));
        let was = Series([("src/a.rs#eq_op_invert".to_string(), 1)].into());
        let some = read((&ran(text, Some(3)), &timed, &was)).unwrap();
        let lead = "timed out, so mutest counted it as detected: does a thing (call_delete)";
        let held = "src/a.rs:7: no test caught: does a thing (eq_op_invert)";
        assert_rendered(
            &some.findings,
            &[&format!("src/a.rs:7: {lead}; {next}"), held],
        );
        some
    }

    /// Past the limit the files' results give no verdict; at the limit they are read as any run's.
    #[test]
    fn files_whose_mutations_alone_pass_the_limit_leave_the_verdict_to_the_whole_crate() {
        let out = ran("", Some(3));
        let series = |read: Result<Option<Measurement>, String>| {
            read.map(|read| read.map(|read| read.series))
        };
        let past = totalled(&one, Some(counts(1, 4, 10)));
        let left = read_within((&out, &past, &Series::default()));
        assert_eq!(series(left), Ok(None));
        let unread = || Err("the results were read".to_string());
        let refused = read_within((&out, &unread, &Series::default()));
        assert_eq!(series(refused), Err("the results were read".to_string()));
        let at = totalled(&one, Some(counts(1, 1, 50)));
        let read = series(read_within((&out, &at, &Series::default())));
        let at_limit = read.unwrap().unwrap();
        assert_eq!(at_limit.get("src/a.rs#eq_op_invert"), Some(1));
        let nothing = read_within((&ran("", Some(1)), &unevaluated, &Series::default()));
        assert_eq!(
            series(nothing),
            Err(
                "mutest reported no mutation totals, so nothing was measured: it broke".to_string()
            )
        );
    }

    #[test]
    fn a_scored_run_names_each_mutation_that_timed_out_and_nothing_when_none_did() {
        let totals =
            "mutations: 98%. 48 detected (1 timed out; 0 crashed); 1 undetected; 50 total\n";
        let idle = "run again on an idle machine to judge it";
        let some = timeout_said(totals, counts(1, 1, 50), idle);
        let was = Series([("src/a.rs#eq_op_invert".to_string(), 1)].into());
        assert_eq!(
            some.findings.first().unwrap().grade,
            crate::run::report::Grade::Candidate
        );
        let none = read((&ran(TOTALS, Some(2)), &one, &was)).unwrap();
        let grades: Vec<_> = none.findings.iter().map(|found| found.grade).collect();
        assert_eq!(
            grades,
            [crate::run::report::Grade::Candidate],
            "{:?}",
            none.findings
        );
    }

    #[test]
    fn a_run_whose_harness_would_not_compile_measured_nothing_though_it_exited_zero() {
        let mut out = ran("", Some(0));
        out.stderr = "error: extern location for mutest_runtime does not exist: /tool/target/release/libmutest_runtime.rlib\n".to_string();
        let err = counted(&out, &unevaluated).unwrap_err();
        assert!(err.contains("reported no mutation totals"), "{err}");
        assert!(err.contains("libmutest_runtime.rlib"), "{err}");
    }

    #[test]
    fn a_crate_with_nothing_to_mutate_measures_none_rather_than_refusing() {
        let nothing =
            "mutations: 100%. 0 detected (0 timed out; 0 crashed); 0 undetected; 0 total\n";
        assert_eq!(
            counted(
                &ran(nothing, Some(0)),
                &totalled(&unevaluated, Some(counts(0, 0, 0)))
            )
            .unwrap(),
            Series::new()
        );
    }

    #[test]
    fn output_chock_cut_short_would_under_count_every_file_after_the_cut() {
        assert_eq!(
            counted(&ran(TOTALS, Some(0)).cut_off(), &one),
            Err("mutest printed more than chock keeps; the survivors would be partial".to_string())
        );
    }

    #[test]
    fn a_failed_target_overrides_totals_and_survivors_from_a_successful_target() {
        for code in [Some(0), Some(2), Some(4), Some(101)] {
            let mut out = ran(TOTALS, code);
            out.stderr = FAILED.to_string();
            let why = unrecorded(&out, &one).unwrap_err();
            assert!(why.contains("launch"), "{why}");
            assert!(why.contains("app-adapters"), "{why}");
            assert!(why.contains("failed to analyse"), "{why}");
        }
    }

    #[test]
    fn incomplete_exit_codes_never_become_a_measurement_when_survivors_exist() {
        for code in [None, Some(1), Some(4), Some(101), Some(137), Some(99)] {
            let why = unrecorded(&ran(TOTALS, code), &one).unwrap_err();
            assert!(why.contains("partial totals"), "{why}");
        }
    }

    #[test]
    fn missed_and_timeout_exit_codes_preserve_the_survivor_measurement() {
        for code in [Some(0), Some(2), Some(3)] {
            let measured = unrecorded(&ran(TOTALS, code), &one).unwrap();
            assert_eq!(measured.series.get("src/a.rs#eq_op_invert"), Some(1));
        }
    }

    /// The exit and totals count each target's misses: a miss another target settles is no
    /// survivor, so the run measures clean, as it does with a quiet survivor before the filter.
    #[test]
    fn a_missed_mutation_exit_whose_misses_another_target_settles_measures_clean() {
        let settled = totalled(&unevaluated, Some(counts(1, 0, 10)));
        let quiet = || {
            let survivors = vec![survivor("call_delete")];
            one().map(|found| Joined { survivors, ..found })
        };
        let cases: [(&str, Survivors<'_>); 2] = [("settled", &settled), ("quiet", &quiet)];
        for (case, results) in cases {
            let measured = unrecorded(&ran(TOTALS, Some(2)), results).unwrap();
            assert_eq!(measured.series, Series::new(), "{case}");
        }
    }

    #[test]
    fn results_that_cannot_be_read_are_no_measurement() {
        let unreadable = || Err("cannot read mutations.json".to_string());
        let why = unrecorded(&ran(TOTALS, Some(2)), &unreadable).unwrap_err();
        assert_eq!(why, "cannot read mutations.json");
    }

    #[test]
    fn an_ineligible_integration_target_is_reported_without_becoming_a_survivor() {
        let mut out = ran(TOTALS, Some(2));
        out.stderr = SKIPPED.to_string();
        let was = Series([("src/a.rs#eq_op_invert".to_string(), 1)].into());
        let measured = read((&out, &one, &was)).unwrap();
        assert_eq!(measured.series.get("src/a.rs#eq_op_invert"), Some(1));
        let held = "no test caught: does a thing (eq_op_invert)";
        let ineligible = Finding::at("", NOT_LINKED).item("integration test commands");
        let lead = Finding::at("src/a.rs", held).line(7).candidate();
        assert_eq!(measured.findings, vec![ineligible, lead]);
    }

    #[test]
    fn skips_are_deduplicated_across_streams() {
        let mut out = ran(&format!("{SKIPPED}{TOTALS}"), Some(0));
        out.stderr = format!(
            "{SKIPPED}warning: integration test `heredoc` links no mutant crate, so no mutation can reach its tests\n"
        );
        let measured = unrecorded(&out, &one).unwrap();
        let names = crate::gates::testing::items(&measured.findings);
        assert_eq!(
            names,
            ["integration test commands", "integration test heredoc"]
        );
        assert_eq!(skipped("warning: integration test `commands` failed"), None);
        assert_eq!(
            skipped(
                "warning: integration test `` links no mutant crate, so no mutation can reach its tests"
            ),
            None
        );
    }

    #[test]
    fn tests_that_failed_before_any_mutation_are_named_as_the_reason_nothing_was_measured() {
        let cases = [
            (
                7,
                "7 test(s) failed when mutest ran the tests before any mutation, so it measured \
                 nothing: cli::t1, cli::t2, cli::t3, cli::t4, cli::t5 and 2 more",
            ),
            (
                2,
                "2 test(s) failed when mutest ran the tests before any mutation, so it measured \
                 nothing: cli::t1, cli::t2",
            ),
        ];
        // From mutest-rs 2b888d3 on, the output a failed test printed sits above its line.
        let printed = |n: usize| {
            format!(
                "---- cli::t{n} stdout ----\npanicked at tests/cli.rs\n  test cli::inner ... fail\n\n"
            )
        };
        for ((count, reason), shown) in cases
            .into_iter()
            .flat_map(|case| [(case, false), (case, true)])
        {
            let output = |n| {
                if shown && n != 2 {
                    printed(n)
                } else {
                    String::new()
                }
            };
            let failing = (1..=count).fold(String::new(), |mut text, n| {
                let _ = writeln!(text, "{}  test cli::t{n} ... fail", output(n));
                text
            });
            for before in ["", TOTALS] {
                let out = ran(
                    &format!("{before}  test cli::kept ... ok\n{failing}{STOPPED}\n"),
                    Some(4),
                );
                assert_eq!(unrecorded(&out, &one).unwrap_err(), reason);
            }
        }
    }

    #[test]
    fn a_coloured_failed_target_diagnostic_on_stdout_is_still_fatal() {
        let out = ran(
            &format!(
                "{TOTALS}\u{1b}[31merror\u{1b}[0m: the test harness of `launch` in package `app-adapters` did not build, so none of its mutations were evaluated\n"
            ),
            Some(0),
        );
        let why = unrecorded(&out, &one).unwrap_err();
        assert!(why.contains("launch"), "{why}");
    }

    #[test]
    fn every_mutation_is_isolated_and_written_where_chock_reads_it_under_the_project_features() {
        let out_dir = "--metadata-out-root-dir=/results";
        let expected = |features: &[&'static str]| {
            let mut argv = vec![
                "mutest",
                "run",
                "-Z",
                "write-json-eval-stream",
                "--call-graph-depth-limit",
                "3",
                "--isolate",
                "all",
                "--parallel-mutants",
                out_dir,
                #[cfg(target_os = "linux")]
                "--require-progress",
            ];
            argv.extend(features);
            argv
        };
        let features = ["--no-default-features", "--features", "testkit,extra"];
        assert_eq!(
            invocation(&features.map(String::from), out_dir, None, &[]),
            expected(&features)
        );
        assert_eq!(
            invocation(&["--all-features".into()], out_dir, None, &[]),
            expected(&["--all-features"])
        );
        assert_eq!(invocation(&[], out_dir, None, &[]), expected(&[]));
        let filter = "--filter-mutations=file:src/a.rs";
        assert_eq!(
            invocation(&["--all-features".into()], out_dir, Some(filter), &[]),
            expected(&[filter, "--all-features"])
        );
        let more = ["--exhaustive", "--timings"];
        assert_eq!(
            invocation(&["--all-features".into()], out_dir, Some(filter), &more),
            expected(&["--exhaustive", "--timings", filter, "--all-features"])
        );
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn mutest_takes_exhaustive_and_the_projects_flags_after_chocks_own() {
        let root = crate::testdir::make("mutest-added");
        let mut ctx = Ctx::at(&root);
        let plain = Results::create(&root).unwrap();
        assert_eq!(added(&ctx, &plain), Vec::<&str>::new());
        let results = |tests| Results::create(&root).unwrap().reading(tests, &[]);
        ctx.mutest_args = vec!["--timings".to_string()];
        assert_eq!(
            added(&ctx, &results(Reads::EachTest)),
            ["--exhaustive", "--timings"]
        );
        assert_eq!(added(&ctx, &results(Reads::VerdictOnly)), ["--timings"]);
    }

    /// A fake mutest: both mutations of the crate `fixture` time out, and its one test binary
    /// writes the journal of a run that completed.
    #[cfg(target_os = "linux")]
    const TIMED_OUT: &str = r#"for arg; do case $arg in --metadata-out-root-dir=*) out=${arg#*=};; esac; done
mkdir -p "$out/fixture/lib"
change() { printf '{"mutation_id":%s,"mutation_op":"eq_op_invert","display_name":"change","origin_span":{"path":"src/lib.rs","begin":[1,1],"end":[1,2]}}' "$1"; }
printf '{"format_version":1,"mutations":[%s,%s]}' "$(change 1)" "$(change 2)" > "$out/fixture/lib/mutations.json"
printf '{"mutation_runs":[{"mutation_detection_matrix":{"overall_detections":"TT","test_detections":[]}}]}' > "$out/fixture/lib/evaluation.json"
umask 077
id=0123456789abcdef0123456789abcdef
row() { printf '{"schema":"mutest-progress","version":1,"event":"%s","nonce":"%s","instance_id":"%s","seq":%s,"elapsed_ms":0,%s}\n' "$1" "$MUTEST_PROGRESS_NONCE" "$id" "$2" "$3"; }
start="\"process_start\":{\"kind\":\"linux-proc-starttime\",\"ticks\":$(cut -d' ' -f22 /proc/$$/stat)}"
limits='"record_limit_bytes":16384,"file_limit_bytes":67108864'
{
  row header 0 "\"pid\":$$,$start,\"exe\":\"$(readlink /proc/$$/exe)\",$limits"
  row phase 1 '"phase":"evaluation"'
  row terminal 2 '"status":"completed","exit_code":0'
} > "$MUTEST_PROGRESS_DIR/$MUTEST_PROGRESS_NONCE-$$-$id.jsonl"
"#;

    /// Files whose mutations alone pass the timeout limit leave the verdict to the whole crate,
    /// which here gives up on the same timeouts.
    #[test]
    #[cfg(target_os = "linux")]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn files_past_the_timeout_limit_alone_are_judged_with_the_whole_crate() {
        let manifest = "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\n\n[workspace]\n";
        let files = [
            ("Cargo.toml", manifest),
            ("src/lib.rs", ""),
            ("fake.sh", TIMED_OUT),
        ];
        let dir = crate::testdir::tree("mutest-widened", &files);
        let (named, scope) = (Series::new(), ["src/lib.rs".to_string()]);
        let widened = scoped(&wrapped_by(&dir, "fake.sh"), &scope, &named, &named);
        let refused = widened.unwrap_err();
        assert!(refused.starts_with("mutest gave up on 2 of 2"), "{refused}");
    }

    /// A context whose `test_wrapper` is the shell script `script` in `dir`, run in place of cargo.
    fn wrapped_by(dir: &Path, script: &str) -> Ctx {
        let test_wrapper = vec!["sh".to_string(), script.to_string()];
        Ctx {
            test_wrapper,
            ..Ctx::at(dir)
        }
    }

    /// Only a run of the whole crate asks for each test's verdict. The `test_wrapper` writes down
    /// what mutest was asked and stops.
    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn only_a_run_of_the_whole_crate_is_exhaustive_and_every_run_takes_the_projects_flags() {
        let dir = crate::testdir::tree(
            "mutest-asked",
            &[("asked.sh", "printf '%s\\n' \"$@\" > argv.txt\n")],
        );
        let ctx = || Ctx {
            mutest_args: vec!["--timings".to_string()],
            ..wrapped_by(&dir, "asked.sh")
        };
        let exhaustive = || Ctx {
            exhaustive: true,
            ..ctx()
        };
        let (named, files) = (Series::new(), ["src/a.rs".to_string()]);
        let asked = |ran: Result<Measurement, String>| {
            assert!(ran.is_err(), "{ran:?}");
            let argv = std::fs::read_to_string(dir.join("argv.txt")).unwrap();
            std::fs::remove_file(dir.join("argv.txt")).unwrap();
            assert!(argv.lines().any(|arg| arg == "--timings"), "{argv}");
            argv.lines().any(|arg| arg == "--exhaustive")
        };
        assert!(!asked(whole(&ctx(), &named)));
        assert!(asked(whole(&exhaustive(), &named)));
        assert!(!asked(scoped(&exhaustive(), &files, &named, &named)));
    }

    /// Each test the results name as a lead is a note of the run, after its survivors.
    #[test]
    fn a_test_that_detects_nothing_is_a_lead_of_the_run() {
        let lead = Finding::at("", "detects no mutation in chock/lib")
            .item("tests::idle")
            .candidate();
        let tested = || {
            one().map(|joined| Joined {
                tests: vec![lead.clone()],
                ..joined
            })
        };
        let measured = read((&ran(TOTALS, Some(2)), &tested, &Series::default())).unwrap();
        assert_eq!(measured.findings.last(), Some(&lead));
    }

    /// mutest's text interleaves its parallel targets, so the totals come from its results alone.
    #[test]
    fn the_totals_are_those_of_the_results_and_not_of_the_text() {
        let out = ran(TOTALS, Some(2));
        let gave_up = unrecorded(&out, &totalled(&one, Some(counts(1, 4, 10)))).unwrap_err();
        assert!(gave_up.contains("gave up on 4 of 10"), "{gave_up}");
        let missed = unrecorded(&out, &totalled(&one, Some(counts(0, 0, 10)))).unwrap_err();
        assert!(missed.contains("its totals count none"), "{missed}");
        let unread = unrecorded(&out, &unevaluated).unwrap_err();
        assert!(unread.contains("no mutation totals"), "{unread}");
    }

    #[test]
    fn an_exit_reporting_misses_cannot_claim_zero_undetected_mutations() {
        let out = "mutations: 100%. 10 detected; 0 undetected; 10 total\n";
        let detected = totalled(&unevaluated, Some(counts(0, 0, 10)));
        assert!(
            unrecorded(&ran(out, Some(2)), &detected)
                .unwrap_err()
                .contains("its totals count none")
        );
    }

    #[test]
    fn a_run_containing_only_ineligible_targets_is_not_a_zero_survivor_measurement() {
        let why = unrecorded(&ran(SKIPPED, Some(0)), &unevaluated).unwrap_err();
        assert!(
            why.contains("not applicable to linked-crate mutation"),
            "{why}"
        );
        assert!(why.contains("commands"), "{why}");
        assert!(why.contains("no mutation totals"), "{why}");
    }
}
