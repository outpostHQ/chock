//! Gates that run an external tool and turn what it says into a pass, a trip, or the reason it
//! could not run.

pub mod binsize;
pub mod codeslop;
mod deps;
mod doc;
pub mod dupdeps;
pub mod machete;
pub mod miri;
pub mod shellcheck;
pub(crate) mod suite;

use std::collections::BTreeSet;
use std::path::Path;

use crate::exec;
use crate::run::baseline::{Keys, Series};
use crate::run::report::Finding;
use crate::run::verdicts::Reads;
use crate::run::{Ctx, Gate, Group, Kind, Outcome};

/// Runs the suite, and fails a crate that has no tests.
pub const TEST: Gate = Gate::new(
    "test",
    Group::Gates,
    Kind::Binary(suite::test),
    "the suite passes, and the crate has one",
)
// A project's own runner must name its tools in `runner_tools`, or no verdict is recalled.
.reading(Reads::tree_runner_and(&["cargo"]).versioned("features-v1"))
.building();

/// Runs rustfmt and clippy, and fails on a change or a warning.
pub const LINT: Gate = Gate::new(
    "lint",
    Group::Gates,
    Kind::Binary(lint),
    "formatting matches, and clippy is silent",
)
// rustfmt and clippy-driver are versioned apart from cargo, so each is named.
.reading(Reads::tree_and(&["cargo", "rustfmt", "clippy-driver"]))
.building();

/// Formatting alone, which needs no compiler, so a commit can wait for it; `lint` checks it again.
pub const FMT: Gate = Gate::new(
    "fmt",
    Group::OptIn,
    Kind::Binary(fmt),
    "formatting matches rustfmt; it needs no compiler, so a commit can wait for it",
)
.reading(Reads::tree_and(&["cargo", "rustfmt"]));

/// Builds the documentation, and fails on a warning.
pub const DOC: Gate = Gate::new(
    "doc",
    Group::Gates,
    Kind::Binary(doc::check),
    "the documentation builds with no warnings",
)
.reading(Reads::tree_and(&["cargo", "rustdoc"]).versioned("targets-v1"))
.building();

/// Runs `cargo deny`: no advisory, no disallowed licence and no unknown source.
pub const DEPS: Gate = Gate::new(
    "deps",
    Group::Quality,
    Kind::Binary(deps::check),
    "no advisory, no disallowed licence, no unknown source",
);

/// Counts the dependencies that no source file references.
pub const UNUSED: Gate = Gate::new(
    "unused",
    Group::Quality,
    // A ratchet, since `cargo machete` objects to most existing projects.
    Kind::Ratchet {
        measure: machete::unused,
        keys: Keys::Items,
        unit: "unused dependency(ies)",
    },
    "dependencies nothing references, by source scan, against the count recorded",
)
.reading(Reads::tree_and(&["cargo", "cargo-machete"]).versioned("unused-v1"));

/// Runs cackle, which fails a dependency that reaches an API that `cackle.toml` does not grant.
pub const ACL: Gate = Gate::new(
    "acl",
    Group::OptIn,
    Kind::Binary(acl),
    "no dependency reaches an API its entry in cackle.toml does not grant",
)
// Slow, and its inputs are the tree (policy, manifests, lockfile) and cargo-acl, so recall it.
.reading(Reads::tree_and(&["cargo", "cargo-acl"]).versioned("warnings-v1"))
.building();

/// Counts the manifests whose dependency tables are out of order.
pub const SORT: Gate = Gate::new(
    "sort",
    Group::Quality,
    // A ratchet, since `cargo sort --check` objects to most existing projects.
    Kind::Ratchet {
        measure: sort,
        keys: Keys::Items,
        unit: "unsorted manifest(s)",
    },
    "manifests whose dependency tables are out of order, against the count recorded",
)
.reading(Reads::tree_and(&["cargo", "cargo-sort"]).versioned("sort-v1"));

/// Counts misspellings in source, comments and docs, per file and word.
pub const TYPOS: Gate = Gate::new(
    "typos",
    Group::Quality,
    Kind::Ratchet {
        measure: typos,
        keys: Keys::Items,
        unit: "misspelling(s)",
    },
    "misspellings in source, comments and docs, per file and word",
)
.reading(Reads::tree_and(&["typos"]).versioned("typos-v1"));

/// Builds the crate on the oldest Rust that it claims to support.
pub const MSRV: Gate = Gate::new(
    "msrv",
    Group::Quality,
    Kind::Binary(msrv),
    "the crate still builds on the oldest Rust it claims to support",
)
// The declared rust-version is in a manifest the tree holds, and cargo carries the toolchain.
.reading(Reads::tree_and(&["cargo"]))
.building();

/// Counts the mutations that change a decision where no test notices.
pub const MUTEST: Gate = Gate::new(
    "mutest",
    Group::OptIn,
    Kind::AnnotatedRatchet {
        measure: super::mutation::mutest::measure,
        keys: Keys::Items,
        unit: "mutation(s) no test killed",
    },
    "mutations that changed a decision and no test noticed, per file and operator",
)
// Both halves are in the tree: the code it mutates and the tests that fail to notice. A local
// run mutates only the files the change touched.
.reading(
    Reads::tree_and(&["cargo", "cargo-mutest"])
        .versioned("watchdog-v1:isolated-v1:results-v1:scoped-v1")
        .and_change_set()
        .and_tests(),
)
.building();

/// Counts unused dependencies from a compiled build, not a source scan.
pub const UNUSED_DEEP: Gate = Gate::new(
    "unused-deep",
    Group::OptIn,
    Kind::Binary(unused_deep),
    "unused dependencies, compiled rather than scanned; needs nightly",
)
// A nightly all-features compile whose inputs are the tree and cargo-udeps.
.reading(Reads::tree_and(&["cargo", "cargo-udeps"]).versioned("features-v1"))
.building();

/// Shows where the bytes of the binary go: an instrument that never fails.
pub const BSIZE: Gate = Gate::new(
    "bsize",
    Group::Instrument,
    Kind::Binary(binsize::bsize),
    "where the binary's bytes are — an instrument, not a gate",
)
.reading(Reads::tree_and(&["cargo", "cargo-bsize"]))
.building();

/// Every place a diagnostic points at, after rustc's `-->` or codespan's `┌─`.
#[must_use]
pub fn spans(text: &str, root: &Path) -> Vec<Finding> {
    pointed_at(text, root)
        .into_iter()
        .map(|(_, finding)| finding)
        .collect()
}

/// Only the places a tool called an error, since those explain a failed run and warnings do not.
fn errors(text: &str, root: &Path) -> Vec<Finding> {
    pointed_at(text, root)
        .into_iter()
        .filter_map(|(error, finding)| error.then_some(finding))
        .collect()
}

/// Each place a tool pointed at, and whether it said so as an error.
fn pointed_at(text: &str, root: &Path) -> Vec<(bool, Finding)> {
    let mut found = Vec::new();
    let mut last = Note::default();
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = located(trimmed) {
            if let Some(finding) = span(rest, &last, root) {
                found.push((last.error, finding));
            }
        } else if let Some(note) = note(trimmed) {
            last = note;
        }
    }
    found
}

/// What a tool said before it pointed at a place; `code` is the rule or advisory ID, if printed.
#[derive(Debug, Default, PartialEq, Eq)]
struct Note {
    code: Option<String>,
    message: String,
    error: bool,
}

/// The location after rustc's `-->` or codespan-reporting's `┌─`, which cargo-deny prints.
fn located(line: &str) -> Option<&str> {
    line.strip_prefix("--> ")
        .or_else(|| line.strip_prefix("┌─ "))
}

/// `error: what` from rustc, or `warning[a-rule]: what` from codespan-reporting.
fn note(line: &str) -> Option<Note> {
    let (head, message) = line.split_once(": ")?;
    let (level, code) = match head.split_once('[') {
        Some((level, rest)) => (level, rest.strip_suffix(']').map(str::to_string)),
        None => (head, None),
    };
    if !matches!(level, "error" | "warning") || message.is_empty() {
        return None;
    }
    Some(Note {
        code,
        message: message.to_string(),
        error: level == "error",
    })
}

/// `path:line:col`, right to left: a Windows-style path holds colons of its own.
fn span(text: &str, note: &Note, root: &Path) -> Option<Finding> {
    // A location with no message gives a reader no reason to go there.
    if note.message.is_empty() {
        return None;
    }
    let (rest, _col) = text.rsplit_once(':')?;
    let (path, line) = rest.rsplit_once(':')?;
    let line: u32 = line.parse().ok()?;
    let path = path.trim_start_matches("./");
    let shown = crate::project::relative(root, Path::new(path));
    let found = Finding::at(&shown, &note.message).line(line);
    Some(match &note.code {
        Some(code) => found.item(code),
        None => found,
    })
}

/// Reads diagnostics whatever the exit code, since `cargo deny` can warn of an advisory and exit 0.
pub(super) fn verdict(out: &exec::Output, root: &Path) -> Outcome {
    if out.success() {
        Outcome::noted(from_both(spans, out, root))
    } else {
        // The raw output goes along, for when no finding could be read from it.
        Outcome::failed(whole(from_both(errors, out, root), out)).saying(out)
    }
}

/// Whether this is a failure that no finding was read from, which reports as unable to run.
pub(super) fn unread(outcome: &Outcome) -> bool {
    !outcome.passed && outcome.findings.is_empty()
}

/// What ends a list of findings where the tool printed more than chock keeps.
const CUT: &str = "the tool printed more than chock keeps, so this list is not complete";

/// The findings, and one more that says the list is partial where the output was cut. An empty
/// list gains nothing, so that failure still reports as unable to run.
fn whole(mut found: Vec<Finding>, out: &exec::Output) -> Vec<Finding> {
    if out.truncated && !found.is_empty() {
        found.push(Finding::at("", CUT).item("output"));
    }
    found
}

fn from_both(
    read: fn(&str, &Path) -> Vec<Finding>,
    out: &exec::Output,
    root: &Path,
) -> Vec<Finding> {
    let mut found = read(&out.stderr, root);
    found.extend(read(&out.stdout, root));
    found
}

/// Runs the suite a second time in the same tree, with no clean between the runs.
pub const IDEMPOTENT: Gate = Gate::new(
    "idempotent",
    Group::OptIn,
    Kind::Binary(suite::idempotent),
    "the suite passes a second time in the same tree, without cleaning between",
)
// Same inputs as `test`.
.reading(Reads::tree_runner_and(&["cargo"]).versioned("features-v1"))
.building();

const UNFORMATTED: &str = "formatting differs — run `cargo fmt --all`";

/// Formatting, then clippy with warnings denied. Both run, so a file to reformat does not hide
/// what clippy found.
fn lint(ctx: &Ctx) -> Result<Outcome, String> {
    let formatted = fmt(ctx)?;
    let mut args = vec!["clippy", "--workspace", "--all-targets", "--no-deps"];
    args.extend(ctx.cargo_args());
    args.extend(["--", "-D", "warnings"]);
    let clippy = exec::tool(&ctx.root, "cargo", &args)?;
    Ok(linted(formatted, verdict(&clippy, &ctx.root)))
}

const CLIPPY_UNREAD: &str = "failed, and chock read no finding from its output — `cargo clippy \
                             --workspace --all-targets` shows it";

/// Formatting's findings, then clippy's. Where formatting passed, clippy's outcome is the answer.
fn linted(formatted: Outcome, clippy: Outcome) -> Outcome {
    if formatted.passed {
        return clippy;
    }
    let mut findings = formatted.findings;
    // Clippy's raw output does not travel with a trip, so a failure nothing was read from is named.
    if unread(&clippy) {
        findings.push(Finding::at("", CLIPPY_UNREAD).item("clippy"));
    }
    findings.extend(clippy.findings);
    Outcome::failed(findings)
}

fn fmt(ctx: &Ctx) -> Result<Outcome, String> {
    cargo_run(ctx, &["fmt", "--all", "--", "--check"], formatted)
}

/// How a gate reads a cargo run that failed, in the project at the path it is given.
type ReadFailure = fn(&exec::Output, &Path) -> Result<Outcome, String>;

/// Runs cargo with `args` in the project: a run that succeeded passes, and `read` reads one that
/// failed.
fn cargo_run(ctx: &Ctx, args: &[&str], read: ReadFailure) -> Result<Outcome, String> {
    let out = exec::tool(&ctx.root, "cargo", args)?;
    if out.success() {
        return Ok(Outcome::passed());
    }
    read(&out, &ctx.root)
}

fn formatted(out: &exec::Output, root: &Path) -> Result<Outcome, String> {
    let findings = unformatted(&out.stdout, root);
    if findings.is_empty() {
        return named_elsewhere(out);
    }
    Ok(Outcome::failed(whole(findings, out)))
}

/// A failure naming no file is rustfmt refusing to run, such as a missing component, not a finding.
/// One naming only files outside the root passes, unless the output was cut before the rest.
fn named_elsewhere(out: &exec::Output) -> Result<Outcome, String> {
    if out.truncated || !out.stdout.lines().any(|line| diffed_file(line).is_some()) {
        return Err(format!(
            "cargo fmt named no file in this tree: {}",
            out.failure_details()
        ));
    }
    Ok(Outcome::passed())
}

/// One finding per file, not per hunk: the fix is a single command. `--all` also checks path
/// dependencies, and a file outside the root belongs to another repository.
fn unformatted(stdout: &str, root: &Path) -> Vec<Finding> {
    let files: BTreeSet<String> = stdout
        .lines()
        .filter_map(diffed_file)
        .filter_map(|path| inside(root, Path::new(path)))
        .collect();
    files
        .into_iter()
        .map(|path| Finding::at(&path, UNFORMATTED))
        .collect()
}

/// `path` as the root shows it, where it lies inside: a relative one does. cargo fmt names a file
/// by its canonical path, which on Windows starts with `\\?\`, so the canonical root holds it too.
fn inside(root: &Path, path: &Path) -> Option<String> {
    if !path.has_root() || path.starts_with(root) {
        return Some(crate::project::relative(root, path));
    }
    let held = root.canonicalize().ok()?;
    path.starts_with(&held)
        .then(|| crate::project::relative(&held, path))
}

/// The path in a hunk header: `Diff in <path>:<line>:`, or `Diff in <path> at line <n>:` from
/// older rustfmt.
fn diffed_file(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("Diff in ")?;
    if let Some((path, _)) = rest.split_once(" at line") {
        return Some(path);
    }
    let (path, line_number) = rest.strip_suffix(':')?.rsplit_once(':')?;
    line_number.parse::<u32>().ok()?;
    Some(path)
}

/// A build script or proc-macro that reaches the network or spawns a process fails unless its entry
/// in cackle.toml allows it.
fn acl(ctx: &Ctx) -> Result<Outcome, String> {
    ctx.default_build("cargo acl")?;
    acl_args(&ctx.features).and_then(|args| cargo_run(ctx, &args, |out, _| read_acl(out)))
}

fn acl_args(features: &[String]) -> Result<Vec<&str>, String> {
    if features
        .iter()
        .any(|flag| matches!(flag.as_str(), "--all-features" | "--no-default-features"))
    {
        return Err("cargo acl cannot honor --all-features or --no-default-features; its CLI only accepts named --features".to_string());
    }
    // Without a UI, cackle settles a warning without writing the fix, then checks again forever.
    let mut args = vec!["acl", "--no-ui", "--quiet", "--fail-on-warnings"];
    args.extend(features.iter().map(String::as_str));
    Ok(args)
}

/// Reads cargo-acl's objection. A missing cackle.toml or sandbox is a reason it could not run.
fn read_acl(out: &exec::Output) -> Result<Outcome, String> {
    let text = format!("{}{}", out.stdout, out.stderr);
    if text.contains(SANDBOX) {
        return Err(
            "the sandbox could not start, so nothing was analysed: install bubblewrap, \
             and on Ubuntu 23.10 or newer allow unprivileged user namespaces \
             (`sysctl -w kernel.apparmor_restrict_unprivileged_userns=0`)"
                .to_string(),
        );
    }
    if no_policy(&text) {
        return Err(format!(
            "no {ACL_CONFIG}, so no dependency is held to anything — write one with \
             `cargo acl --no-ui --auto-accept-fixes`"
        ));
    }
    let found: Vec<Finding> = text
        .lines()
        .filter_map(|line| line.trim().strip_prefix("ERROR: "))
        .map(|message| Finding::at(ACL_CONFIG, message))
        .collect();
    if found.is_empty() {
        return Err(format!(
            "cargo acl refused the tree without naming a package: {}",
            text.lines().last().unwrap_or("no reason given")
        ));
    }
    Ok(Outcome::failed(whole(found, out)))
}

const ACL_CONFIG: &str = "cackle.toml";

/// Whether cackle says, in any of its wordings, that cackle.toml is missing.
fn no_policy(text: &str) -> bool {
    text.contains(ACL_CONFIG)
        && (text.contains("not found")
            || text.contains("Failed to open")
            || text.contains("No such file"))
}

/// What bubblewrap prints when the kernel refuses it the namespaces it needs.
const SANDBOX: &str = "bwrap:";

/// Checks order only; `--check-format` would also fail on whitespace.
fn sort(ctx: &Ctx) -> Result<Series, String> {
    let out = exec::tool(&ctx.root, "cargo", &["sort", "--check", "--workspace"])?;
    read_sort(&out)
}

/// Keyed by the package cargo-sort names. It names no file and colours its output even in a pipe,
/// so the colour is stripped before reading.
fn read_sort(out: &exec::Output) -> Result<Series, String> {
    // A count read from a cut output could be under the record, so that output is refused.
    if !exec::objected(out, "cargo sort")? {
        return Ok(Series::new());
    }
    Some(named_unsorted(&exec::strip_colour(&out.stderr)))
        .filter(|series| !series.0.is_empty())
        .ok_or_else(|| "cargo sort rejected a manifest without saying which".to_string())
}

/// One row per package the output names.
fn named_unsorted(said: &str) -> Series {
    let mut series = Series::new();
    for package in said.lines().filter_map(unsorted) {
        series.set(&package, 1);
    }
    series
}

/// The package in `error: Dependencies for <package> are not sorted`; any other line names none.
fn unsorted(line: &str) -> Option<String> {
    let said = line.trim().strip_prefix("error: ")?;
    let named = said.strip_prefix("Dependencies for ")?;
    Some(named.strip_suffix(" are not sorted")?.to_string())
}

fn unused_deep(ctx: &Ctx) -> Result<Outcome, String> {
    let nightly = crate::gates::cargo::toolchain::nightly(&ctx.root);
    let mut args = vec![
        nightly.as_str(),
        "udeps",
        "--all-targets",
        // Without it, a dependency used only under a feature reads as unused.
        "--all-features",
        "--output",
        "json",
    ];
    args.extend(ctx.build.iter().map(String::as_str));
    cargo_run(ctx, &args, deep_findings)
}

/// What `cargo udeps` printed, less each entry whose features Cargo unifies. Only a finding needs
/// the resolved graph, so a check that found nothing does not ask Cargo for it.
fn deep_findings(out: &exec::Output, root: &Path) -> Result<Outcome, String> {
    let found = read_deep(out, root)?;
    if found.passed || found.findings.is_empty() {
        return Ok(found);
    }
    let unified = machete::unified(&crate::project::resolved(root)?, root)?;
    Ok(without_unified(found, &unified))
}

/// Drops each finding on an entry that only turns on features, and passes once none is left.
fn without_unified(found: Outcome, unified: &BTreeSet<String>) -> Outcome {
    let entry = |finding: &Finding| {
        format!(
            "{}#{}",
            finding.file,
            finding.item.as_deref().unwrap_or_default()
        )
    };
    let findings: Vec<Finding> = found
        .findings
        .into_iter()
        .filter(|f| !unified.contains(&entry(f)))
        .collect();
    if findings.is_empty() {
        return Outcome::passed();
    }
    Outcome { findings, ..found }
}

fn read_deep(out: &exec::Output, root: &Path) -> Result<Outcome, String> {
    if !exec::objected(out, "cargo udeps")? {
        return Ok(Outcome::passed());
    }
    // With no answer on stdout, the reason is on stderr, so the output goes with the outcome.
    if out.stdout.trim().is_empty() {
        return Ok(Outcome::failed(Vec::new()).saying(out));
    }
    read_udeps(&out.stdout, root)
}

/// What `cargo udeps --output json` prints.
#[derive(serde::Deserialize)]
struct Udeps {
    #[serde(default)]
    unused_deps: std::collections::BTreeMap<String, UnusedIn>,
}

#[derive(serde::Deserialize)]
struct UnusedIn {
    manifest_path: String,
    #[serde(default)]
    normal: Vec<String>,
    #[serde(default)]
    development: Vec<String>,
    #[serde(default)]
    build: Vec<String>,
}

/// Each unused dependency, with the manifest table that declares it.
fn read_udeps(stdout: &str, root: &Path) -> Result<Outcome, String> {
    let read: Udeps = serde_json::from_str(stdout.trim())
        .map_err(|e| format!("cargo udeps printed output chock cannot read: {e}"))?;
    let mut found = Vec::new();
    for unused in read.unused_deps.values() {
        let shown = crate::project::relative(root, Path::new(&unused.manifest_path));
        for (table, names) in [
            ("dependencies", &unused.normal),
            ("dev-dependencies", &unused.development),
            ("build-dependencies", &unused.build),
        ] {
            for name in names {
                let said = format!("nothing compiled from this crate uses this {table} entry");
                found.push(Finding::at(&shown, &said).item(name));
            }
        }
    }
    if found.is_empty() {
        return Err("cargo udeps objected but named no dependency, so nothing was measured".into());
    }
    Ok(Outcome::failed(found))
}

/// What typos must not read as words: a hex id of 7 characters or more, such as a commit id.
const NOT_PROSE: &str = "[default]\nextend-ignore-identifiers-re = ['^[0-9a-f]{7,}$']\n";

/// Runs typos for JSON, since its human format draws spans the shared reader cannot follow.
fn typos(ctx: &Ctx) -> Result<Series, String> {
    let rules = std::env::temp_dir().join(format!("chock-typos-{}.toml", std::process::id()));
    let run = |argv: &[&str]| exec::tool(&ctx.root, "typos", argv);
    // A glob cannot tell a module's `target` under `src` from cargo's, so typos skips both.
    let skipped: Vec<&str> = crate::project::SKIPPED
        .into_iter()
        .chain([crate::project::BUILD_DIR])
        .collect();
    read_typos(&typos_with_rules(&skipped, &rules, &run)?)
}

/// Excludes every skipped directory explicitly, since typos honours `.gitignore` only inside git.
/// typos takes `NOT_PROSE` only from a config file, so `rules` holds it for the length of `run`.
fn typos_with_rules(
    skipped: &[&str],
    rules: &Path,
    run: &dyn Fn(&[&str]) -> Result<exec::Output, String>,
) -> Result<exec::Output, String> {
    let directories = skipped.iter().map(|name| format!("**/{name}/**"));
    let excluded = directories.chain(WRITTEN_BY_CHOCK.iter().map(ToString::to_string));
    let named = ["--format", "json", "--config", &rules.to_string_lossy()].map(String::from);
    let left_out = excluded.flat_map(|glob| ["--exclude".to_string(), glob]);
    let asked: Vec<String> = named.into_iter().chain(left_out).collect();
    let argv: Vec<&str> = asked.iter().map(String::as_str).collect();
    let put = crate::project::document::write(rules, NOT_PROSE);
    let written = put.map_err(|e| format!("typos rules: {e}"));
    let out = written.and_then(|()| run(&argv));
    drop(std::fs::remove_file(rules));
    out
}

/// Files chock's own gates write into the tree, which typos must not read.
const WRITTEN_BY_CHOCK: [&str; 2] = ["**/lcov.info", "**/.chock/**"];

/// A word typos does not know, and the file holding it; never the line, which moves with edits.
#[derive(serde::Deserialize)]
struct Typo {
    path: String,
    typo: String,
}

/// `typos` exits 2 when it finds something, 0 when it finds nothing; any other exit is a refusal.
fn read_typos(out: &exec::Output) -> Result<Series, String> {
    const FOUND: i32 = 2;
    if out.truncated {
        return Err("typos printed more than chock keeps; the count would be short".to_string());
    }
    if !matches!(out.code, Some(0 | FOUND)) {
        return Err(format!("typos could not run: {}", complaint(&out.stderr)));
    }
    let keys = (misspellings(&out.stdout).into_iter())
        .map(|typo| format!("{}#{}", typo.path.trim_start_matches("./"), typo.typo));
    Ok(Series::counted(keys))
}

/// One object per line. Objects of another shape are the tool's own errors and are skipped.
fn misspellings(stdout: &str) -> Vec<Typo> {
    stdout
        .lines()
        .filter_map(|line| serde_json::from_str::<Typo>(line).ok())
        .collect()
}

/// What a tool said about why it would not run, short enough to sit in a one-line reason.
fn complaint(stderr: &str) -> String {
    stderr
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("it printed no reason")
        .to_string()
}

/// Why `msrv` cannot run in a crate that names no oldest Rust.
pub(in crate::gates) const NO_MSRV: &str =
    "Cargo.toml declares no rust-version, so there is no promise to check";

/// Checks the workspace on the oldest Rust its `rust-version` promises, not on the toolchain pin.
fn msrv(ctx: &Ctx) -> Result<Outcome, String> {
    let manifest = std::fs::read_to_string(ctx.root.join("Cargo.toml"))
        .map_err(|e| format!("cannot read Cargo.toml: {e}"))?;
    let Some(version) = rust_version(&manifest) else {
        return Err(NO_MSRV.into());
    };
    promised(ctx, &version, &exec::run_env, &|name| {
        std::env::var(name).ok()
    })
}

/// The workspace checked, through `start`, on the installed toolchain that tests `version`; `read`
/// reads the environment.
fn promised(
    ctx: &Ctx,
    version: &str,
    start: exec::Start<'_>,
    read: &dyn Fn(&str) -> Option<String>,
) -> Result<Outcome, String> {
    let run = |program: &str, args: &[&str], env: &[(&str, &str)]| {
        start(program, args, &ctx.root, env).map_err(|e| e.to_string())
    };
    let listed = run("rustup", &["toolchain", "list"], &[])?;
    let toolchain = format!("+{}", tests_the_promise(&listed, version)?);
    let stable = configured_rustflags(&ctx.root, read).and_then(stable_only);
    let targets = [
        "target",
        "list",
        "--installed",
        "--toolchain",
        toolchain.trim_start_matches('+'),
    ];
    let listed = stable
        .as_ref()
        .and_then(|_| run("rustup", &targets, &[]).ok());
    let triples = listed
        .filter(exec::Output::success)
        .map_or_else(String::new, |out| out.stdout);
    let (variables, flags) = target_flags(&triples, stable.as_deref().unwrap_or_default());
    let mut env = vec![("RUSTUP_AUTO_INSTALL", "0")];
    env.extend(
        stable
            .as_deref()
            .map(|flags| ("CARGO_ENCODED_RUSTFLAGS", flags)),
    );
    env.extend(variables.iter().map(|name| (name.as_str(), flags.as_str())));
    // Stop rustup installing a missing toolchain, a large download inside a commit hook.
    let mut args = vec![
        toolchain.as_str(),
        "check",
        "--locked",
        "--workspace",
        "--all-targets",
    ];
    args.extend(ctx.cargo_args());
    read_msrv(&run("cargo", &args, env.as_slice())?, version, &ctx.root)
}

/// For each target, the variable whose flags replace the config's `build.rustflags` in a build
/// script's own cargo, which keeps it where it clears `RUSTFLAGS`; and those flags, never none.
fn target_flags(triples: &str, flags: &str) -> (Vec<String>, String) {
    let named = |triple: &str| {
        format!(
            "CARGO_TARGET_{}_RUSTFLAGS",
            triple.to_uppercase().replace(['-', '.'], "_")
        )
    };
    let spaced = if flags.is_empty() {
        "--cfg=chock_msrv".to_string()
    } else {
        flags.replace('\x1f', " ")
    };
    (triples.split_whitespace().map(named).collect(), spaced)
}

/// The rustflags cargo would pass: the environment's, else the project's cargo config as its cargo
/// reads it, a query that a stable cargo answers under `RUSTC_BOOTSTRAP`.
fn configured_rustflags(root: &Path, env: &dyn Fn(&str) -> Option<String>) -> Option<Vec<String>> {
    let words = |flags: &str| flags.split_whitespace().map(str::to_string).collect();
    if let Some(encoded) = env("CARGO_ENCODED_RUSTFLAGS") {
        return Some(encoded.split('\x1f').map(str::to_string).collect());
    }
    if let Some(flags) = env("RUSTFLAGS") {
        return Some(words(&flags));
    }
    let asked = [
        "-Zunstable-options",
        "config",
        "get",
        "--format",
        "json-value",
        "build.rustflags",
    ];
    let out = exec::run_env("cargo", &asked, root, &[("RUSTC_BOOTSTRAP", "1")]).ok();
    match serde_json::from_str(out.filter(exec::Output::success)?.stdout.trim()).ok()? {
        serde_json::Value::Array(flags) => flags
            .iter()
            .map(|flag| Some(flag.as_str()?.to_string()))
            .collect(),
        serde_json::Value::String(flags) => Some(words(&flags)),
        serde_json::Value::Null
        | serde_json::Value::Bool(_)
        | serde_json::Value::Number(_)
        | serde_json::Value::Object(_) => None,
    }
}

/// The rustflags a stable compiler takes, as `CARGO_ENCODED_RUSTFLAGS` reads them, where `flags`
/// hold a nightly's `-Z`: a project tuned for a nightly still promises its code to that Rust.
fn stable_only(flags: Vec<String>) -> Option<String> {
    const TAKES_NEXT: [&str; 15] = [
        "-C",
        "--codegen",
        "--cfg",
        "--check-cfg",
        "-L",
        "-l",
        "-A",
        "-W",
        "-D",
        "-F",
        "--allow",
        "--warn",
        "--deny",
        "--forbid",
        "--cap-lints",
    ];
    if !flags.iter().any(|flag| flag.starts_with("-Z")) {
        return None;
    }
    let mut kept = Vec::new();
    let mut words = flags.into_iter();
    while let Some(flag) = words.next() {
        if TAKES_NEXT.contains(&flag.as_str()) {
            kept.push(flag);
            kept.extend(words.next());
        } else if TAKES_NEXT.iter().any(|stable| flag.starts_with(stable)) {
            kept.push(flag);
        }
    }
    Some(kept.join("\x1f"))
}

/// The installed toolchain to test the promise on. A failed `rustup` listing is an error, not none.
fn tests_the_promise(listed: &exec::Output, promised: &str) -> Result<String, String> {
    if !listed.success() {
        return Err(format!(
            "rustup could not say which toolchains are installed: {}",
            listed.why_it_failed()
        ));
    }
    floor(promised, &listed.stdout).ok_or_else(|| {
        format!(
            "this crate promises Rust {promised}, which this machine does not have: run \
             `rustup toolchain install {promised}`"
        )
    })
}

/// The lowest installed toolchain that keeps the promise, by its full name: `+1.94` would need one
/// installed under exactly that name.
fn floor(promised: &str, listed: &str) -> Option<String> {
    listed
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter_map(|name| Some((satisfies(channel(name), promised)?, name.to_string())))
        .min()
        .map(|(_, name)| name)
}

/// The release a toolchain name begins with: `1.94.1-x86_64-unknown-linux-gnu` is `1.94.1`, and
/// `nightly-2026-01-01-…` is `nightly`, which satisfies no numbered promise.
fn channel(name: &str) -> &str {
    name.split('-').next().unwrap_or(name)
}

/// The patch number of a release that keeps the promise, for picking the lowest. `1.94` is kept by
/// every `1.94.x`; `1.94.1` only by itself.
fn satisfies(channel: &str, promised: &str) -> Option<u64> {
    let want: Vec<&str> = promised.split('.').collect();
    let have: Vec<&str> = channel.split('.').collect();
    if !have.starts_with(&want) {
        return None;
    }
    Some(
        have.get(2)
            .and_then(|patch| patch.parse().ok())
            .unwrap_or(0),
    )
}

fn read_msrv(out: &exec::Output, version: &str, root: &Path) -> Result<Outcome, String> {
    if let Some(fix) = missing_toolchain(&out.stderr) {
        return Err(format!(
            "this crate promises Rust {version}, which this machine does not have: {fix}"
        ));
    }
    if let Some((package, wants)) = out_of_reach(&out.stderr) {
        let said =
            format!("needs Rust {wants}, past the {version} this crate promises in its manifest");
        return Ok(Outcome::failed(vec![
            Finding::at(crate::project::MANIFEST, &said).item(&package),
        ]));
    }
    Ok(verdict(out, root))
}

/// The dependency that will not build on the promised Rust, and the version it wants. cargo says
/// "rustc 1.94.1 is not supported by the following package: sysinfo@0.39.6 requires rustc 1.95".
#[must_use]
fn out_of_reach(stderr: &str) -> Option<(String, String)> {
    let said = stderr
        .lines()
        .map(str::trim)
        .find(|line| line.contains("is not supported by the following package"))?;
    let named = said.split("package:").nth(1)?.trim();
    let (package, wants) = named.split_once(" requires rustc ")?;
    Some((
        package.trim_end_matches(':').trim().to_string(),
        wants.trim_end_matches('.').trim().to_string(),
    ))
}

/// The fix for a toolchain rustup does not hold, from its `help:` line where it prints one.
fn missing_toolchain(stderr: &str) -> Option<String> {
    stderr
        .contains("is not installed")
        .then(|| match rustup_help(stderr) {
            Some(command) => format!("run `{command}`"),
            None => "install it with `rustup toolchain install`".to_string(),
        })
}

/// `help: run `rustup toolchain install 1.85-x86_64-unknown-linux-gnu` to install it`.
fn rustup_help(stderr: &str) -> Option<String> {
    stderr.lines().map(str::trim).find_map(|line| {
        let rest = line.strip_prefix("help: run `")?;
        let (command, _) = rest.split_once('`')?;
        Some(command.to_string())
    })
}

/// `rust-version` from `[package]`, or from `[workspace.package]` where the member inherits it.
/// Hand-read rather than parsed: chock takes no TOML dependency.
#[must_use]
pub fn rust_version(manifest: &str) -> Option<String> {
    let mut section = "";
    let (mut package, mut workspace) = (None, None);
    for raw in manifest.lines() {
        let line = without_comment(raw.trim());
        if line.starts_with('[') {
            section = line;
            continue;
        }
        let held = match section {
            "[package]" => &mut package,
            // `[workspace] package.rust-version = …` is the dotted spelling of the table below it.
            "[workspace]" => match line.strip_prefix("package.") {
                Some(_) => &mut workspace,
                None => continue,
            },
            "[workspace.package]" => &mut workspace,
            _ => continue,
        };
        let key = line.trim_prefix("package.");
        if held.is_none() {
            *held = declared_version(key);
        }
    }
    // A member's own literal wins; either spelling of inheritance declares none of its own.
    package.or(workspace)
}

/// Everything before an unquoted `#`, so `rust-version = "1.85"  # MSRV` reads as `1.85`.
fn without_comment(line: &str) -> &str {
    let mut quoted = false;
    for (at, byte) in line.bytes().enumerate() {
        match byte {
            b'"' => quoted = !quoted,
            b'#' if !quoted => return line.get(..at).unwrap_or(line).trim_end(),
            _ => {}
        }
    }
    line
}

/// The literal on a `rust-version` line, if it carries one. Both `rust-version.workspace = true`
/// and `rust-version = { workspace = true }` name no version of their own.
fn declared_version(line: &str) -> Option<String> {
    let value = line.strip_prefix("rust-version")?.trim_start();
    let value = value.strip_prefix('=')?.trim();
    if value.starts_with('{') {
        return None;
    }
    let value = value.trim_matches('"').trim_matches('\'');
    (!value.is_empty()).then(|| value.to_string())
}

#[cfg(test)]
mod tests {
    use super::suite::*;
    use super::*;
    use crate::gates::testing::{FIXTURE, assert_rendered, ran, root};

    /// Every gate this file defines, so a test can hold them all to the same rules.
    fn all() -> [&'static Gate; 14] {
        [
            &ACL,
            &TEST,
            &LINT,
            &FMT,
            &DOC,
            &DEPS,
            &SORT,
            &UNUSED,
            &TYPOS,
            &MSRV,
            &IDEMPOTENT,
            &MUTEST,
            &UNUSED_DEEP,
            &BSIZE,
        ]
    }

    /// `lint` formats, then runs clippy, on a real crate; a clean one passes both, and `fmt` names
    /// the file of one that rustfmt would change.
    #[test]
    #[cfg_attr(any(miri, mutest), ignore = "Miri and CI mutest cannot start cargo")]
    fn a_clean_crate_passes_formatting_and_clippy_and_an_unformatted_one_names_its_file() {
        let dir = crate::gates::testing::one_crate("lint-clean", "pub fn f() {}\n");
        let outcome = lint(&Ctx::at(&dir));
        assert!(outcome.as_ref().is_ok_and(|it| it.passed), "{outcome:?}");
        let messy = crate::gates::testing::one_crate("lint-messy", "pub fn f(){}\n");
        let found = fmt(&Ctx::at(&messy)).map(|outcome| outcome.findings);
        assert_eq!(found, Ok(vec![Finding::at("src/lib.rs", UNFORMATTED)]));
    }

    #[test]
    fn acl_receives_named_features_and_refuses_scopes_its_tool_cannot_express() {
        let base = ["acl", "--no-ui", "--quiet", "--fail-on-warnings"];
        assert_eq!(acl_args(&[]).unwrap(), base);
        let features = ["--features".to_string(), "testkit".to_string()];
        assert_eq!(
            acl_args(&features).unwrap(),
            [&base[..], &["--features", "testkit"]].concat()
        );
        for flag in ["--all-features", "--no-default-features"] {
            assert!(
                acl_args(&[flag.to_string()])
                    .unwrap_err()
                    .contains("cannot honor")
            );
        }
    }

    /// Each span is read as a navigable finding: rustc's shape, codespan's (real cargo-deny 0.20.2
    /// output) with the rule or advisory someone would search for, every span, and a `./` path.
    #[test]
    fn each_span_becomes_a_navigable_finding() {
        let rustc = "warning: length comparison to zero\n  --> /w/proj/src/a.rs:7:8\n";
        let codespan = "warning[license-not-encountered]: license was not encountered\n   \u{250c}\u{2500} /w/proj/deny.toml:13:6\n   \u{2502}\n";
        let advisory = "error[vulnerability]: a crate has a known vulnerability\n   \u{250c}\u{2500} /w/proj/Cargo.lock:42:1\n";
        let two = "error: one\n --> /w/proj/a.rs:1:1\nerror: two\n --> /w/proj/b.rs:2:1\n";
        let cases: [(&str, &[&str]); 5] = [
            (rustc, &["src/a.rs:7: length comparison to zero"]),
            (
                codespan,
                &["deny.toml:13: license-not-encountered: license was not encountered"],
            ),
            (
                advisory,
                &["Cargo.lock:42: vulnerability: a crate has a known vulnerability"],
            ),
            (two, &["a.rs:1: one", "b.rs:2: two"]),
            ("error: typo\n  --> ./src/a.rs:3:9\n", &["src/a.rs:3: typo"]),
        ];
        for (text, said) in cases {
            assert_eq!(Finding::rendered(&spans(text, root())), said, "{text}");
        }
    }

    /// A note or a help line, a span whose line is no number, and output with no span at all name
    /// no finding: a line is skipped rather than guessed.
    #[test]
    fn output_with_no_span_to_read_yields_no_findings() {
        let note = "note[something]: for more information\n   \u{250c}\u{2500} /w/proj/a.rs:1:1\n";
        for text in [
            note,
            "error: x\n --> src/a.rs:nine:1\n",
            "everything is fine\n",
        ] {
            assert_eq!(spans(text, root()), vec![], "{text}");
        }
    }

    #[test]
    fn a_tool_that_exited_clean_with_nothing_to_say_passes_silently() {
        let out = exec::Output::of(Some(0), "", "advisories ok\n");
        assert_eq!(verdict(&out, root()), Outcome::passed());
    }

    /// Each run passes only on a clean exit, and names each advisory, span, failed test and
    /// measure that got worse once, though both streams name it.
    #[test]
    fn a_run_is_judged_by_its_exit_and_names_each_thing_it_found_once() {
        type Reader = fn(&exec::Output) -> Outcome;
        type Case<'a> = (Reader, i32, (&'a str, &'a str), &'a [&'a str]);
        let tool: Reader = |out| verdict(out, root());
        let suite: Reader = |out| read_suite(out, root());
        let msrv: Reader = |out| read_msrv(out, "1.64", root()).unwrap();
        let advisory =
            "warning[unmaintained]: crate is unmaintained\n  ┌─ /w/proj/Cargo.lock:12:1\n";
        let streams = (
            "error: b\n --> /w/proj/b.rs:2:1\n",
            "error: a\n --> /w/proj/a.rs:1:1\n",
        );
        let walkdir = "        FAIL [   0.004s] walkdir tests::recursive::empty_follow\n";
        let failed = "        FAIL [   0.004s] chock a_rule_that_holds\n";
        let worse = "worse sparse 122 -> 130\nworse dead_items 0 -> 2\n";
        let once = "worse sparse 1 -> 2\n";
        let twice = "worse sparse 1 -> 2\nError: 1 measure(s) got worse\n";
        let unresolved = "error[E0432]: unresolved import\n --> /w/proj/src/a.rs:3:5\n";
        let unstable = "error[E0658]: let...else is unstable\n --> /w/proj/src/a.rs:9:5\n";
        let cases: [Case<'_>; 8] = [
            (
                tool,
                0,
                ("", advisory),
                &["Cargo.lock:12: unmaintained: crate is unmaintained"],
            ),
            (tool, 101, streams, &["a.rs:1: a", "b.rs:2: b"]),
            (
                suite,
                100,
                (walkdir, walkdir),
                &["walkdir tests::recursive::empty_follow: this test failed"],
            ),
            (
                suite,
                100,
                (failed, ""),
                &["chock a_rule_that_holds: this test failed"],
            ),
            (
                suite,
                1,
                (worse, "Error: 2 measure(s) got worse\n"),
                &[
                    "dead_items: got worse: 0 to 2",
                    "sparse: got worse: 122 to 130",
                ],
            ),
            (suite, 1, (once, twice), &["sparse: got worse: 1 to 2"]),
            (
                suite,
                101,
                ("", unresolved),
                &["src/a.rs:3: E0432: unresolved import"],
            ),
            (
                msrv,
                101,
                ("", unstable),
                &["src/a.rs:9: E0658: let...else is unstable"],
            ),
        ];
        for (read, code, (stdout, stderr), names) in cases {
            let outcome = read(&crate::gates::testing::said(code, stdout, stderr));
            assert_eq!(outcome.passed, code == 0, "{stdout}{stderr}");
            assert_eq!(said(&outcome), names, "{stdout}{stderr}");
        }
    }

    #[test]
    fn a_failure_is_explained_by_its_errors_and_never_by_a_warning_beside_them() {
        let warned =
            "warning: unused workspace dependency `thiserror`\n --> /w/proj/Cargo.toml:9:1\n";
        let died = exec::Output::of(
            Some(101),
            "",
            &format!("{warned}error: failed to run custom build command for `glib-sys`\n"),
        );
        assert_eq!(verdict(&died, root()).findings, Vec::new());
        let erred = exec::Output {
            stderr: format!("{warned}error[E0425]: cannot find value\n --> /w/proj/a.rs:3:5\n"),
            ..died.clone()
        };
        let pointed: Vec<String> = Finding::rendered(&verdict(&erred, root()).findings);
        assert_eq!(pointed, ["a.rs:3: E0425: cannot find value"]);
        let passed = exec::Output {
            code: Some(0),
            ..died
        };
        let noted: Vec<String> = Finding::rendered(&verdict(&passed, root()).findings);
        assert_eq!(
            noted,
            ["Cargo.toml:9: unused workspace dependency `thiserror`"]
        );
    }

    /// The oldest stable Rust gets the flags it takes, where a nightly's `-Z` shows the rest are
    /// for a nightly; flags with no `-Z` stay cargo's own.
    #[test]
    fn the_promise_is_checked_without_the_flags_only_a_nightly_takes() {
        let (names, flags) = target_flags(
            "wasm32-unknown-unknown\nx86_64-unknown-linux-gnu\n",
            "-C\x1fopt-level=1",
        );
        let wasm = "CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS";
        assert_eq!(
            (names.first().map(String::as_str), flags.as_str()),
            (Some(wasm), "-C opt-level=1")
        );
        assert_eq!(
            target_flags("", "").1,
            "--cfg=chock_msrv",
            "an empty value would not replace them"
        );
        let words = |line: &str| line.split(' ').map(str::to_string).collect::<Vec<_>>();
        let nightly = words(
            "-Zunstable-options --jobs-frontend=8 -C opt-level=1 --cfg=tokio -Z threads=8 -Dwarnings",
        );
        let kept = stable_only(nightly).unwrap();
        assert_eq!(
            kept.split('\x1f').collect::<Vec<_>>(),
            ["-C", "opt-level=1", "--cfg=tokio", "-Dwarnings"]
        );
        assert_eq!(stable_only(words("-Zthreads=8")).as_deref(), Some(""));
        assert_eq!(stable_only(words("-C target-cpu=native")), None);
    }

    /// The suite, the deep check of unused dependencies and the build on the oldest Rust.
    #[test]
    fn a_suite_or_a_build_that_passed_is_a_pass_with_nothing_to_point_at() {
        let out = ran("", Some(0));
        assert_eq!(read_suite(&out, root()), Outcome::passed());
        assert_eq!(read_deep(&out, root()).unwrap(), Outcome::passed());
        assert_eq!(read_msrv(&out, "1.85", root()).unwrap(), Outcome::passed());
    }

    #[test]
    fn a_missing_toolchain_is_told_from_a_compile_error_and_names_how_to_install() {
        let named = "error: toolchain '1.61-x86_64-unknown-linux-gnu' is not installed\n\
                     help: run `rustup toolchain install 1.61-x86_64-unknown-linux-gnu` to install it\n";
        for (stderr, want) in [
            (
                named,
                Some("run `rustup toolchain install 1.61-x86_64-unknown-linux-gnu`"),
            ),
            (
                "error: toolchain '1.61' is not installed\n",
                Some("install it with `rustup toolchain install`"),
            ),
            ("error[E0432]: unresolved import\n --> src/a.rs:1:5\n", None),
        ] {
            assert_eq!(missing_toolchain(stderr).as_deref(), want, "{stderr}");
        }
    }

    #[test]
    fn an_error_is_told_from_a_warning_where_the_tool_said_which() {
        assert!(note("error[E0425]: cannot find value").unwrap().error);
        assert!(!note("warning: unused import").unwrap().error);
        let both = "warning: w\n --> /w/proj/a.rs:1:1\nerror: e\n --> /w/proj/b.rs:2:1\n";
        let rendered = Finding::rendered(&errors(both, root()));
        assert_eq!(rendered, ["b.rs:2: e"]);
    }

    /// The flags come from the environment first, then from the project's cargo config.
    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn the_flags_cargo_would_pass_come_from_the_environment_or_the_config() {
        let config = "[build]\nrustflags = [\"-Zthreads=8\", \"-Cdebuginfo=0\"]\n";
        let dir = crate::testdir::tree("rustflags", &[(".cargo/config.toml", config)]);
        let owned =
            |flags: &[&str]| Some(flags.iter().map(ToString::to_string).collect::<Vec<_>>());
        assert_eq!(
            configured_rustflags(&dir, &|_| None),
            owned(&["-Zthreads=8", "-Cdebuginfo=0"])
        );
        let set = |wanted: &'static str, value: &'static str| {
            move |name: &str| (name == wanted).then(|| value.to_string())
        };
        assert_eq!(
            configured_rustflags(&dir, &set("RUSTFLAGS", "-Zx -Cy")),
            owned(&["-Zx", "-Cy"])
        );
        let encoded = set("CARGO_ENCODED_RUSTFLAGS", "-Za\x1f-C b");
        assert_eq!(
            configured_rustflags(&dir, &encoded),
            owned(&["-Za", "-C b"])
        );
        // One string is split as cargo splits it, and a value of no other shape gives no flags.
        for (written, read) in [("\"-Za -Cb\"", owned(&["-Za", "-Cb"])), ("1", None)] {
            let config = format!("[build]\nrustflags = {written}\n");
            let dir = crate::testdir::tree("rustflags-shape", &[(".cargo/config.toml", &config)]);
            assert_eq!(configured_rustflags(&dir, &|_| None), read, "{written}");
        }
    }

    /// The promise is the package's own `rust-version`, or, in the common workspace layout, the
    /// root's that it inherits; another table, a comment or a dotted key changes nothing.
    #[test]
    fn the_declared_msrv_is_read_from_the_package_table() {
        let none = [
            "[package]\nname = \"x\"\n\n[dependencies.foo]\nrust-version = \"1.60\"\n",
            "[package]\nrust-version = { workspace = true }\n",
            "[package]\nname = \"x\"\n",
        ];
        let at_1_85 = [
            "[package]\nname = \"x\"\nrust-version = \"1.85\"\n",
            "[workspace]\nmembers = [\"a\"]\n\n[package]\nname = \"x\"\nrust-version = \"1.85\"\n",
            "[package]\nname = \"x\"\nrust-version.workspace = true\n\n[workspace.package]\nrust-version = \"1.85\"\n",
            "[workspace.package]\nrust-version = \"1.85\"\n\n[package]\nrust-version.workspace = true\nname = \"x\"\n",
            "[package]\nrust-version = \"1.85\"  # MSRV\n",
            "[workspace.package]\nrust-version = \"1.85\"\n[package]\nrust-version = { workspace = true }\n",
            "[dependencies]\nserde = \"1\"\n\n[package]\nrust-version = \"1.85\"\n",
            "[workspace.package]\nrust-version = \"1.80\"\n\n[package]\nrust-version = \"1.85\"\n",
        ];
        let dotted = "[workspace]\nmembers = []\npackage.rust-version = \"1.83\"\n";
        let promised = none.map(|it| (it, None)).into_iter();
        let cases = promised.chain(at_1_85.map(|it| (it, Some("1.85"))));
        for (manifest, promise) in cases.chain([(dotted, Some("1.83"))]) {
            assert_eq!(rust_version(manifest).as_deref(), promise, "{manifest}");
        }
    }

    /// nextest's real status lines.
    #[test]
    fn every_test_nextest_failed_is_named() {
        let out = "        FAIL [   0.005s] chock lock::tests::a_lock_is_taken\n\
                   \u{1b}[31m     TIMEOUT [  60.000s]\u{1b}[0m chock slow::hangs\n\
                           PASS [   0.001s] chock other::fine\n\
                      FLAKY 2/2 [   2.000s] chock retried::eventually_passed\n";
        assert_eq!(
            named(&failing_tests(&ran(out, Some(100)))),
            ["chock lock::tests::a_lock_is_taken", "chock slow::hangs"]
        );
    }

    fn named(tests: &BTreeSet<String>) -> Vec<&str> {
        tests.iter().map(String::as_str).collect()
    }

    /// As `cargo test` prints it under a runner of the project's own: seed's `just unit`.
    const LIBTEST: &str = "running 3 tests\n\
                           test zz_probe::the_gate_can_fail ... FAILED\n\
                           test other::fine ... ok\n\
                           test spawns::a_child ... the child wrote this\nFAILED\n\n\
                           failures:\n\n\
                           ---- spawns::a_child stdout ----\n\
                           thread 'spawns::a_child' panicked at src/lib.rs:9:5:\n\
                           the child exited with 3\n\
                           note: run with `RUST_BACKTRACE=1` to display a backtrace\n\n\
                           test result: FAILED. 1 passed; 2 failed; 0 ignored\n";

    #[test]
    fn a_test_that_libtest_failed_is_named_by_its_verdict_line_or_its_output_header() {
        assert_eq!(
            named(&failing_tests(&ran(LIBTEST, Some(101)))),
            ["spawns::a_child", "zz_probe::the_gate_can_fail"]
        );
        let on_stderr =
            exec::Output::of(Some(101), "", "\u{1b}[31mtest a::b ... FAILED\u{1b}[0m\n");
        assert_eq!(named(&failing_tests(&on_stderr)), ["a::b"]);
        assert_eq!(libtest_failure("test a::b ... ok"), None);
        assert_eq!(libtest_failure("---- a::b stderr ----"), None);
    }

    /// The false red this answers: seed's failing unit test read as a suite that could not run.
    #[test]
    fn a_suite_that_libtest_failed_trips_and_names_each_test() {
        assert_eq!(
            said(&read_suite(&ran(LIBTEST, Some(101)), root())),
            [
                "spawns::a_child: this test failed: panicked at src/lib.rs:9:5: the child exited \
                 with 3",
                "zz_probe::the_gate_can_fail: this test failed"
            ]
        );
    }

    /// seed's request: the reason a test failed, with no second run to read it.
    #[test]
    fn a_failed_test_is_named_with_what_its_panic_said() {
        let out = "        FAIL [   0.005s] chock db::tests::opens\n\
                   --- STDERR:              chock db::tests::opens ---\n\
                   \x20   thread 'db::tests::opens' panicked at src/db.rs:12:9:\n\
                   \x20   assertion `left == right` failed\n\
                   \x20     left: 1\n\
                   \x20    right: 2\n\
                   note: run with `RUST_BACKTRACE=1` to display a backtrace\n\
                   \x20       FAIL [   0.001s] chock old::style\n\
                   thread 'old::style' panicked at 'gone', src/old.rs:3:5\n";
        assert_eq!(
            said(&read_suite(&ran(out, Some(100)), root())),
            [
                "chock db::tests::opens: this test failed: panicked at src/db.rs:12:9: assertion \
                 `left == right` failed left: 1 right: 2",
                "chock old::style: this test failed: panicked at 'gone', src/old.rs:3:5",
            ]
        );
        let long = format!(
            "thread 'big' panicked at src/a.rs:1:1:\n{}\n",
            "x".repeat(400)
        );
        let quoted = failure(&ran(&long, Some(101)), "big", "this test failed");
        let place = "panicked at src/a.rs:1:1: ";
        let kept = "x".repeat(PANIC_CHARS - place.len());
        assert_eq!(quoted, format!("this test failed: {place}{kept}…"));
    }

    /// mutest-rs's UI harness prints its diff under the `... FAILED` line, and no panic.
    #[test]
    fn a_failure_with_no_panic_quotes_what_its_harness_printed_under_it() {
        let out = "test ui/a ... FAILED\n    exited with code 1\nstderr:\n- left\n+ right\n\n\
                   test ui/b ... ok\n";
        let quoted = failure(&ran(out, Some(101)), "ui/a", "this test failed");
        let under = "    exited with code 1\nstderr:\n- left\n+ right";
        assert_eq!(quoted, format!("this test failed\n{under}"));
        assert_eq!(failure(&ran(out, Some(101)), "ui/b", "x"), "x");
    }

    /// nextest prints what a failed test wrote, and libtest's verdict line is in it.
    #[test]
    fn a_test_that_nextest_named_is_not_named_again_from_its_own_output() {
        let out = "        FAIL [   0.005s] chock lock::tests::a_lock_is_taken\n\
                   --- STDOUT:              chock lock::tests::a_lock_is_taken ---\n\
                   test lock::tests::a_lock_is_taken ... FAILED\n";
        assert_eq!(
            named(&failing_tests(&ran(out, Some(100)))),
            ["chock lock::tests::a_lock_is_taken"]
        );
    }

    /// A summary line carries a duration in the same brackets and names no test.
    #[test]
    fn a_line_that_names_no_test_is_not_a_failure() {
        assert_eq!(failed_test("     Summary [  15.750s] 8/10 tests run"), None);
        assert_eq!(failed_test("        FAIL [   0.005s] "), None);
        assert_eq!(failed_test("nothing here"), None);
    }

    /// As nextest 0.9.146 prints it: the count changes from run to run, and the name does not.
    #[test]
    fn the_progress_count_before_a_test_is_not_part_of_its_name() {
        let line = "        FAIL [   2.319s] (  12/1783) chock cli::args::tests::one";
        assert_eq!(
            failed_test(line).as_deref(),
            Some("chock cli::args::tests::one")
        );
        let out = exec::Output::of(
            Some(100),
            "",
            "     TIMEOUT [ 300.004s] (1783/1783) chock slow::hangs\n",
        );
        assert_eq!(
            timed_out_tests(&out).into_iter().collect::<Vec<_>>(),
            ["chock slow::hangs"]
        );
        assert_eq!(uncounted("(not a count) x"), "(not a count) x");
        assert_eq!(uncounted("(12/1783 x"), "(12/1783 x");
    }

    /// The deep check drops an entry that only turns on features, and passes once none is left.
    #[test]
    fn a_deep_finding_on_an_entry_that_only_turns_on_features_is_dropped() {
        let json = r#"{"success":false,"unused_deps":{"p 0.1.0 (path+file:///w)":
            {"manifest_path":"/w/Cargo.toml","normal":["proc-macro2","itoa"],"development":[],
             "build":[]}},"note":null}"#;
        let found = read_udeps(json, Path::new("/w")).unwrap();
        let unified = BTreeSet::from(["Cargo.toml#proc-macro2".to_string()]);
        let left = without_unified(found.clone(), &unified);
        assert!(!left.passed);
        assert_eq!(crate::gates::testing::items(&left.findings), ["itoa"]);
        let both = BTreeSet::from([
            "Cargo.toml#proc-macro2".to_string(),
            "Cargo.toml#itoa".to_string(),
        ]);
        assert_eq!(without_unified(found, &both), Outcome::passed());
    }

    /// The shape `--output json` prints, from cargo-udeps 0.1.61's own `Outcome`; a run that named
    /// nothing could not run.
    #[test]
    fn a_deep_unused_dependency_names_the_table_that_declares_it() {
        let json = r#"{"success":false,"unused_deps":{"p 0.1.0 (path+file:///w)":
            {"manifest_path":"/w/Cargo.toml","normal":["serde"],"development":["tempfile"],
             "build":[]}},"note":null}"#;
        let Outcome {
            passed, findings, ..
        } = read_udeps(json, Path::new("/w")).unwrap();
        assert!(!passed);
        assert_eq!(
            Finding::rendered(&findings),
            [
                "Cargo.toml: serde: nothing compiled from this crate uses this dependencies entry",
                "Cargo.toml: tempfile: nothing compiled from this crate uses this dev-dependencies entry"
            ]
        );
        let empty = r#"{"success":true,"unused_deps":{},"note":null}"#;
        assert!(read_udeps(empty, Path::new("/w")).is_err());
        assert!(read_udeps("not json", Path::new("/w")).is_err());
    }

    #[test]
    fn a_hash_inside_quotes_is_not_a_comment() {
        assert_eq!(without_comment("a = \"x#y\"  # why"), "a = \"x#y\"");
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn typos_is_not_started_when_its_rule_file_cannot_be_written() {
        let dir = crate::testdir::make("typos-no-rules");
        let run = |_: &[&str]| Err("typos ran with no rule file".to_string());
        let err = typos_with_rules(&[], &dir.join("none/rules.toml"), &run).unwrap_err();
        assert!(err.starts_with("typos rules: "), "{err}");
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn every_directory_chock_skips_is_named_to_typos_rather_than_left_to_gitignore() {
        let dir = crate::testdir::make("typos-rules");
        let rules = dir.join("rules.toml");
        let seen = std::cell::RefCell::new((Vec::new(), String::new()));
        let run = |argv: &[&str]| {
            let held = std::fs::read_to_string(&rules).unwrap();
            seen.replace((argv.iter().map(ToString::to_string).collect(), held));
            Ok(ran("", Some(0)))
        };
        typos_with_rules(&["target", "vendor"], &rules, &run).unwrap();
        let (asked, held): (Vec<String>, String) = seen.into_inner();
        assert_eq!(held, NOT_PROSE, "typos reads the rule while it runs");
        assert!(!rules.exists(), "the rule file outlived the run");
        assert_eq!(
            asked,
            [
                "--format",
                "json",
                "--config",
                &rules.to_string_lossy(),
                "--exclude",
                "**/target/**",
                "--exclude",
                "**/vendor/**",
                "--exclude",
                "**/lcov.info",
                "--exclude",
                "**/.chock/**"
            ]
        );
    }

    /// Per word and per place, under the path less its `./`: two words count apart, so fixing one
    /// lowers the count; one word twice counts twice; and a line of another shape is skipped.
    #[test]
    fn each_misspelling_counts_and_a_line_of_another_shape_is_skipped() {
        const DOTTED: &str = r#"{"type":"typo","path":"./src/a.rs","line_num":12,"typo":"teh","corrections":["the"]}"#;
        const WORD: &str = r#"{"type":"typo","path":"a.rs","line_num":1,"typo":"teh"}"#;
        const OTHER_WORD: &str = r#"{"type":"typo","path":"a.rs","line_num":9,"typo":"adn"}"#;
        const WORD_AGAIN: &str = r#"{"type":"typo","path":"a.rs","line_num":40,"typo":"teh"}"#;
        const OTHER_SHAPE: &str = r#"{"type":"error","message":"could not read a file"}"#;
        let cases = [
            ([WORD, OTHER_WORD], vec![("a.rs#adn", 1), ("a.rs#teh", 1)]),
            ([WORD, WORD_AGAIN], vec![("a.rs#teh", 2)]),
            ([OTHER_SHAPE, WORD], vec![("a.rs#teh", 1)]),
            ([DOTTED, OTHER_SHAPE], vec![("src/a.rs#teh", 1)]),
        ];
        for (lines, counted) in cases {
            let series = read_typos(&ran(&lines.join("\n"), Some(2))).unwrap();
            assert_eq!(crate::testdir::rows(&series), counted, "{lines:?}");
        }
    }

    /// Nothing misspelled measures nothing; a config typos cannot parse stops the gate rather than
    /// measuring zero.
    #[test]
    fn typos_measures_zero_only_where_it_ran() {
        assert_eq!(read_typos(&ran("", Some(0))).unwrap(), Series::new());
        let err = read_typos(&ran("", Some(78))).unwrap_err();
        assert_eq!(err, "typos could not run: it broke");
    }

    #[test]
    fn output_typos_had_cut_short_would_under_count_and_stops_the_gate() {
        let out =
            r#"{"type":"typo","path":"a.rs","line_num":1,"typo":"teh","corrections":["the"]}"#;
        let err = read_typos(&ran(out, Some(2)).cut_off()).unwrap_err();
        assert!(err.contains("more than chock keeps"), "{err}");
    }

    /// A failing runner is a failing suite, and not a gate that could not run.
    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn the_suite_is_started_by_the_command_the_project_named() {
        for (command, passes) in [("true", true), ("false", false)] {
            let mut ctx = ctx_here();
            ctx.runner.argv = vec![command.to_string()];
            assert_eq!(suite(&ctx, "test").unwrap().success(), passes, "{command}");
        }
    }

    /// Falling back to a default would run something the project did not ask for.
    #[test]
    fn a_runner_naming_no_command_stops_the_gate() {
        let mut ctx = ctx_here();
        ctx.runner.argv = Vec::new();
        assert_eq!(
            suite(&ctx, "test").unwrap_err(),
            "the configured `runner` names no command"
        );
    }

    fn ctx_here() -> Ctx {
        Ctx::at(Path::new("."))
    }

    #[test]
    fn a_line_naming_no_movement_is_not_read_as_a_measure() {
        assert_eq!(worse("worse things have happened"), None);
        assert_eq!(worse("worse sparse"), None);
        assert!(worse("worse sparse 1 -> 2").is_some());
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn the_deep_check_reads_the_resolved_graph_only_for_a_finding() {
        let clean = ran("", Some(0));
        assert_eq!(deep_findings(&clean, root()).unwrap(), Outcome::passed());
        let mut broke = ran("", Some(101));
        broke.stderr = "error[E0433]: failed to resolve".to_string();
        let left = deep_findings(&broke, root()).unwrap().findings;
        assert_eq!(left, Vec::<Finding>::new());
        let json = r#"{"success":false,"unused_deps":{"p 0.1.0 (path+file:///w/proj)":
            {"manifest_path":"/w/proj/Cargo.toml","normal":["itoa"],"development":[],
             "build":[]}},"note":null}"#;
        // `/w/proj` holds no project, so the graph cannot be read and the finding is not dropped.
        assert!(deep_findings(&ran(json, Some(1)), root()).is_err());
    }

    /// The check asks rustup for the toolchain that keeps the promise, then runs cargo on it with
    /// rustup's installs off and a nightly's flags cut to stable ones; a clean check passes.
    #[test]
    fn the_promise_is_checked_on_the_installed_toolchain_that_keeps_it() {
        let toolchain = "1.85.0-x86_64-unknown-linux-gnu";
        let start =
            |program: &str, args: &[&str], _: &Path, env: &[(&str, &str)]| -> Result<_, _> {
                let rustup = program == "rustup";
                if !rustup {
                    assert_eq!(args.first(), Some(&format!("+{toolchain}").as_str()));
                    assert!(env.contains(&("RUSTUP_AUTO_INSTALL", "0")), "{env:?}");
                    assert!(
                        env.contains(&("CARGO_ENCODED_RUSTFLAGS", "--cfg\x1fmine")),
                        "{env:?}"
                    );
                }
                Ok(exec::Output::of(
                    Some(0),
                    if rustup { toolchain } else { "" },
                    "",
                ))
            };
        let flags = "-Zshare-generics\x1f--cfg\x1fmine";
        let read = |name: &str| (name == "CARGO_ENCODED_RUSTFLAGS").then(|| flags.to_string());
        let promise = promised(&Ctx::at(root()), "1.85", &start, &read);
        assert_eq!(promise, Ok(Outcome::passed()));
    }

    /// The deep check of a real crate with no dependency finds none, whether or not this machine
    /// holds the nightly and cargo-udeps; a finding in a real tree is kept where cargo unifies none.
    #[test]
    #[cfg_attr(any(miri, mutest), ignore = "Miri and CI mutest cannot start cargo")]
    fn the_deep_check_of_a_real_tree_keeps_what_cargo_does_not_unify() {
        let tree = crate::gates::testing::one_crate("tools-deep", "");
        let found = unused_deep(&Ctx::at(&tree)).map(|outcome| outcome.findings);
        assert_eq!(found, Ok(Vec::new()));
        let json = r#"{"success":false,"unused_deps":{"fixture 0.0.0":{"manifest_path":"Cargo.toml",
            "normal":["itoa"]}},"note":null}"#;
        let kept = deep_findings(&ran(json, Some(1)), &tree).unwrap();
        assert_eq!(crate::gates::testing::items(&kept.findings), ["itoa"]);
    }

    /// The msrv gate reads the promise from Cargo.toml, refuses a crate that makes none, names a
    /// release no installed toolchain keeps, and checks on one that keeps it.
    #[test]
    #[cfg_attr(any(miri, mutest), ignore = "Miri and CI mutest cannot start cargo")]
    fn the_msrv_gate_reads_the_promise_and_finds_the_toolchain_that_keeps_it() {
        let empty = crate::testdir::make("tools-msrv-none");
        let unread = msrv(&Ctx::at(&empty)).unwrap_err();
        assert!(unread.starts_with("cannot read Cargo.toml"), "{unread}");
        let promise = |version: Option<&str>| {
            let said = version.map(|version| format!("rust-version = \"{version}\"\n"));
            let manifest = format!("{FIXTURE}{}", said.unwrap_or_default());
            let lock = "version = 3\n\n[[package]]\nname = \"fixture\"\nversion = \"0.0.0\"\n";
            let lib = ("src/lib.rs", "");
            let files = [("Cargo.toml", &*manifest), ("Cargo.lock", lock), lib];
            msrv(&Ctx::at(&crate::testdir::tree("tools-msrv", &files)))
        };
        assert_eq!(promise(None).unwrap_err(), NO_MSRV);
        let missing = "this crate promises Rust 0.1, which this machine does not have: run \
                       `rustup toolchain install 0.1`";
        assert_eq!(promise(Some("0.1")).unwrap_err(), missing);
        let listed = exec::run("rustup", &["toolchain", "list"], &empty).map(|out| out.stdout);
        let listed = listed.unwrap_or_default();
        let numbered = |line: &&str| line.starts_with(|c: char| c.is_ascii_digit());
        if let Some(line) = listed.lines().find(numbered) {
            let version = line.split('-').next().unwrap_or(line);
            let kept = format!("{:?}", promise(Some(version)));
            assert!(!kept.contains("does not have"), "{version}: {kept}");
        }
    }

    #[test]
    fn output_udeps_had_cut_short_stops_the_deep_check() {
        crate::gates::testing::refuses_cut_off("{}", |out| read_deep(out, root()));
    }

    #[test]
    fn a_dependency_past_the_promised_rust_is_named_rather_than_left_in_the_tail() {
        let said = "error: rustc 1.94.1 is not supported by the following package: \
                    sysinfo@0.39.6 requires rustc 1.95";
        assert_eq!(
            out_of_reach(said),
            Some(("sysinfo@0.39.6".to_string(), "1.95".to_string()))
        );
        let out = exec::Output::of(Some(101), "", said);
        let outcome = read_msrv(&out, "1.94", root()).unwrap();
        assert!(!outcome.passed);
        assert_rendered(
            &outcome.findings,
            &[
                "Cargo.toml: sysinfo@0.39.6: needs Rust 1.95, past the 1.94 this crate promises in \
               its manifest",
            ],
        );
        // A build that failed for another reason is not this one.
        assert_eq!(out_of_reach("error[E0433]: failed to resolve"), None);
    }

    #[test]
    fn a_udeps_that_could_not_build_carries_its_reason_rather_than_a_parse_error() {
        let nope = "error[E0433]: failed to resolve: use of undeclared crate `nope`";
        let outcome = read_deep(&exec::Output::of(Some(101), "", nope), root()).unwrap();
        assert!(!outcome.passed);
        assert!(outcome.findings.is_empty(), "{:?}", outcome.findings);
        // Carried so `run` can quote it in the reason it could not run.
        let said = outcome.said.unwrap_or_default();
        assert!(said.contains("undeclared crate `nope`"), "{said}");
    }

    #[test]
    fn a_rustup_that_could_not_list_its_toolchains_is_named_rather_than_read_as_empty() {
        let broken = exec::Output::of(
            Some(1),
            "",
            "error: could not open the rustup home directory\n",
        );
        assert_eq!(
            tests_the_promise(&broken, "1.94").unwrap_err(),
            "rustup could not say which toolchains are installed: error: could not open the \
             rustup home directory"
        );
        let holds_none =
            exec::Output::of(Some(0), "stable-x86_64-unknown-linux-gnu (default)\n", "");
        assert_eq!(
            tests_the_promise(&holds_none, "1.94").unwrap_err(),
            "this crate promises Rust 1.94, which this machine does not have: run `rustup \
             toolchain install 1.94`"
        );
        let holds_it = exec::Output::of(Some(0), "1.94.1-x86_64-unknown-linux-gnu\n", "");
        assert_eq!(
            tests_the_promise(&holds_it, "1.94").unwrap(),
            "1.94.1-x86_64-unknown-linux-gnu"
        );
    }

    #[test]
    fn a_promise_naming_no_patch_is_kept_by_the_lowest_patch_release_installed() {
        let listed = "stable-x86_64-unknown-linux-gnu (default)\n\
                      1.94.1-x86_64-unknown-linux-gnu\n\
                      1.94.3-x86_64-unknown-linux-gnu\n\
                      nightly-x86_64-unknown-linux-gnu\n";
        assert_eq!(
            floor("1.94", listed),
            Some("1.94.1-x86_64-unknown-linux-gnu".to_string())
        );
        // The release itself, where rustup named it without a patch.
        assert_eq!(
            floor("1.85", "1.85-x86_64-unknown-linux-gnu\n"),
            Some("1.85-x86_64-unknown-linux-gnu".to_string())
        );
    }

    /// Checking with a later patch would prove a promise the crate did not make.
    #[test]
    fn a_promise_naming_a_patch_is_kept_by_that_release_and_no_later_one() {
        let listed = "1.94.1-x86_64-unknown-linux-gnu\n1.94.2-x86_64-unknown-linux-gnu\n";
        assert_eq!(
            floor("1.94.1", listed),
            Some("1.94.1-x86_64-unknown-linux-gnu".to_string())
        );
        assert_eq!(floor("1.94.4", listed), None);
        // `1.94` alone is `1.94.0`, which is older than the promise.
        assert_eq!(floor("1.94.1", "1.94-x86_64-unknown-linux-gnu\n"), None);
    }

    #[test]
    fn a_named_channel_keeps_no_numbered_promise() {
        let listed = "stable-x86_64-unknown-linux-gnu (default)\n\
                      nightly-2026-01-01-x86_64-unknown-linux-gnu\n\
                      1.9.0-x86_64-unknown-linux-gnu\n";
        assert_eq!(floor("1.94", listed), None);
    }

    #[test]
    fn a_missing_toolchain_stops_the_msrv_gate_and_names_the_version_promised() {
        let missing = "error: toolchain '1.85-x86_64-unknown-linux-gnu' is not installed\n\
                       help: run `rustup toolchain install 1.85` to install it\n";
        let err = read_msrv(&exec::Output::of(Some(1), "", missing), "1.85", root()).unwrap_err();
        let promised = "this crate promises Rust 1.85, which this machine does not have: \
                        run `rustup toolchain install 1.85`";
        assert_eq!(err, promised);
    }

    fn said(outcome: &Outcome) -> Vec<String> {
        Finding::rendered(&outcome.findings)
    }

    /// The false green this answers: a file to reformat ended `lint` before clippy ran.
    #[test]
    fn clippy_findings_follow_the_formatting_findings_and_never_wait_behind_them() {
        let unformatted = || Outcome::failed(vec![Finding::at("src/a.rs", UNFORMATTED)]);
        let reformat = format!("src/a.rs: {UNFORMATTED}");
        let clippy = Outcome::failed(vec![Finding::at("src/b.rs", "a needless clone")]);
        let found = "src/b.rs: a needless clone".to_string();
        for (case, lints, after) in [
            ("a finding", clippy.clone(), Some(found)),
            ("no finding", Outcome::passed(), None),
            (
                "nothing read",
                Outcome::failed(Vec::new()),
                Some(format!("clippy: {CLIPPY_UNREAD}")),
            ),
        ] {
            let both = linted(unformatted(), lints);
            let want: Vec<String> = std::iter::once(reformat.clone()).chain(after).collect();
            assert_eq!((both.passed, said(&both)), (false, want), "{case}");
        }
        assert_eq!(linted(Outcome::passed(), clippy.clone()), clippy);
    }

    #[test]
    fn every_tool_gate_names_how_to_rerun_itself() {
        for gate in all() {
            assert!(
                crate::run::rerun(gate.name).contains(gate.name),
                "{} rerun is wrong",
                gate.name
            );
        }
    }

    #[test]
    fn only_the_gates_counting_what_already_exists_hold_a_number() {
        for gate in all() {
            let ratchets = gate.counts_in().is_some();
            let counts = matches!(gate.name, "mutest" | "typos" | "sort" | "unused");
            assert_eq!(ratchets, counts, "{}", gate.name);
        }
    }

    #[test]
    fn the_slow_and_the_reporting_gates_are_kept_out_of_the_default_set() {
        assert_eq!(MUTEST.group, Group::OptIn);
        assert_eq!(UNUSED_DEEP.group, Group::OptIn);
        assert_eq!(BSIZE.group, Group::Instrument);
    }

    #[test]
    fn a_rustfmt_hunk_header_names_its_file_whichever_release_wrote_it() {
        assert_eq!(diffed_file("Diff in /w/src/a.rs:624:"), Some("/w/src/a.rs"));
        assert_eq!(
            diffed_file("Diff in /w/src/a.rs at line 624:"),
            Some("/w/src/a.rs")
        );
        assert_eq!(diffed_file("-  let x = 1;"), None);
        assert_eq!(diffed_file("Diff in /w/src/a.rs"), None);
    }

    /// A file with many hunks is named once, and a file outside the root is no finding, but one
    /// inside it or relative to it is.
    #[test]
    fn a_file_with_many_hunks_is_named_once() {
        for (out, files) in [
            (
                "Diff in /w/src/a.rs:3:\nDiff in /w/src/a.rs:99:\nDiff in /w/src/b.rs:7:\n",
                ["src/a.rs", "src/b.rs"],
            ),
            (
                "Diff in /o/x.rs:3:\nDiff in /w/src/a.rs:9:\nDiff in src/c.rs:1:\n",
                ["src/a.rs", "src/c.rs"],
            ),
        ] {
            let rendered = Finding::rendered(&unformatted(out, Path::new("/w")));
            assert_eq!(
                rendered,
                files.map(|file| format!("{file}: {UNFORMATTED}")),
                "{out}"
            );
        }
    }

    /// cargo fmt names a file by its canonical path: on Windows a `\\?\` one, elsewhere one through
    /// no link. The file is still the tree's own.
    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot make a directory")]
    fn a_file_named_by_its_canonical_path_is_inside_the_root() {
        let real = crate::testdir::tree("fmt-canonical", &[("src/lib.rs", "")]);
        let held = crate::testdir::make("fmt-link");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&*real, held.join("root")).unwrap();
        let root = if cfg!(unix) {
            held.join("root")
        } else {
            real.to_path_buf()
        };
        let printed = real.canonicalize().unwrap().join("src").join("lib.rs");
        assert_eq!(inside(&root, &printed).as_deref(), Some("src/lib.rs"));
        assert_eq!(inside(&root, &held.join("x.rs")), None);
    }

    /// seed's `cargo fmt --all` named only `../outpost`, a path dependency in another repository.
    #[test]
    fn hunks_only_in_another_repository_pass_unless_the_output_was_cut() {
        let elsewhere = ran("Diff in /o/x.rs:3:\n", Some(1));
        assert!(formatted(&elsewhere, Path::new("/w")).unwrap().passed);
        let cut = ran("Diff in /o/x.rs:3:\n", Some(1)).cut_off();
        let refused = formatted(&cut, Path::new("/w")).unwrap_err();
        assert!(
            refused.starts_with("cargo fmt named no file in this tree"),
            "{refused}"
        );
    }

    #[test]
    fn a_missing_rustfmt_could_not_run_rather_than_calling_the_code_unformatted() {
        let out = exec::Output::of(
            Some(1),
            "",
            "error: 'cargo-fmt' is not installed for the toolchain '1.98.1'\n",
        );
        let refused = formatted(&out, Path::new("/w")).unwrap_err();
        assert!(
            refused.contains("'cargo-fmt' is not installed"),
            "{refused}"
        );
    }

    /// A clean check passes in `cargo_run` before `formatted` reads anything.
    #[test]
    fn a_hunk_trips_formatting_at_the_file_it_names() {
        let hunk = exec::Output::of(Some(1), "Diff in /w/src/a.rs:3:\n", "");
        let tripped = formatted(&hunk, Path::new("/w")).unwrap();
        let rendered: Vec<String> = Finding::rendered(&tripped.findings);
        assert_eq!(rendered, vec![format!("src/a.rs: {UNFORMATTED}")]);
        assert!(!tripped.passed);
    }

    fn coloured(message: &str) -> exec::Output {
        exec::Output::of(
            Some(1),
            "",
            &format!("\u{1b}[0m\u{1b}[31merror: \u{1b}[0m{message}\n"),
        )
    }

    #[test]
    fn the_tests_that_failed_only_the_second_time_are_named() {
        let store = "ws db::tests::a_second_open_reuses_the_file";
        let dir = "ws fs::tests::a_scratch_dir_is_removed";
        let failed = |test: &str, took: &str| format!("        FAIL [   {took}s] {test}\n");
        let findings = twice(100, &failed(store, "0.005"), &failed(dir, "1.200"));
        assert_eq!(crate::gates::testing::items(&findings), [store, dir]);
    }

    /// What `failed_twice` makes of a second run that printed `stdout` and `stderr` and exited
    /// with `code`.
    fn twice(code: i32, stdout: &str, stderr: &str) -> Vec<Finding> {
        failed_twice(
            &exec::Output::of(Some(code), stdout, stderr),
            Path::new("/w"),
        )
    }

    /// A suite that leaves a file behind passes once and fails the second time in the same tree.
    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn a_suite_that_leaves_a_file_behind_fails_its_second_run_and_a_clean_one_passes_both() {
        let dir = crate::testdir::make("tools-idempotent");
        let run = |gate: fn(&Ctx) -> Result<Outcome, String>, argv: &[&str]| {
            let mut ctx = Ctx::at(&dir);
            ctx.runner.argv = argv.iter().map(|arg| (*arg).to_string()).collect();
            gate(&ctx)
        };
        let with = |argv: &[&str]| run(idempotent, argv);
        assert_eq!(run(test, &["true"]), Ok(Outcome::passed()));
        assert_eq!(with(&["true"]), Ok(Outcome::passed()));
        assert_eq!(
            with(&["false"]),
            Err("the suite fails on its first run, so a second says nothing".to_string())
        );
        let leaves = with(&["sh", "-c", "test ! -e left && touch left"]).unwrap();
        assert_eq!(
            said(&leaves),
            [
                "idempotent: the suite passed once and failed the second time in the same tree \
              (the whole output: target/test-scratch/chock/idempotent.txt)"
            ]
        );
    }

    /// A second run that stopped at the compiler is reported at the span, not as a failed suite.
    #[test]
    fn a_second_run_that_would_not_build_is_reported_at_the_span() {
        let unbuilt = "error[E0432]: unresolved import\n --> /w/src/a.rs:3:5\n";
        let rendered = Finding::rendered(&twice(101, "", unbuilt));
        assert_eq!(rendered, ["src/a.rs:3: E0432: unresolved import"]);
    }

    /// `run` reads a failure with no finding as could-not-run, so the last resort reports one.
    #[test]
    fn a_second_run_that_named_no_test_still_reports_that_it_failed() {
        let findings = twice(101, "==> unit\n\n==> e2e\n", "killed");
        assert_eq!(crate::gates::testing::items(&findings), vec!["idempotent"]);
        assert_eq!(
            findings.first().unwrap().message,
            "the suite passed once and failed the second time in the same tree; stdout ends: \
             ==> unit | ==> e2e; stderr ends: killed"
        );
    }

    #[test]
    fn a_tree_with_no_policy_file_could_not_run_rather_than_tripping() {
        for said in [
            "Config file `cackle.toml` not found",
            "Failed to open cackle.toml",
            "cackle.toml: No such file or directory",
        ] {
            let err = read_acl(&ran(said, Some(1))).unwrap_err();
            assert_eq!(
                err,
                "no cackle.toml, so no dependency is held to anything — write one with \
                 `cargo acl --no-ui --auto-accept-fixes`",
                "{said}"
            );
        }
    }

    #[test]
    fn a_dependency_reaching_past_its_permissions_is_reported_with_the_api_it_reached() {
        let out = ran(
            "ERROR: 'proc-macro2' uses disallowed API `process`\n\
             ERROR: 'proc-macro2' uses disallowed API `fs`\n",
            Some(255),
        );
        let found = read_acl(&out).unwrap();
        assert!(!found.passed);
        assert_rendered(
            &found.findings,
            &[
                "cackle.toml: 'proc-macro2' uses disallowed API `process`",
                "cackle.toml: 'proc-macro2' uses disallowed API `fs`",
            ],
        );
    }

    /// Only a failure to open the config itself reads as the config being absent; another file, a
    /// newer config and a refusal naming no package could not run either, and none is a pass.
    #[test]
    fn only_a_failure_to_open_the_config_itself_reads_as_the_config_being_absent() {
        for (said, absent) in [
            ("Error: Failed to open /x/cackle.toml: No such file", true),
            ("Error: Failed to open /x/lcov.info: No such file", false),
            ("Error: cackle.toml is version 3, which is newer", false),
            ("something went wrong\n", false),
        ] {
            let mut out = ran("", Some(255));
            out.stderr = said.to_string();
            let err = read_acl(&out).unwrap_err();
            assert_eq!(err.contains("no cackle.toml"), absent, "{said}: {err}");
            assert_eq!(err.contains("--auto-accept-fixes"), absent, "{err}");
        }
    }

    #[test]
    fn a_sandbox_that_could_not_start_is_refused_rather_than_passed() {
        let out = ran(
            "bwrap: loopback: Failed RTM_NEWADDR: Operation not permitted\n",
            Some(255),
        );
        let err = read_acl(&out).unwrap_err();
        assert!(err.contains("bubblewrap"), "{err}");
        assert!(
            err.contains("apparmor_restrict_unprivileged_userns"),
            "{err}"
        );
    }

    /// An unsorted manifest is keyed by the package cargo-sort names; a clean run and the summary
    /// line cargo-sort ends with, which names no package, are no key.
    #[test]
    fn an_unsorted_manifest_is_keyed_by_the_package_cargo_sort_names() {
        assert_eq!(read_sort(&ran("", Some(0))).unwrap(), Series::new());
        let mut out = coloured("Dependencies for chock are not sorted");
        assert_eq!(read_sort(&out).unwrap().get("chock"), Some(1));
        out.stderr
            .push_str("error: Some Cargo.toml files are not sorted or formatted\n");
        let series = read_sort(&out).unwrap();
        assert_eq!(series.0.keys().cloned().collect::<Vec<_>>(), ["chock"]);
    }

    /// An objection naming no package, a refusal with no message, and a cut objection, whose count
    /// would be partial, are each a gate that could not measure.
    #[test]
    fn a_cargo_sort_refusal_chock_cannot_place_could_not_measure() {
        let cut = ran("", Some(1)).cut_off();
        for (out, said) in [
            (coloured("something broke"), ""),
            (ran("", Some(1)), "without saying which"),
            (cut, "printed more than chock keeps"),
        ] {
            let why = read_sort(&out).unwrap_err();
            assert!(why.contains(said), "{why}");
        }
    }

    const FAILED_TEST: &str = "        FAIL [   0.004s] chock a_rule_that_holds\n";

    #[test]
    fn a_list_read_from_a_cut_output_ends_with_a_finding_that_says_it_is_partial() {
        let partial = format!("output: {CUT}");
        let erred = "error[E0425]: cannot find value\n --> /w/proj/a.rs:3:5\n";
        assert_eq!(
            said(&verdict(&ran(erred, Some(101)).cut_off(), root())),
            ["a.rs:3: E0425: cannot find value", partial.as_str()]
        );
        assert_eq!(
            said(&read_suite(&ran(FAILED_TEST, Some(100)).cut_off(), root())),
            [
                "chock a_rule_that_holds: this test failed",
                partial.as_str()
            ]
        );
        let differs = ran("Diff in /w/proj/src/a.rs:624:\n", Some(1)).cut_off();
        assert_eq!(
            said(&formatted(&differs, root()).unwrap()),
            [format!("src/a.rs: {UNFORMATTED}"), partial.clone()]
        );
        let reached = ran("ERROR: 'syn' uses disallowed API `fs`\n", Some(255)).cut_off();
        assert_eq!(
            said(&read_acl(&reached).unwrap()),
            [
                "cackle.toml: 'syn' uses disallowed API `fs`",
                partial.as_str()
            ]
        );
    }

    #[test]
    fn a_whole_output_and_a_cut_one_nothing_was_read_from_gain_no_such_finding() {
        assert_eq!(
            said(&read_suite(&ran(FAILED_TEST, Some(100)), root())),
            ["chock a_rule_that_holds: this test failed"]
        );
        let silent = verdict(&ran("", Some(101)).cut_off(), root());
        assert_eq!(silent.findings, Vec::new());
    }
}
