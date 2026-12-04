//! chock as a process: each case runs the built binary and checks its stdout, stderr and code.

// Every test here starts the `chock` binary, and Miri cannot start a process.
#![cfg(not(miri))]
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a failed unwrap or panic in a test is the test failing, which is the point"
)]

#[path = "../src/testdir/scratch.rs"]
mod scratch_guard;

use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

use chock::cli::VERSION;
use chock::project::config::Config;
use chock::project::document;
use chock::run::baseline::{Baseline, Series};
use chock::run::report::{GateReport, LAST_RUN, Run, SCHEMA, Verdict};
use scratch_guard::{Scratch, put};

/// Three comment lines, escaped: as real comments they would trip `slop` on this file.
const OVER_LIMIT: &str = "// the first line\n// the second line\n// the third line\nfn main() {}\n";

const AT_LIMIT: &str = "// the first line\n// the second line\nfn main() {}\n";

// An empty [workspace] table, so cargo treats each fixture as its own workspace root instead of
// joining the one at the real chock repo root, several directories up from `target/test-scratch`.
const MANIFEST: &str =
    "[package]\nname = \"fixture\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[workspace]\n";

/// A pin no machine can satisfy, so `doctor` has exactly one answer available to it.
const IMPOSSIBLE_PIN: &str = "CHOCK_NOT_A_REAL_TOOL_VERSION=9.9.9\n";

const IMPOSSIBLE_TOOL: &str = "chock-not-a-real-tool";

/// Every subcommand and exit code the usage must name; the prose around them is free.
const USAGE_LINES: [&str; 13] = [
    "chock run [GATE...]",
    "chock run --no-cache",
    "chock cache clear",
    "chock gates",
    "chock explain GATE",
    "chock baseline [GATE...]",
    "chock doctor",
    "chock message FILE",
    "chock edited PATH...",
    "chock slop [DIR]",
    "chock init --global",
    "--json                          machine-readable output",
    "Exit codes: 0 every gate passed, 1 a gate tripped, 2 a gate could not run.",
];

static NEXT: AtomicU32 = AtomicU32::new(0);

/// Mirrors `src/testdir.rs`, which is `#[cfg(test)]`-only and so unreachable from here: scratch
/// trees go under `target/` because a mutated `PathBuf` is empty and writes then land in the CWD.
fn scratch(name: &str) -> Scratch {
    holding(name, &[])
}

/// A scratch directory that holds `files`.
fn holding(name: &str, files: &[(&str, &str)]) -> Scratch {
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = scratch_guard::root().join(format!("cli-{name}-{}-{n}", std::process::id()));
    scratch_guard::holding(dir, files)
}

struct Ran {
    code: i32,
    out: String,
    err: String,
}

/// `CARGO_BIN_EXE_chock` is this build's binary, never an installed chock. Inside GitHub Actions a
/// run annotates and writes the job summary; these tests read neither.
fn binary(cwd: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_chock"));
    command
        .args(args)
        .env_remove("GITHUB_ACTIONS")
        .current_dir(cwd);
    command
}

fn chock(cwd: &Path, args: &[&str]) -> Ran {
    ran(&mut binary(cwd, args))
}

/// The exit code and both streams of a command that ended on its own.
fn ran(command: &mut Command) -> Ran {
    done(command.output().unwrap())
}

fn done(output: std::process::Output) -> Ran {
    Ran {
        code: output.status.code().unwrap(),
        out: String::from_utf8(output.stdout).unwrap(),
        err: String::from_utf8(output.stderr).unwrap(),
    }
}

/// What the editor hook runs: it reads the editor's tool JSON on stdin.
const HOOK: [&str; 2] = ["edited", "--hook"];

/// The same as `chock`, with `input` on stdin.
fn fed(cwd: &Path, args: &[&str], input: impl AsRef<[u8]>) -> Ran {
    use std::io::Write as _;
    use std::process::Stdio;
    let mut child = binary(cwd, args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_ref())
        .unwrap();
    done(child.wait_with_output().unwrap())
}

/// A fixture `Cargo.toml` shadows chock's own, so the scratch tree is the project under test.
fn project(name: &str, files: &[(&str, &str)]) -> Scratch {
    let dir = scratch(name);
    put(&dir, "Cargo.toml", MANIFEST);
    for (path, text) in files {
        put(&dir, path, text);
    }
    dir
}

/// Whether `chock doctor` printed a row for `tool`: the name is the second word of a row.
fn has_row(out: &str, tool: &str) -> bool {
    out.lines()
        .any(|row| row.split_whitespace().nth(1) == Some(tool))
}

/// Asserts that `ran` exited with `code`, showing both streams when it did not.
fn exited(ran: Ran, code: i32) -> Ran {
    assert_eq!(ran.code, code, "{}{}", ran.out, ran.err);
    ran
}

/// Runs chock in `cwd` and asserts it exits with `code`.
fn exits(cwd: &Path, args: &[&str], code: i32) -> Ran {
    exited(chock(cwd, args), code)
}

/// Runs chock in `cwd`, and asserts it exits 2 with each of `said` on stderr.
fn refused(cwd: &Path, args: &[&str], said: &[&str]) -> Ran {
    let ran = exits(cwd, args, 2);
    for line in said {
        says(&ran.err, line);
    }
    ran
}

/// Runs chock in `cwd`, asserts it exits zero with nothing on stderr, and returns its stdout.
fn clean(cwd: &Path, args: &[&str]) -> String {
    let ran = exits(cwd, args, 0);
    assert_eq!(ran.err, "", "{args:?}");
    ran.out
}

/// Runs `args`, which trip `gate`, and returns that gate's report from the run document.
fn tripped(dir: &Path, args: &[&str], gate: &str, rerun: &str) -> GateReport {
    let run = parsed(&exits(dir, args, 1).out);
    assert_eq!((run.version, run.chock.as_str()), (SCHEMA, VERSION));
    let report = gate_of(&run, gate).clone();
    let shown = (report.verdict, report.exit_code, report.rerun.as_str());
    assert_eq!(shown, (Verdict::Tripped, 1, rerun));
    report
}

/// Writes a configuration or a record as chock itself writes it.
fn put_document(dir: &Path, name: &str, doc: &impl serde::Serialize) {
    put(dir, name, &document::render(doc));
}

/// Writes a config that turns on only `gates`.
fn turn_on(dir: &Path, gates: &[&str]) {
    put_config(dir, &Config::of(gates.iter().copied()));
}

/// Writes `config` as the project's own.
fn put_config(dir: &Path, config: &Config) {
    put_document(dir, chock::project::config::FILE, config);
}

/// Writes `text` at `path` in `dir`, and runs `gate`, which must trip on what that added.
fn trips_after(dir: &Path, gate: &str, path: &str, text: &str) -> Ran {
    put(dir, path, text);
    exits(dir, &["run", gate, "--json"], 1)
}

/// Writes a record of `gate` alone, counted in `unit`, and returns the series it holds.
fn put_record(dir: &Path, gate: &str, unit: &str, counts: &[(&str, u64)]) -> Series {
    let series = Series::of(counts);
    let mut baseline = Baseline::empty(VERSION);
    baseline.record(gate, unit, series.clone());
    put_document(dir, chock::run::baseline::FILE, &baseline);
    series
}

/// The record as it is on disk now.
fn record_of(dir: &Path) -> Baseline {
    serde_json::from_str(&read(dir, chock::run::baseline::FILE)).unwrap()
}

/// A crate of one function, where only `gates` are on.
fn lib_on(name: &str, gates: &[&str]) -> Scratch {
    project_on(name, &[("src/lib.rs", "pub fn f() {}\n")], gates)
}

/// A project that holds `files`, where only `gates` are on.
fn project_on(name: &str, files: &[(&str, &str)], gates: &[&str]) -> Scratch {
    let dir = project(name, files);
    turn_on(&dir, gates);
    dir
}

/// The project config as it is on disk now.
fn config_of(dir: &Path) -> Config {
    serde_json::from_str(&read(dir, chock::project::config::FILE)).unwrap()
}

/// The first gate of a run document: the one gate where the run asked for one.
fn first_gate(out: &str) -> GateReport {
    parsed(out).gates.into_iter().next().unwrap()
}

fn says(haystack: &str, needle: &str) {
    assert!(
        haystack.contains(needle),
        "expected `{needle}` in:\n{haystack}"
    );
}

fn parsed(json: &str) -> Run {
    serde_json::from_str(json).unwrap_or_else(|e| panic!("not a chock run document: {e}\n{json}"))
}

fn gate_of<'a>(run: &'a Run, name: &str) -> &'a GateReport {
    run.gates
        .iter()
        .find(|report| report.gate == name)
        .unwrap_or_else(|| panic!("no `{name}` in the run"))
}

#[test]
fn the_version_and_help_flags_print_their_text_and_exit_zero() {
    let dir = scratch("version");
    for flag in ["--version", "-V"] {
        assert_eq!(clean(&dir, &[flag]), format!("chock {VERSION}\n"), "{flag}");
    }
    for usage in ["--help", "-h"].map(|flag| clean(&dir, &[flag])) {
        for line in USAGE_LINES {
            says(&usage, line);
        }
    }
}

/// A usage error exits two and names the problem on stderr. It is refused before chock looks for
/// a project, so a bare scratch directory is enough.
#[test]
fn a_command_chock_cannot_take_exits_two_and_names_the_problem() {
    let dir = scratch("usage-errors");
    let none = ["chock: no command given", "chock run [GATE...]"];
    let unknown = ["chock: unknown command `doctr`", "chock doctor"];
    let cases: [(&[&str], &[&str]); 5] = [
        (&[], &none),
        (&["doctr"], &unknown),
        (&["run", "--deep"], &["chock: unknown option `--deep`"]),
        (&["gates", "all"], &["chock: gates takes no argument `all`"]),
        (
            &["slop", "src", "tests"],
            &["chock: slop takes at most one path"],
        ),
    ];
    for (args, said) in cases {
        let out = refused(&dir, args, said).out;
        assert_eq!(out, "", "{args:?}: a usage error belongs on stderr");
    }
}

#[test]
fn gates_lists_every_registered_gate_and_what_it_measures() {
    let listed = clean(&scratch("gates"), &["gates"]);
    for gate in chock::gates::registry() {
        says(&listed, gate.name);
        says(&listed, gate.about);
    }
}

#[test]
fn gates_json_carries_the_seven_fields_for_every_gate() {
    let doc = &json_of(&exits(&scratch("gates-json"), &["gates", "--json"], 0));
    assert_eq!(doc["chock"], serde_json::json!(VERSION));

    let rows = doc["gates"].as_array().unwrap();
    let listed: Vec<&str> = rows
        .iter()
        .map(|row| row["gate"].as_str().unwrap())
        .collect();
    let registered: Vec<&str> = chock::gates::registry().iter().map(|g| g.name).collect();
    assert_eq!(listed, registered);
    for row in rows {
        for field in [
            "gate", "about", "group", "ratchet", "enabled", "stage", "rerun",
        ] {
            assert!(!row[field].is_null(), "{field} missing from {row}");
        }
    }

    let slop = rows.iter().find(|row| row["gate"] == "slop").unwrap();
    assert_eq!(
        slop["about"],
        serde_json::json!(chock::gates::text::slop::GATE.about)
    );
    assert_eq!(slop["group"], serde_json::json!("quality"));
    // A scratch tree under `target/` finds chock's own manifest and config, where `slop` is on;
    // `gates_says_which_are_on_and_falls_back_to_the_set_a_run_would_use` covers the default set.
    assert_eq!(slop["enabled"], serde_json::json!(true));
    assert_eq!(
        slop["rerun"],
        serde_json::json!(chock::run::rerun(chock::gates::text::slop::GATE.name))
    );
    assert!(slop["ratchet"].as_bool().unwrap(), "slop is a ratchet");
}

#[test]
fn slop_names_the_file_and_the_line_of_an_over_long_block_in_text_and_in_json() {
    let dir = holding("slop-tripped", &[("src/legacy.rs", OVER_LIMIT)]);
    let path = dir.display().to_string();

    let ran = exits(&dir, &["slop", &path], 1);
    says(&ran.out, "1 comment block over 2 lines.");
    says(
        &ran.out,
        "src/legacy.rs:1: comment block of 3 lines, over 2",
    );
    assert_eq!(ran.err, "");

    let report = tripped(&dir, &["slop", &path, "--json"], "slop", "chock slop");
    assert_eq!(report.measured, Some(1));
    let finding = report.findings.iter().find(|f| f.file == "src/legacy.rs");
    let shown = finding.map(|f| (f.line, f.message.as_str()));
    assert_eq!(shown, Some((Some(1), "comment block of 3 lines, over 2")));
}

/// No path argument, so this is also the case that proves chock falls back to its own directory.
#[test]
fn a_tree_within_the_limit_passes_slop_in_silence() {
    let dir = holding("slop-clean", &[("src/tidy.rs", AT_LIMIT)]);
    assert_eq!(clean(&dir, &["slop"]), "");
}

#[test]
fn slop_given_something_that_is_not_a_directory_exits_two() {
    let dir = holding("slop-not-a-directory", &[("notes.rs", AT_LIMIT)]);
    let path = dir.join("notes.rs").display().to_string();

    let said = format!("chock: slop: {path} is not a directory");
    let said = [said.as_str()];
    assert_eq!(refused(&dir, &["slop", &path], &said).out, "");
}

/// `f` only hands its argument to `g`, and `h` is its one caller.
const FORWARDS: &str = "fn f(x: u8) { g(x) }\npub fn h() { f(1) }\n";

fn json_of(ran: &Ran) -> serde_json::Value {
    serde_json::from_str(&ran.out).unwrap()
}

#[test]
fn lean_lists_the_place_a_tree_can_lose_and_exits_zero() {
    let dir = holding("lean-tree", &[("src/lib.rs", FORWARDS)]);

    let report = &json_of(&exits(&dir, &["lean", "--json"], 0));
    assert_eq!(report["removable_lines"], 1);
    assert_eq!(report.pointer("/rows/0/path").unwrap(), "src/lib.rs");
    let place = report.pointer("/rows/0/places/0").unwrap();
    assert_eq!(
        (&place["kind"], &place["line"]),
        (&"forwarder".into(), &1.into())
    );
    assert_eq!(place["evidence"], "exact");

    let text = exits(&dir, &["lean", "."], 0);
    says(
        &text.out,
        "chock lean: 1 removable line(s) in 1 production file(s)",
    );
    says(&text.out, "  src/lib.rs\n");
}

#[test]
fn lean_shows_its_report_and_exits_two_when_a_crate_file_does_not_parse() {
    let files = [
        ("src/lib.rs", FORWARDS),
        ("src/broken.rs", "fn broken( {\n"),
    ];
    let dir = project("lean-unread", &files);

    let said = ["chock: lean: could not read src/broken.rs: line 1: "];
    let ran = refused(&dir, &["lean", "--json"], &said);
    assert_eq!(json_of(&ran).get("removable_lines").unwrap(), 1);
}

#[test]
fn lean_names_a_word_it_does_not_take_and_a_path_that_is_no_directory() {
    let dir = scratch("lean-words");
    let said = ["chock: lean does not take `--nope`"];
    refused(&dir, &["lean", "--nope"], &said);
    let path = exits(&dir, &["lean", "no/such"], 2);
    let refusal = "chock: lean: no/such is not a directory; lean reads a tree, and `--json` has \
                   a row for each file";
    says(&path.err, refusal);
}

#[test]
fn oracle_names_the_flag_it_needs_and_a_build_that_is_not_there() {
    let dir = scratch("oracle-words");
    refused(&dir, &["oracle"], &["chock: oracle needs `--old`"]);
    let gone = "oracle --old no/such/build --new b --corpus c";
    let said = ["chock: oracle: no/such/build is not a file"];
    assert_eq!(
        refused(&dir, &gone.split(' ').collect::<Vec<_>>(), &said).out,
        ""
    );
}

#[test]
fn oracle_exits_two_and_reports_the_error_when_a_build_does_not_start() {
    let corpus = "{\"name\": \"hello\", \"steps\": [[\"hi\"]]}\n";
    let dir = holding("oracle-unstarted", &[("corpus.jsonl", corpus)]);
    let args = "oracle --old corpus.jsonl --new corpus.jsonl --corpus corpus.jsonl --json";
    let found = &json_of(&exits(&dir, &args.split(' ').collect::<Vec<_>>(), 2));
    assert_eq!((&found["errors"], &found["equal"]), (&1.into(), &0.into()));
    assert_eq!(found.pointer("/rows/0/verdict").unwrap(), "error");
}

#[cfg(unix)]
#[test]
fn oracle_exits_zero_for_builds_that_answer_alike_and_one_for_builds_that_do_not() {
    let corpus = "{\"name\": \"hello\", \"steps\": [[\"-c\", \"echo hi\"]]}\n";
    let dir = holding("oracle-builds", &[("corpus.jsonl", corpus)]);
    let compared = |new: &str, code| {
        let args = format!("oracle --old /bin/sh --new {new} --corpus corpus.jsonl --json");
        json_of(&exits(&dir, &args.split(' ').collect::<Vec<_>>(), code))
    };

    let alike = &compared("/bin/sh", 0);
    assert_eq!(
        (&alike["equal"], &alike["different"]),
        (&1.into(), &0.into())
    );
    let unlike = &compared("/bin/echo", 1);
    assert_eq!(unlike.pointer("/rows/0/verdict").unwrap(), "different");
    let found = unlike.pointer("/rows/0/differences/0").unwrap();
    assert_eq!(
        (&found["field"], &found["old"]),
        (&"stdout".into(), &"hi\n".into())
    );
    assert_eq!(found["new"], "-c echo hi\n");
}

#[test]
fn sweep_and_moved_name_what_they_need_and_have_no_json_report() {
    let dir = scratch("sweep-words");
    let said = ["chock: sweep needs the revision to compare with"];
    refused(&dir, &["sweep"], &said);
    let pathless = exits(&dir, &["moved", "main"], 2);
    let needs = "chock: moved needs each file the code left or reached";
    says(&pathless.err, needs);
    let said = ["chock: unknown option `--all`"];
    refused(&dir, &["moved", "main", "--all"], &said);
    for name in ["sweep", "moved"] {
        let said = format!("chock: {name} has no `--json` report");
        let said = [said.as_str()];
        let asked = [name, "main", "a.rs", "--json"];
        assert_eq!(refused(&dir, &asked, &said).out, "");
    }
}

#[test]
fn sweep_exits_one_when_code_changed_and_moved_exits_one_when_a_token_was_lost() {
    let dir = scratch("sweep-proof");
    put(&dir, "src/a.rs", "fn a() -> u8 { 1 }\nfn b() {}\n");
    first_commit(&dir);

    put(&dir, "src/a.rs", "// Why one.\nfn a() -> u8 { 1 }\n");
    put(&dir, "src/b.rs", "fn b() {}\n");
    let split = exits(&dir, &["moved", "HEAD", "src/a.rs", "src/b.rs"], 0);
    says(&split.out, "Identical token multiset.");
    let half = exits(&dir, &["moved", "HEAD", "src/a.rs"], 1);
    says(&half.out, "Tokens were lost — this is not a pure move.");
    let changed = exits(&dir, &["sweep", "HEAD"], 1);
    says(&changed.out, "  CODE       src/a.rs\n");

    put(
        &dir,
        "src/a.rs",
        "// Why one.\nfn a() -> u8 { 1 }\nfn b() {}\n",
    );
    let swept = exits(&dir, &["sweep", "HEAD"], 0);
    says(&swept.out, "  clean      src/a.rs\n");
    says(&swept.out, "\n1 clean, 0 docs-only, 0 with code changes\n");
    let said = ["chock: sweep: git could not compare with `no-such-rev`"];
    refused(&dir, &["sweep", "no-such-rev"], &said);
}

#[test]
fn doctor_without_a_pin_file_says_to_run_chock_init_local() {
    let dir = project("doctor-unpinned", &[]);

    let said = [
        "chock: cannot read ",
        "tool-versions.env",
        "run `chock init --local` to write one",
    ];
    assert_eq!(refused(&dir, &["doctor"], &said).out, "");
}

#[test]
fn doctor_has_a_row_for_miri_only_where_the_check_is_on() {
    let dir = project("doctor-miri", &[("tool-versions.env", IMPOSSIBLE_PIN)]);

    let off = chock(&dir, &["doctor"]);
    assert!(!has_row(&off.out, "miri"), "{}", off.out);

    put(
        &dir,
        ".chock/config.json",
        r#"{"version": 1, "enabled": ["miri"]}"#,
    );
    let on = chock(&dir, &["doctor"]);
    assert!(has_row(&on.out, "miri"), "{}{}", on.out, on.err);
}

#[test]
fn doctor_reports_a_pin_no_machine_can_satisfy_as_missing_in_text_and_in_json() {
    let dir = project("doctor-missing", &[("tool-versions.env", IMPOSSIBLE_PIN)]);

    let ran = exits(&dir, &["doctor"], 1);
    says(&ran.out, &format!("MISSING  {IMPOSSIBLE_TOOL} want 9.9.9"));
    says(
        &ran.out,
        "Needs attention: 1 of 1 check. `chock init --global` installs the crates; a tool in tool-versions.env that is not a crate is yours to install.",
    );

    let report = tripped(&dir, &["doctor", "--json"], "doctor", "chock doctor");
    let finding = report
        .findings
        .iter()
        .find(|f| f.item.as_deref() == Some(IMPOSSIBLE_TOOL));
    assert_eq!(
        finding.map(|f| (f.file.as_str(), f.message.as_str())),
        Some((
            "tool-versions.env",
            "not installed, pinned 9.9.9 — a crate is fetched by `chock init --global`"
        ))
    );
}

/// Doctor reports the editor hook chock wired before any edit, asks Outpost about its hook where
/// Outpost holds the tree, and refuses a pin file that does not parse.
#[test]
fn doctor_reads_the_wiring_chock_wrote_and_refuses_a_pin_file_it_cannot_parse() {
    let dir = project(
        "doctor-wired",
        &[("tool-versions.env", ""), (".chock/last-edit", "")],
    );
    put(&dir, ".claude/settings.json", "chock edited --hook");
    assert!(git(&dir, &["init", "-q"]).status.success());
    let awaited = "no edit since `chock init --local` wired it";
    says(&chock(&dir, &["doctor"]).out, awaited);
    put(&dir, ".outpost/config.toml", "");
    says(&chock(&dir, &["doctor"]).out, "editor hook");
    put(&dir, "tool-versions.env", "not a pin\n");
    refused(&dir, &["doctor"], &["tool-versions.env: "]);
}

/// An upgrade that changes what a gate counts leaves its old record behind. Doctor names that
/// record with the command that re-records it, before a commit refuses.
#[test]
fn doctor_names_a_record_in_a_unit_this_chock_no_longer_counts() {
    let dir = project("doctor-recounted", &[("tool-versions.env", "")]);
    put_record(&dir, "slop", "comment line(s) of an older chock", &[]);

    let ran = exits(&dir, &["doctor"], 1);
    says(&ran.out, "RECOUNTED");
    says(&ran.out, "chock baseline slop");
}

#[test]
fn run_refuses_a_gate_name_that_does_not_exist_and_offers_the_one_it_is_close_to() {
    let dir = project("run-unknown-gate", &[]);

    let ran = exits(&dir, &["run", "nope"], 2);
    let listed = "(`chock gates` lists every gate)";
    assert_eq!(
        ran.err.trim(),
        format!("chock: no gate named `nope` {listed}")
    );
    assert_eq!(ran.out, "");
    let typed = exits(&dir, &["run", "typo"], 2);
    let meant = format!("chock: no gate named `typo` {listed}; did you mean `typos`?");
    assert_eq!(typed.err.trim(), meant);
}

/// A survey reports every gate it measured, a passing one too, and writes no record. A record
/// that does not read stops it, and `explain`, before either reads the tree.
#[test]
fn survey_reports_each_gate_and_a_record_that_does_not_read_stops_it() {
    let dir = project("survey", &[("src/lib.rs", "pub fn f() {}\n")]);
    let run = parsed(&chock(&dir, &["survey", "--json"]).out);
    assert_eq!(gate_of(&run, "slop").verdict, Verdict::Pass);
    assert!(!dir.join(chock::run::baseline::FILE).exists());
    put(&dir, chock::run::baseline::FILE, "not json");
    refused(&dir, &["survey"], &["baseline.json"]);
    refused(&dir, &["explain"], &["baseline.json"]);
}

#[test]
fn explain_before_any_run_says_to_run_chock_run_first() {
    let dir = project("explain-before-a-run", &[]);

    let said = [
        "no record of a run at ",
        ".chock/last-run.json",
        "run `chock run` first",
    ];
    assert_eq!(refused(&dir, &["explain", "slop"], &said).out, "");
}

#[test]
fn explain_refuses_a_name_that_is_not_a_gate() {
    let dir = project("explain-unknown-gate", &[]);

    let said = ["chock: no gate named `nope` (`chock gates` lists every gate)"];
    refused(&dir, &["explain", "nope"], &said);
}

#[test]
fn explain_refuses_a_last_run_that_lacks_the_gate_or_does_not_read() {
    let dir = project("explain-other-records", &[("src/legacy.rs", OVER_LIMIT)]);
    exits(&dir, &["run", "slop"], 0);
    let said = ["chock: the last run did not include `fmt`"];
    refused(&dir, &["explain", "fmt"], &said);

    put(&dir, ".chock/last-run.json", "not a record");
    let said = [".chock/last-run.json is not a chock run record"];
    refused(&dir, &["explain", "slop"], &said);

    let unstamped = Run::new(VERSION, vec![GateReport::new("slop", Verdict::Pass, "")]);
    put(&dir, LAST_RUN, &unstamped.render_json());
    let told = exits(&dir, &["explain", "slop"], 0).out;
    assert!(!told.contains("measured"), "no time, so no age: {told}");
}

#[test]
fn the_first_run_of_a_gate_writes_its_record_and_ci_writes_none() {
    let dir = project("first-record-slop", &[("src/legacy.rs", OVER_LIMIT)]);

    let ci = exits(&dir, &["run", "slop", "--ci"], 2);
    says(
        &ci.out,
        "slop       CANNOT RUN  no record `slop` is committed — `chock run slop` outside CI takes \
         the first one and writes .chock/baseline.json",
    );
    assert!(
        !dir.join(".chock/baseline.json").exists(),
        "CI writes nothing"
    );

    let first = exits(&dir, &["run", "slop"], 0);
    says(&first.out, "slop       ok          1 against 1");
    says(
        &first.err,
        "chock: wrote the first record for slop; commit .chock/baseline.json with this change",
    );

    let written = read(&dir, ".chock/baseline.json");
    let recorded = chock::project::document::parse::<chock::run::baseline::Baseline>(
        &written,
        ".chock/baseline.json",
    )
    .unwrap();
    assert_eq!(recorded.version, chock::run::baseline::SCHEMA);
    assert_eq!(recorded.chock, VERSION);
    assert_eq!(recorded.gate("slop").get("src/legacy.rs"), Some(1));
    assert_eq!(recorded.unit("slop"), Some("over-long comment block(s)"));

    let held = exits(&dir, &["run", "slop", "--ci"], 0);
    says(&held.out, "slop       ok          1 against 1");
    // The record is there, so a later run writes nothing and says nothing of it.
    let later = exits(&dir, &["run", "--no-cache", "slop"], 0);
    assert!(!later.err.contains("record for slop"), "{}", later.err);
    assert_eq!(read(&dir, ".chock/baseline.json"), written);
}

#[test]
fn baseline_still_records_a_gate_by_name() {
    let dir = project("baseline-slop", &[("src/legacy.rs", OVER_LIMIT)]);

    let recording = exits(&dir, &["baseline", "slop"], 0);
    says(&recording.out, "recorded  slop         1 item");
    says(&recording.out, "wrote .chock/baseline.json");
    let after = exits(&dir, &["run", "slop"], 0);
    says(&after.out, "slop       ok          1 against 1");
    assert!(!after.err.contains("record for slop"), "{}", after.err);
}

fn admits_record(dir: &Path) -> Vec<(String, u64)> {
    let written = read(dir, ".chock/baseline.json");
    let held = document::parse::<chock::run::baseline::Baseline>(&written, "baseline").unwrap();
    held.gate("admits").0.into_iter().collect()
}

#[test]
fn baseline_keys_writes_only_the_named_keys_and_never_raises_one() {
    let dir = project(
        "baseline-keys",
        &[
            ("Proofs/A.lean", "theorem a : P := sorry\n"),
            ("Proofs/O.lean", "axiom o : False\n"),
        ],
    );
    exits(&dir, &["baseline", "admits"], 0);
    std::fs::rename(dir.join("Proofs/A.lean"), dir.join("Proofs/B.lean")).unwrap();
    put(&dir, "Proofs/O.lean", "axiom o : False\naxiom p : False\n");
    let moved = ["Proofs/B.lean#sorry", "Proofs/A.lean#sorry"];
    let wrote = exits(
        &dir,
        &[&["baseline", "admits", "--keys"][..], &moved[..]].concat(),
        0,
    );
    says(&wrote.out, "wrote     admits       2 keys");
    let held = [
        ("Proofs/B.lean#sorry".to_string(), 1),
        ("Proofs/O.lean#axiom".to_string(), 1),
    ];
    assert_eq!(admits_record(&dir), held, "only the named keys moved");

    put(
        &dir,
        "Proofs/B.lean",
        "theorem a : P := sorry\ntheorem b : P := sorry\n",
    );
    let raised = exits(
        &dir,
        &["baseline", "admits", "--keys", "Proofs/B.lean#sorry"],
        1,
    );
    says(&raised.err, "admits: Proofs/B.lean#sorry: 1 → 2");
    let said = ["no gate named here measures or records Proofs/C.lean#sorry"];
    let asked = ["baseline", "admits", "--keys", "Proofs/C.lean#sorry"];
    refused(&dir, &asked, &said);
    assert_eq!(admits_record(&dir), held, "a refused write writes nothing");
}

#[test]
fn baseline_moved_carries_a_moved_file_s_keys_to_its_new_path() {
    let dir = project(
        "baseline-moved",
        &[("Proofs/A.lean", "theorem a : P := sorry\n")],
    );
    exits(&dir, &["baseline", "admits"], 0);
    std::fs::rename(dir.join("Proofs/A.lean"), dir.join("Proofs/B.lean")).unwrap();
    let pair = "Proofs/A.lean=Proofs/B.lean";
    let moved = exits(&dir, &["baseline", "admits", "--moved", pair], 0);
    says(
        &moved.out,
        "moved     Proofs/A.lean to Proofs/B.lean: 1 key",
    );
    let held = [("Proofs/B.lean#sorry".to_string(), 1)];
    assert_eq!(admits_record(&dir), held);
    let pair = "Proofs/B.lean=Proofs/A.lean";
    let said = ["Proofs/B.lean is still in the tree, so it did not move"];
    let asked = ["baseline", "admits", "--moved", pair];
    refused(&dir, &asked, &said);
    assert_eq!(admits_record(&dir), held, "a refused move writes nothing");
}

/// A committed crate of one function, with only `lines` on and on record.
fn lines_on_record(name: &str) -> Scratch {
    let dir = project_on(name, &[("src/lib.rs", "fn a() {}\n")], &["lines"]);
    first_commit(&dir);
    exits(&dir, &["baseline", "lines"], 0);
    dir
}

#[test]
fn lines_counts_every_tracked_line_and_trips_when_the_total_goes_up() {
    let dir = lines_on_record("lines");
    put(&dir, "untracked.rs", "1\n2\n");
    exits(&dir, &["run", "lines"], 0);
    put(&dir, "src/lib.rs", "fn a() {}\nfn b() {}\n");
    let tripped = exits(&dir, &["run", "lines"], 1);
    says(&tripped.out, "total");
}

/// Where both streams reach one file, the report leaves out the block that progress printed;
/// where they go apart, each stream keeps it. Mutant: `on_one_stream` negates `said`.
#[test]
#[cfg(unix)]
fn a_tripped_block_prints_once_where_both_streams_reach_one_file() {
    let dir = lines_on_record("one-stream");
    put(&dir, "src/lib.rs", "fn a() {}\nfn b() {}\n");
    let block = "lines — chock run lines";
    let apart = exits(&dir, &["run", "lines"], 1);
    assert_eq!(apart.out.matches(block).count(), 1, "{}", apart.out);
    assert_eq!(apart.err.matches(block).count(), 1, "{}", apart.err);
    let path = dir.join("both.txt");
    let file = std::fs::File::create(&path).unwrap();
    let status = Command::new(env!("CARGO_BIN_EXE_chock"))
        .args(["run", "lines"])
        .env_remove("GITHUB_ACTIONS")
        .current_dir(&dir)
        .stdout(file.try_clone().unwrap())
        .stderr(file)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(1));
    let both = std::fs::read_to_string(&path).unwrap();
    assert_eq!(both.matches(block).count(), 1, "{both}");
}

#[test]
fn cache_clear_removes_every_kept_verdict_and_cache_alone_is_refused() {
    let dir = project("cache-clear", &[]);
    let none = exits(&dir, &["cache", "clear"], 0);
    assert_eq!(
        none.out,
        "chock: removed 0 kept verdict(s); the next run judges every gate again\n"
    );

    let passed = chock::run::report::GateReport::new(
        "fmt",
        chock::run::report::Verdict::Pass,
        "chock run fmt",
    );
    chock::run::verdicts::keep(&dir, "fmt", "one", &passed);
    chock::run::verdicts::keep(&dir, "lint", "one", &passed);
    let two = exits(&dir, &["cache", "clear"], 0);
    assert_eq!(
        two.out,
        "chock: removed 2 kept verdict(s); the next run judges every gate again\n"
    );
    assert!(!dir.join(chock::run::verdicts::FILE).exists());

    refused(&dir, &["cache"], &["chock: cache takes one word: clear"]);
}

#[test]
fn cache_clear_says_why_it_cannot_take_the_lock_or_remove_the_file() {
    // `.chock` is a file here, so no lock can be made in it.
    let blocked = project("cache-no-lock", &[(".chock", "")]);
    refused(&blocked, &["cache", "clear"], &["chock: cannot make "]);

    // A directory where an older chock kept its verdicts: nothing removes it as a file.
    let dir = project("cache-no-remove", &[]);
    std::fs::create_dir_all(dir.join(chock::run::verdicts::OLDER)).unwrap();
    let said = ["chock: cannot remove the kept verdicts: "];
    refused(&dir, &["cache", "clear"], &said);
}

#[test]
fn explain_with_no_gate_lists_the_debt_on_record_with_its_fix() {
    let dir = on_record("explain-debt", &[("src/legacy.rs", OVER_LIMIT)]);
    let told = exits(&dir, &["explain"], 0);
    says(
        &told.out,
        "slop — 1 over-long comment block(s) in 1 place(s)\n  src/legacy.rs: 1\n  fix: ",
    );
    let json = chock(&dir, &["explain", "--json"]);
    says(
        &json.out,
        r#"{"debt":[{"gate":"slop","unit":"over-long comment block(s)","total":1"#,
    );
}

/// A project that holds `files`, with the `slop` debt in them on record.
fn on_record(name: &str, files: &[(&str, &str)]) -> Scratch {
    let dir = project(name, files);
    exits(&dir, &["baseline", "slop"], 0);
    dir
}

fn slop_record(dir: &Path) -> Option<u64> {
    let written = read(dir, ".chock/baseline.json");
    chock::project::document::parse::<chock::run::baseline::Baseline>(&written, "baseline")
        .unwrap()
        .gate("slop")
        .get("src/legacy.rs")
}

#[test]
fn a_fix_lowers_the_record_at_a_commit_and_ci_refuses_a_change_that_did_not_commit_it() {
    let two = format!("{OVER_LIMIT}{OVER_LIMIT}");
    let dir = project("baseline-locks-in", &[("src/legacy.rs", &two)]);
    turn_on(&dir, &["slop"]);
    exits(&dir, &["baseline", "slop"], 0);
    first_commit(&dir);
    put(&dir, "src/legacy.rs", OVER_LIMIT);
    let held = read(&dir, ".chock/baseline.json");

    let ci = exits(&dir, &["run", "slop", "--ci"], 1);
    says(
        &ci.out,
        "src/legacy.rs: 1 over-long comment block(s) where the record holds 2",
    );
    assert_eq!(slop_record(&dir), Some(2), "CI writes nothing");

    let local = exits(&dir, &["run", "slop"], 0);
    says(
        &local.err,
        "chock: measured less for slop (2 to 1), and the pre-commit hook lowers the record",
    );
    assert_eq!(
        slop_record(&dir),
        Some(2),
        "work in progress moves no record"
    );

    assert!(git(&dir, &["add", "src/legacy.rs"]).status.success());
    let hook = exits(&dir, &["hook", "pre-commit"], 0);
    says(
        &hook.err,
        "chock: lowered the record for slop (2 to 1); .chock/baseline.json is in this commit",
    );
    assert_eq!(slop_record(&dir), Some(1));
    let staged = git(&dir, &["diff", "--cached", "--name-only"]);
    says(
        &String::from_utf8_lossy(&staged.stdout),
        ".chock/baseline.json",
    );
    assert_eq!(
        chock(&dir, &["run", "slop", "--ci"]).code,
        0,
        "the lower record is held"
    );

    put(&dir, ".chock/baseline.json", &held);
    let lowered = exits(&dir, &["baseline", "--lower", "slop"], 0);
    says(&lowered.out, "lowered   slop         1 item");
    assert_eq!(slop_record(&dir), Some(1));
    // A record counts the work tree, and CI counts the commit.
    assert!(!lowered.err.contains("not staged"), "{}", lowered.err);
    put(&dir, "src/new.rs", "fn new() {}\n");
    let counted = exits(&dir, &["baseline", "--lower", "slop"], 0);
    says(
        &counted.err,
        "chock: the record counts changes that are not staged, and CI does not: src/new.rs",
    );
    std::fs::remove_file(dir.join("src/new.rs")).unwrap();

    // A record file with a change nobody staged stays out of the commit: it may hold a raise.
    put(&dir, ".chock/baseline.json", &held);
    let unstaged = exits(&dir, &["hook", "pre-commit"], 0);
    says(
        &unstaged.err,
        "lowered the record for slop (2 to 1); commit .chock/baseline.json with this change",
    );
}

#[test]
fn debt_on_record_fails_in_a_file_the_change_touched_where_the_project_asks() {
    let config = r#"{"version": 1, "enabled": ["slop"], "clean_when_touched": ["slop"]}"#;
    let dir = on_record(
        "clean-when-touched",
        &[
            ("src/legacy.rs", OVER_LIMIT),
            ("src/other.rs", OVER_LIMIT),
            (".chock/config.json", config),
        ],
    );
    first_commit(&dir);
    exits(&dir, &["run", "slop"], 0);

    put(
        &dir,
        "src/legacy.rs",
        &format!("{OVER_LIMIT}pub fn f() {{}}\n"),
    );
    let touched = exits(&dir, &["run", "slop"], 1);
    says(
        &touched.out,
        "src/legacy.rs: 1 over-long comment block(s) in a file this change touched",
    );
    assert!(!touched.out.contains("src/other.rs"), "{}", touched.out);
}

#[test]
fn run_writes_the_last_run_record_and_explain_reports_from_it_without_running_again() {
    let dir = on_record("explain-from-the-record", &[("src/legacy.rs", OVER_LIMIT)]);

    exits(&dir, &["run", "slop"], 0);
    let record = read(&dir, ".chock/last-run.json");
    assert_eq!(gate_of(&parsed(&record), "slop").verdict, Verdict::Pass);

    // Debt the baseline never saw: a fresh run trips on it, so an `explain` that still answers
    // "ok" can only be reading the record rather than measuring the tree again.
    put(&dir, "src/fresh.rs", OVER_LIMIT);

    let explained = exits(&dir, &["explain", "slop"], 0);
    says(&explained.out, "slop       ok          1 against 1");
    says(
        &explained.out,
        "src/legacy.rs:1: comment block of 3 lines, over 2",
    );
    says(
        &explained.out,
        &format!(
            "re-run with: {}",
            chock::run::rerun(chock::gates::text::slop::GATE.name)
        ),
    );
    assert!(
        !explained.out.contains("src/fresh.rs"),
        "explain re-measured the tree:\n{}",
        explained.out
    );

    let again = exits(&dir, &["run", "slop"], 1);
    says(
        &again.out,
        "src/fresh.rs: 1 over-long comment block(s), not in the baseline",
    );
}

#[test]
fn running_one_gate_leaves_every_other_gates_last_result_where_explain_can_read_it() {
    let dir = on_record(
        "explain-after-another-gate",
        &[
            ("src/lib.rs", "mod legacy;\n"),
            ("src/legacy.rs", OVER_LIMIT),
        ],
    );
    exits(&dir, &["run", "slop"], 0);

    // A second gate, on its own: the record it writes must not take `slop` with it.
    exits(&dir, &["run", "modcheck"], 0);
    let record = parsed(&read(&dir, ".chock/last-run.json"));
    assert_eq!(gate_of(&record, "slop").verdict, Verdict::Pass);
    assert_eq!(gate_of(&record, "modcheck").verdict, Verdict::Pass);

    let explained = exits(&dir, &["explain", "slop"], 0);
    says(&explained.out, "slop       ok          1 against 1");
    // A kept result says when it was measured, so nobody reads it as a fresh one.
    says(&explained.out, "measured just now");
}

/// A real shell parses the one-line hook left for an older git, and it passes the message on.
#[cfg(unix)]
#[test]
fn the_hook_file_for_an_older_git_delegates_and_carries_its_argument() {
    let dir = scratch("hook-stub");
    // A `chock` that reports what it was handed, so the stub's own argument passing is measured.
    let called = "#!/usr/bin/env bash\necho \"called: $*\"\nexit 0\n";
    tool(&dir, "bin/chock", called);

    for (name, expect) in [
        ("pre-commit", "called: hook pre-commit"),
        ("pre-push", "called: hook pre-push"),
        ("commit-msg", "called: hook commit-msg /tmp/msg"),
    ] {
        let path = format!("hooks/{name}");
        tool(&dir, &path, &chock::setup::hooks::stub(name));
        let ran = Command::new("bash")
            .arg(dir.join(&path))
            .arg("/tmp/msg")
            .env("PATH", first_on_path(&dir.join("bin")))
            .current_dir(&dir)
            .output()
            .unwrap();
        let out = String::from_utf8(ran.stdout).unwrap();
        assert_eq!(
            ran.status.code(),
            Some(0),
            "{name}: {}",
            String::from_utf8_lossy(&ran.stderr)
        );
        says(&out, expect);
    }
}

/// The tally goes to stdout and the pointer to stderr; exit 2 still means nothing was measured.
#[test]
fn the_hook_blocks_and_says_where_to_look() {
    let dir = project("hook-blocks", &[("src/lib.rs", OVER_LIMIT)]);
    let ran = chock(&dir, &["hook", "pre-commit"]);
    // Nothing is baselined here, so gates refuse rather than trip: the code is 2, not 1.
    assert_eq!(ran.code, 2, "{}", ran.err);
    says(&ran.err, "pre-commit: see the line above.");
    says(&ran.err, "chock explain <gate>");
    says(&ran.out, "could not run");
}

/// Git hands a declared hook no arguments at all — measured on 2.55 — so `commit-msg` cannot be
/// given `$1` and asks git for the message being composed. Only a real commit proves that.
#[test]
fn a_declared_commit_msg_hook_finds_the_message_git_is_composing() {
    let dir = project("hook-commit-msg", &[("src/lib.rs", "pub fn f() {}\n")]);
    assert!(git(&dir, &["init", "-q", "."]).status.success());
    for (key, value) in [("user.email", "t@t"), ("user.name", "t")] {
        assert!(git(&dir, &["config", key, value]).status.success());
    }
    // Declared against the binary, exactly as `init --local` does it.
    let name = "commit-msg";
    assert!(
        git(&dir, &["config", &format!("hook.chock-{name}.event"), name])
            .status
            .success()
    );
    assert!(
        git(
            &dir,
            &[
                "config",
                &format!("hook.chock-{name}.command"),
                &chock::setup::hooks::command(name)
            ]
        )
        .status
        .success()
    );
    assert!(git(&dir, &["add", "-A"]).status.success());

    let long = "x".repeat(90);
    let refused = commit(&dir, &long);
    assert!(
        !refused.status.success(),
        "a 90-character subject was allowed"
    );
    // git forwards a hook's output as it pleases, so the reason is looked for in either stream.
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&refused.stdout),
        String::from_utf8_lossy(&refused.stderr)
    );
    says(&said, "the subject is 90 characters");

    let allowed = commit(&dir, "Add a function nothing calls yet");
    assert!(
        allowed.status.success(),
        "{}{}",
        String::from_utf8_lossy(&allowed.stdout),
        String::from_utf8_lossy(&allowed.stderr)
    );
}

fn git(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new("git")
        .args(args)
        .env_remove("GITHUB_ACTIONS")
        .current_dir(dir)
        .output()
        .unwrap()
}

/// Makes `dir` a git repository whose one commit holds every file in it.
fn first_commit(dir: &Path) {
    let message = "A first commit so a history exists";
    assert!(git(dir, &["init", "-q"]).status.success());
    git(dir, &["config", "user.email", "t@e"]);
    git(dir, &["config", "user.name", "t"]);
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", message]);
}

/// A commit with the built chock first on PATH, which is what the declared hook resolves.
fn commit(dir: &Path, message: &str) -> std::process::Output {
    let bin = Path::new(env!("CARGO_BIN_EXE_chock")).parent().unwrap();
    Command::new("git")
        .args(["commit", "-q", "-m", message])
        .env_remove("GITHUB_ACTIONS")
        .env("PATH", first_on_path(bin))
        .current_dir(dir)
        .output()
        .unwrap()
}

/// This process's `PATH` with `bin` first.
fn first_on_path(bin: &Path) -> String {
    format!("{}:{}", bin.display(), std::env::var("PATH").unwrap())
}

#[test]
fn a_hook_name_chock_does_not_run_is_refused() {
    let dir = project("hook-unknown", &[]);
    let said = ["chock hook does not run `post-merge`"];
    refused(&dir, &["hook", "post-merge"], &said);
    refused(&dir, &["hook"], &["needs a hook name"]);
    // No message file and none being composed leaves nothing to check, which is not a pass.
    let said = ["git names no message being composed"];
    refused(&dir, &["hook", "commit-msg"], &said);
    let said = ["chock hook does not run `post-merge`"];
    refused(&dir, &["hook", "post-merge", "--project", "."], &said);
    // A push that only deletes a branch publishes no commit, so no gate runs.
    let gone = "0".repeat(40);
    let deleted = format!("refs/heads/old {gone} refs/heads/old {gone}\n");
    let pushed = fed(&dir, &["hook", "pre-push", "origin", "url"], deleted);
    assert_eq!(pushed.code, 0, "{}", pushed.err);
    says(&pushed.err, "publishes no commit that origin lacks");
}

/// A config that does not read stops `enable`, and a `.chock` nobody may write stops `enable` and
/// `baseline`, each naming the file.
#[cfg(unix)]
#[test]
fn a_config_that_does_not_read_or_a_file_chock_cannot_write_stops_the_command() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = lib_on("unwritable", &["slop"]);
    put(&dir, ".chock/run.lock", "");
    let set =
        |mode| std::fs::set_permissions(dir.join(".chock"), std::fs::Permissions::from_mode(mode));
    set(0o555).unwrap();
    let enabled = chock(&dir, &["enable", "slop"]);
    let recorded = chock(&dir, &["baseline", "slop"]);
    set(0o755).unwrap();
    for ran in [enabled, recorded] {
        says(&exited(ran, 2).err, "cannot write");
    }
    put(&dir, chock::project::config::FILE, "{");
    refused(&dir, &["enable", "slop"], &["config.json"]);
}

#[cfg(unix)]
fn make_runnable(path: &Path) {
    use std::os::unix::fs::PermissionsExt as _;
    let mut mode = std::fs::metadata(path).unwrap().permissions();
    mode.set_mode(0o755);
    std::fs::set_permissions(path, mode).unwrap();
}

/// A record the pre-commit hook writes goes into the commit and into the index the commit leaves,
/// so `git status` shows no change to it after a plain commit, `-a` or `--only`.
#[cfg(unix)]
#[test]
fn a_record_the_hook_writes_leaves_no_change_after_each_kind_of_commit() {
    let record = ".chock/baseline.json";
    let dir = project(
        "hook-commit-kinds",
        &[("src/legacy.rs", &OVER_LIMIT.repeat(4))],
    );
    turn_on(&dir, &["slop"]);
    exits(&dir, &["baseline", "slop"], 0);
    first_commit(&dir);
    let hook = format!(
        "#!/bin/sh\nexec '{}' hook pre-commit\n",
        env!("CARGO_BIN_EXE_chock")
    );
    tool(&dir, ".git/hooks/pre-commit", &hook);
    let kinds: [(usize, bool, &[&str]); 3] = [
        (3, true, &["commit", "-q", "-m", "plain"]),
        (2, false, &["commit", "-q", "-a", "-m", "all"]),
        (
            1,
            false,
            &["commit", "-q", "--only", "src/legacy.rs", "-m", "only"],
        ),
    ];
    for (left, staged, kind) in kinds {
        put(&dir, "src/legacy.rs", &OVER_LIMIT.repeat(left));
        if staged {
            assert!(git(&dir, &["add", "src/legacy.rs"]).status.success());
        }
        let made = git(&dir, kind);
        assert!(
            made.status.success(),
            "{}",
            String::from_utf8_lossy(&made.stderr)
        );
        assert_eq!(slop_record(&dir), u64::try_from(left).ok(), "{kind:?}");
        let status = git(&dir, &["status", "--porcelain", "--", record]);
        assert_eq!(String::from_utf8_lossy(&status.stdout), "", "{kind:?}");
        let committed = git(&dir, &["diff", "--quiet", "HEAD", "--", record]);
        assert!(
            committed.status.success(),
            "{kind:?}: the commit holds the record"
        );
    }
}

/// A run refuses a config that does not read, so `gates` and `message` refuse it too.
#[test]
fn a_config_that_does_not_read_is_refused_and_gates_shows_each_stage() {
    let config = ".chock/config.json";
    let retired = r#"{"version": 1, "enabled": ["binsize"], "at_ci": ["binsize"]}"#;
    let dir = project(
        "gates-config",
        &[(config, retired), ("MSG", "Add a test\n")],
    );
    for args in [&["gates"][..], &["message", "MSG"]] {
        let ran = chock(&dir, args);
        assert_eq!(ran.code, 2, "{args:?}");
        says(&ran.err, "unknown field `at_ci`");
    }

    put(
        &dir,
        config,
        r#"{"version": 1, "enabled": [], "stage": {"binsize": "ci"}}"#,
    );
    let doc = &json_of(&exits(&dir, &["gates", "--json"], 0));
    let rows = doc["gates"].as_array().unwrap();
    let stage = |name: &str| rows.iter().find(|row| row["gate"] == name).unwrap()["stage"].clone();
    assert_eq!(stage("binsize"), serde_json::json!("ci"));
    assert_eq!(stage("lint"), serde_json::json!("push"));
    assert_eq!(stage("slop"), serde_json::json!("commit"));
}

/// Off a project a run uses the default set, so `gates` reports those gates as on.
#[test]
fn gates_says_which_are_on_and_falls_back_to_the_set_a_run_would_use() {
    let outside = Path::new("/");
    let doc = &json_of(&exits(outside, &["gates", "--json"], 0));
    let enforced: Vec<&str> = chock::gates::enforced().iter().map(|g| g.name).collect();
    for row in doc["gates"].as_array().unwrap() {
        let name = row["gate"].as_str().unwrap();
        assert_eq!(
            row["enabled"],
            serde_json::json!(enforced.contains(&name)),
            "{name}"
        );
    }

    // The text gives the same answer as the JSON.
    let text = exits(outside, &["gates"], 0);
    for line in text.out.lines() {
        let mut words = line.split_whitespace();
        let (state, name) = (words.next().unwrap(), words.next().unwrap());
        assert_eq!(
            state,
            if enforced.contains(&name) {
                "on"
            } else {
                "off"
            },
            "{name}"
        );
    }
}

/// The filesystem root is the one directory with no `Cargo.toml` above it: a scratch tree under
/// `target/` would find chock's own manifest and be judged part of this project.
#[test]
fn a_command_run_outside_a_rust_project_names_the_manifest_it_could_not_find() {
    let outside = Path::new("/");
    assert!(
        !outside.join("Cargo.toml").is_file(),
        "the filesystem root holds a Cargo.toml, so this case proves nothing"
    );
    for args in [
        vec!["doctor"],
        vec!["run", "slop"],
        vec!["baseline", "slop"],
        vec!["explain", "slop"],
    ] {
        let ran = chock(outside, &args);
        assert_eq!(ran.code, 2, "{args:?}: {}", ran.err);
        says(
            &ran.err,
            "chock: no Cargo.toml here or in any parent — chock runs inside a Rust project",
        );
    }
}

/// `init --local` measures every gate before enabling any, so only its refusals are exercised
/// here: a passing case would run cargo over the fixture and take minutes.
#[test]
fn init_refuses_what_it_cannot_do_before_writing_anything() {
    let dir = project("init-refusals", &[]);
    let said = ["chock init: unknown option `--deep`"];
    refused(&dir, &["init", "--deep"], &said);
    assert!(
        !dir.join("deny.toml").exists(),
        "init wrote a file despite refusing the option"
    );

    let said =
        ["chock init: no Cargo.toml here or in any parent — chock installs into a Rust project"];
    refused(Path::new("/"), &["init", "--local"], &said);
}

/// `--global` reads its pins before any install, so a pin file it cannot read or parse stops it
/// on every system with no tool started. A directory of that name is a file no system can read.
#[test]
fn init_global_stops_at_a_pin_file_it_cannot_read_or_parse() {
    let dir = project("init-pins", &[]);
    std::fs::create_dir_all(dir.join("tool-versions.env")).unwrap();
    let said = ["chock init: cannot read ", "tool-versions.env: "];
    refused(&dir, &["init", "--global"], &said);

    std::fs::remove_dir(dir.join("tool-versions.env")).unwrap();
    put(&dir, "tool-versions.env", "CARGO_MUTEST_VERSION\n");
    let said = ["tool-versions.env: line 1: expected KEY=VALUE, found `CARGO_MUTEST_VERSION`"];
    refused(&dir, &["init", "--global"], &said);
}

/// Read from the binary, so the gate reference cannot drift from the registry.
#[test]
fn the_gate_reference_names_every_gate_the_binary_has() {
    let listed = chock(repo(), &["gates"]);
    // The first column says whether the gate is on, so the name is the second word.
    let gates: Vec<&str> = listed
        .out
        .lines()
        .filter_map(|line| line.split_whitespace().nth(1))
        .collect();
    assert!(gates.len() > 20, "only {} gates listed", gates.len());

    let named: Vec<String> = gate_reference().into_iter().map(|(name, _)| name).collect();
    // The README names each gate once more, in its table by topic.
    let readme = read(repo(), "README.md");
    for gate in &gates {
        let in_reference = named.iter().any(|name| name == gate);
        assert!(in_reference, "{gate} is not named in {GATE_REFERENCE}");
        let in_readme = readme.contains(&format!("`{gate}`"));
        assert!(in_readme, "{gate} is not named in README.md");
    }
    // The other direction: no row for a gate the binary no longer has.
    for name in &named {
        let gate = gates.contains(&name.as_str());
        assert!(gate, "{name} is named in {GATE_REFERENCE} but not a gate");
    }
}

#[test]
fn the_gate_reference_files_every_gate_under_the_kind_the_binary_gives_it() {
    let mut ratchets = ratchet_names(&chock(repo(), &["gates", "--json"]).out);
    assert!(ratchets.len() > 10, "only {} ratchet(s)", ratchets.len());

    let mut ticked: Vec<String> = gate_reference()
        .into_iter()
        .filter(|(_, ratchet)| *ratchet)
        .map(|(name, _)| name)
        .collect();
    ratchets.sort();
    ticked.sort();
    assert_eq!(
        ticked, ratchets,
        "the ratchet column of {GATE_REFERENCE} disagrees with the binary"
    );
}

const GATE_REFERENCE: &str = "docs/gates.md";

/// chock's own checkout, whose docs and config these tests read.
fn repo() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// Each row of the gate reference's tables, with whether its ratchet column is ticked.
fn gate_reference() -> Vec<(String, bool)> {
    gate_rows(&read(repo(), GATE_REFERENCE))
}

/// Each row of the reference's gate tables, with whether its ratchet column is ticked. Only tables
/// headed `| gate | ratchet | trips when` count: `coverage` also names a command in another.
fn gate_rows(readme: &str) -> Vec<(String, bool)> {
    let mut rows = Vec::new();
    let mut in_gate_table = false;
    for line in readme.lines() {
        let row = line.trim();
        if row.starts_with("| gate | ratchet | trips when") {
            in_gate_table = true;
            continue;
        }
        if !row.starts_with('|') {
            in_gate_table = false;
            continue;
        }
        let cells: Vec<&str> = row.split('|').map(str::trim).collect();
        if in_gate_table
            && let [_, name, ratchet, ..] = cells.as_slice()
            && let Some(name) = name.strip_prefix('`').and_then(|n| n.strip_suffix('`'))
        {
            rows.push((name.to_string(), *ratchet == "✓"));
        }
    }
    rows
}

/// The gates `chock gates --json` calls ratchets, read by field: column order is for display.
fn ratchet_names(json: &str) -> Vec<String> {
    json.lines()
        .map(str::trim)
        .fold((None, Vec::new()), |(named, mut found), line| {
            if let Some(rest) = line.strip_prefix("\"gate\": \"") {
                return (rest.split('"').next().map(str::to_string), found);
            }
            if line.starts_with("\"ratchet\": true")
                && let Some(name) = named.clone()
            {
                found.push(name);
            }
            (named, found)
        })
        .1
}

/// The prose counts the gates by hand, so a gate added without an edit there leaves a wrong count.
#[test]
fn the_docs_count_the_gates_the_binary_has() {
    let config: &serde_json::Value =
        &serde_json::from_str(&read(repo(), ".chock/config.json")).unwrap();
    let enabled = config["enabled"].as_array().unwrap();
    let left_out: Vec<&str> = chock::gates::registry()
        .iter()
        .map(|gate| gate.name)
        .filter(|name| !enabled.iter().any(|on| on == name))
        .collect();
    assert_eq!(left_out, ["shellcheck"], "chock's own config");

    let total = chock::gates::registry().len();
    let enforced = chock::gates::enforced().len();
    let off = total - enforced;
    let local = config["local_only"].as_array().map_or(0, Vec::len);
    // A rewrap moves the line breaks, so the docs are read as one line of words.
    let docs = [read(repo(), "README.md"), read(repo(), GATE_REFERENCE)].join("\n");
    let words = docs.split_whitespace().collect::<Vec<_>>().join(" ");
    for sentence in [
        format!("with {total} gates and gives one answer"),
        format!("{total} gates: {enforced} are on by default and {off} are opt-in."),
        format!("{total} gates, {enforced} on by default and {off} opt-in."),
        "chock turns on every gate for itself but `shellcheck`".to_string(),
        format!("leaves out the {local} gates that read Outpost's graph"),
    ] {
        assert!(words.contains(&sentence), "not in the docs: {sentence}");
    }
}

/// CI once named its gates by hand and fell ten behind.
#[test]
fn ci_runs_every_gate_rather_than_a_list_that_goes_stale() {
    let workflow = read(repo(), ".github/workflows/ci.yml");
    let named: Vec<&str> = workflow
        .lines()
        .filter_map(|line| line.trim().strip_prefix("run: chock run "))
        .filter(|rest| !rest.starts_with("--"))
        .collect();
    assert!(
        named.is_empty(),
        "CI names gates instead of running them all: {named:?}"
    );
    // `--ci` leaves out only what the config's `local_only` names. The job with every gate may
    // skip a slow one only where a job of its own runs it.
    let skipped = workflow
        .lines()
        .find_map(|line| line.trim().strip_prefix("run: chock run --ci --skip="));
    assert!(skipped.is_some(), "no job runs the whole set its tier can");
    for gate in skipped.unwrap_or_default().split(',') {
        assert!(
            workflow.lines().map(str::trim).any(|line| {
                line.trim_start_matches("run: ")
                    .starts_with("chock run --ci")
                    && line.split_whitespace().any(|word| word == gate)
            }),
            "the job with every gate skips `{gate}`, and no job runs it"
        );
    }
}

/// A scratch project with `slop` on; without it, an edited file answers to chock's own tree.
fn set_up(dir: Scratch) -> Scratch {
    turn_on(&dir, &["slop"]);
    dir
}

/// The mistake this catches at the keystroke: an item inserted between a doc comment and the
/// thing it documents merges the two blocks, and the merged block is over the limit.
#[test]
fn edited_reports_a_file_at_its_line_and_says_nothing_about_a_clean_one() {
    let dir = set_up(project(
        "edited-one",
        &[("src/bad.rs", OVER_LIMIT), ("src/good.rs", AT_LIMIT)],
    ));
    let bad = exits(&dir, &["edited", "src/bad.rs"], 1);
    assert!(bad.out.contains("src/bad.rs:1"), "{}", bad.out);
    let good = exits(&dir, &["edited", "src/good.rs"], 0);
    assert_eq!(good.out, "");
    // A font is no text, so no rule reads it, and the files named after it are still checked.
    std::fs::write(dir.join("src/font.woff2"), b"wOF2\0\x01\xff\xfe").unwrap();
    let font = exits(&dir, &["edited", "src/font.woff2", "src/bad.rs"], 1);
    assert!(font.out.contains("src/bad.rs:1"), "{}", font.out);
    assert_eq!(exits(&dir, &["edited", "src/font.woff2"], 0).out, "");
    // With no path, `edited` says what it takes, and a path it cannot open is not clean.
    refused(&dir, &["edited"], &["one or more paths"]);
    refused(&dir, &["edited", "src/gone.rs"], &["cannot read"]);
}

/// The hook hands chock the editor's own JSON, so nothing between them needs `jq`. Its answer goes
/// to stderr with exit 2: measured, an exit 1 on stdout reached nobody, and the agent kept writing.
#[test]
fn the_hook_reads_the_file_the_editor_names_and_answers_where_the_agent_hears_it() {
    let dir = set_up(project("edited-hook", &[("src/bad.rs", OVER_LIMIT)]));
    let ran = hook(&dir, "Edit", Path::new("src/bad.rs"));
    assert_eq!((ran.code, ran.out.as_str()), (2, ""));
    assert!(ran.err.contains("src/bad.rs:1"), "{}", ran.err);
    // A write chock has no rule for is quiet.
    let quiet = hook(&dir, "Write", Path::new("logo.png"));
    assert_eq!((quiet.code, quiet.out.as_str()), (0, ""));
}

/// Feeds the editor hook the JSON of a `tool` call on `file`.
fn hook(dir: &Path, tool: &str, file: &Path) -> Ran {
    let file = file.display().to_string().replace('\\', "\\\\");
    let json = format!(r#"{{"tool_name":"{tool}","tool_input":{{"file_path":"{file}"}}}}"#);
    fed(dir, &HOOK, json)
}

/// What the hook and a direct `chock edited` say of `file`, from a project of their own.
fn hooked_and_asked(name: &str, tool: &str, file: &Path) -> (Ran, Ran) {
    let dir = project(name, &[]);
    let hooked = hook(&dir, tool, file);
    (hooked, chock(&dir, &["edited", file.to_str().unwrap()]))
}

#[test]
// test-lint: allow(escapes-the-run-dir) — must sit outside chock's own tree, and is removed
fn the_hook_is_silent_about_a_file_no_project_holds_and_a_direct_ask_still_judges_it() {
    let outside = std::env::temp_dir().join(format!("chock-outside-{}.rs", std::process::id()));
    std::fs::write(&outside, OVER_LIMIT).unwrap();
    let (hooked, asked) = hooked_and_asked("edited-hook-outside", "Write", &outside);
    std::fs::remove_file(&outside).unwrap();
    assert_eq!((hooked.code, hooked.err.as_str()), (0, ""));
    says(&exited(asked, 1).out, "comment block of 3 lines");
}

/// A global hook fires in crates that never ran `init`, and must leave no `.chock` there.
#[test]
// test-lint: allow(escapes-the-run-dir) — must sit outside chock's own tree, and is removed
fn the_hook_is_silent_in_a_crate_not_set_up_for_chock() {
    // Outside chock's own tree, which is set up and would hold the file otherwise.
    let crate_dir = std::env::temp_dir().join(format!("chock-unadopted-{}", std::process::id()));
    put(&crate_dir, "Cargo.toml", MANIFEST);
    put(&crate_dir, "src/bad.rs", OVER_LIMIT);
    let bad = crate_dir.join("src/bad.rs");
    let (hooked, asked) = hooked_and_asked("edited-hook-unadopted", "Edit", &bad);
    let left = crate_dir.join(".chock").exists();
    std::fs::remove_dir_all(&crate_dir).unwrap();
    assert_eq!((hooked.code, hooked.err.as_str()), (0, ""));
    assert!(
        !left,
        "chock wrote a `.chock` into a crate that never ran init"
    );
    exited(asked, 1);
}

/// A gate name chock does not have is refused, not written into the config.
#[test]
fn switching_a_gate_on_and_off_is_recorded_in_the_project_config() {
    let dir = project("switch-gates", &[("src/lib.rs", "pub fn f() {}\n")]);
    // Switching a gate on in a project that never ran `init` would write a config nothing decided.
    refused(&dir, &["enable", "slop"], &["chock init --local"]);
    put(
        &dir,
        ".chock/config.json",
        "{\"version\": 1, \"enabled\": [\"lint\"]}\n",
    );
    exits(&dir, &["enable", "slop"], 0);
    let config = read(&dir, ".chock/config.json");
    says(&config, "\"slop\"");
    exits(&dir, &["disable", "slop"], 0);
    let after = config_of(&dir);
    assert!(!after.is_on("slop"), "it is still on: {after:?}");
    assert_eq!(
        after.left_off.get("slop").map(String::as_str),
        Some("switched off by hand"),
        "switching it off is a decision the config keeps"
    );
    refused(&dir, &["enable", "sloop"], &["sloop"]);
}

/// A config a person wrote keeps its order and spelling, so the diff of `chock enable` is the switch.
#[test]
fn switching_a_gate_on_changes_only_the_list_of_gates() {
    let dir = project("switch-in-place", &[("src/lib.rs", "pub fn f() {}\n")]);
    let written = "{\n  \"version\": 1,\n  \"runner\": [\"cargo\", \"test\"],\n  \"enabled\": \
                   [\"lint\"],\n  \"left_off\": {\"typos\": \"kept\"}\n}\n";
    put(&dir, ".chock/config.json", written);
    exits(&dir, &["enable", "slop"], 0);
    assert_eq!(
        read(&dir, ".chock/config.json"),
        written.replace("[\"lint\"]", "[\n    \"lint\",\n    \"slop\"\n  ]")
    );
}

/// `chock stage` records a stage other than the default, and its default removes the entry.
#[test]
fn staging_a_gate_records_only_a_stage_other_than_its_default() {
    let dir = project("stage-in-place", &[("src/lib.rs", "pub fn f() {}\n")]);
    put(
        &dir,
        ".chock/config.json",
        r#"{"version": 1, "enabled": ["binsize"]}"#,
    );
    let config = || read(&dir, ".chock/config.json");
    let ci = exits(&dir, &["stage", "binsize", "ci"], 0);
    says(&ci.out, "binsize      runs at ci");
    says(&config(), "\"binsize\": \"ci\"");
    says(
        &chock(&dir, &["stage", "binsize", "ci"]).out,
        "already runs at ci",
    );
    let manual = chock(&dir, &["stage", "typos", "manual"]);
    says(&manual.out, "only `chock run` does");
    exits(&dir, &["stage", "binsize", "push"], 0);
    assert!(!config().contains("binsize\": \""), "{}", config());
}

/// `chock message` is what the commit-msg hook runs, so the rule must also hold by hand. A hook
/// declared at the top of a repository judges the project below it by that project's own rules.
#[test]
fn a_commit_message_is_checked_by_hand_and_by_the_hook_of_a_project_below_the_top() {
    let below = [
        ("sub/Cargo.toml", MANIFEST),
        ("sub/src/lib.rs", "pub fn f() {}\n"),
    ];
    let top = project("hook-below", &below);
    let dir = project("message-by-hand", &[("src/lib.rs", "pub fn f() {}\n")]);
    // A file or a project that is not there is a hook chock could not run, not one that passed.
    let cases: [(&Path, &[&str], &[&str], &str); 2] = [
        (
            &top,
            &["hook", "commit-msg", "--project", "sub"],
            &["hook", "commit-msg", "--project", "gone", "good.txt"],
            "no Cargo.toml there",
        ),
        (
            &dir,
            &["message"],
            &["message", "nowhere.txt"],
            "cannot read nowhere.txt",
        ),
    ];
    for (dir, asked, gone, said) in cases {
        std::fs::write(dir.join("good.txt"), "A subject that says what changed\n").unwrap();
        std::fs::write(dir.join("bad.txt"), format!("{}\n", "x".repeat(200))).unwrap();
        exits(dir, &[asked, &["good.txt"]].concat(), 0);
        let bad = exits(dir, &[asked, &["bad.txt"]].concat(), 1);
        says(&bad.err, "subject");
        refused(dir, gone, &[said]);
    }
}

const WORKSPACE: &str = "[workspace]\nmembers = [\"one\", \"two\"]\nresolver = \"2\"\n";

const MEMBER: &str = "[package]\nname = \"NAME\"\nversion = \"0.0.0\"\nedition = \"2021\"\n";

/// `wiring` reports a check that passes here but is off; after `init` there must be none.
#[test]
fn after_init_the_wiring_gate_passes_on_every_shape_of_project() {
    for shape in ["single", "workspace", "no-tests", "nested-sources"] {
        let dir = scratch(&format!("init-shape-{shape}"));
        match shape {
            "workspace" => {
                put(&dir, "Cargo.toml", WORKSPACE);
                for member in ["one", "two"] {
                    put(
                        &dir,
                        &format!("{member}/Cargo.toml"),
                        &MEMBER.replace("NAME", member),
                    );
                    put(
                        &dir,
                        &format!("{member}/src/lib.rs"),
                        "pub fn f() -> u32 {\n    1\n}\n",
                    );
                }
            }
            "nested-sources" => {
                put(&dir, "Cargo.toml", MANIFEST);
                put(&dir, "src/lib.rs", "pub mod deep;\n");
                put(&dir, "src/deep/mod.rs", "pub fn f() -> u32 {\n    1\n}\n");
            }
            _ => {
                put(&dir, "Cargo.toml", MANIFEST);
                put(&dir, "src/lib.rs", "pub fn f() -> u32 {\n    1\n}\n");
            }
        }
        first_commit(&dir);

        let init = chock(&dir, &["init", "--local", "--fast"]);
        assert_eq!(init.code, 0, "{shape}: {}{}", init.out, init.err);
        // The invariant: whatever init chose, nothing that would pass here is left switched off.
        let wired = chock(&dir, &["run", "wiring"]);
        assert_eq!(
            wired.code, 0,
            "{shape}: init left a gate off\n{}{}",
            wired.out, wired.err
        );
    }
}

/// A config an older chock wrote lacks the gates added since. `wiring` refuses a passing gate left
/// off, so init run again switches those on rather than the next commit refusing.
#[test]
fn init_run_again_switches_on_a_gate_newer_than_the_config_that_wiring_asks_for() {
    let dir = project("init-newer-gate", &[("src/lib.rs", "pub fn f() {}\n")]);
    first_commit(&dir);
    exits(&dir, &["init", "--local", "--fast"], 0);
    let path = dir.join(chock::project::config::FILE);
    let mut config: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    (config.get_mut("enabled").unwrap())
        .as_array_mut()
        .unwrap()
        .retain(|gate| gate != "lean" && gate != "splits");
    std::fs::write(&path, config.to_string()).unwrap();

    let again = exits(&dir, &["init", "--local", "--fast"], 0);
    says(&again.out, "switched on lean splits");
    exits(&dir, &["run", "wiring"], 0);
}

#[test]
fn init_keeps_a_broken_core_check_enabled_and_the_next_run_reports_it() {
    let dir = project("init-broken-module", &[("src/lib.rs", "mod absent;\n")]);
    let init = exits(&dir, &["init", "--local", "--fast"], 0);
    says(&init.out, "a required gate, and it trips today:");
    says(&init.out, "On does not mean passed");
    assert!(config_of(&dir).is_on("modcheck"));
    let gate = first_gate(&exits(&dir, &["run", "modcheck", "--json"], 1).out);
    assert_eq!(
        (gate.gate.as_str(), gate.verdict),
        ("modcheck", Verdict::Tripped)
    );
    let found = gate.findings.first().unwrap();
    assert_eq!(found.item.as_deref(), Some("absent"));
    assert!(found.message.contains("names no file"));
}

#[test]
fn init_retains_unreadable_source_checks_without_turning_on_opt_in_tools() {
    let dir = project(
        "init-unreadable-source",
        &[("src/lib.rs", "fn broken( {\n")],
    );
    let init = exits(&dir, &["init", "--local", "--fast"], 0);
    says(&init.out, "on, error modcheck");
    says(&init.out, "on, error source");
    let config = config_of(&dir);
    assert!(config.is_on("modcheck"));
    assert!(config.is_on("source"));
    assert!(!config.is_on("mutest"));
    assert!(!config.is_on("bsize"));
    assert!(
        !config.is_on("test"),
        "--fast remains an explicit scope choice"
    );
    let gate = first_gate(&exits(&dir, &["run", "modcheck", "--json"], 2).out);
    assert_eq!(gate.verdict, Verdict::CannotRun);
    let why = gate.cannot_run_reason.as_deref().unwrap();
    assert!(why.contains("src/lib.rs"), "{why}");
}

/// Whether the fixture mutation tool says a test harness did not build.
#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Harness {
    /// Every test harness built.
    Built,
    /// One test harness did not build, so its mutations were not evaluated.
    Broken,
}

/// A controlled child replaces Cargo for these tests. PATH is isolated in that child, so the installed
/// mutation tool is never invoked and test output cannot be mistaken for a live measurement.
#[cfg(unix)]
fn mutation_tool(dir: &Path, args: &[&str], exit: &str, harness: Harness, code: i32) -> Ran {
    tool(
        dir,
        "bin/cargo",
        r#"#!/bin/sh
case "$*" in
  --version) printf 'cargo 1.98.1\n'; exit 0 ;;
  'mutest --version') printf 'cargo-mutest fixture\n'; exit 0 ;;
  'mutest run --help') printf '      --require-progress\n'; exit 0 ;;
  'mutest run --call-graph-depth-limit 3 --isolate all --parallel-mutants --metadata-out-root-dir='*) ;;
  'metadata --no-deps --format-version 1') printf '%s\n' '{"workspace_default_members":["fixture"],"packages":[{"id":"fixture","name":"fixture","targets":[{"name":"fixture","kind":["lib"],"test":true},{"name":"commands","kind":["test"],"test":true}]}]}'; exit 0 ;;
  *) printf 'unexpected invocation\n' >&2; exit 1 ;;
esac
for arg; do
  case $arg in --metadata-out-root-dir=*) results=${arg#*=} ;; esac
done
if [ -n "$MUTEST_PROGRESS_DIR" ]; then
  umask 077
  instance=0123456789abcdef0123456789abcdef
  file="$MUTEST_PROGRESS_DIR/$MUTEST_PROGRESS_NONCE-$$-$instance.jsonl"
  IFS= read -r status < /proc/$$/stat
  exe=$(/usr/bin/readlink /proc/$$/exe)
  status=${status##*) }
  set -- $status
  shift 19
  ticks=$1
  prefix="\"schema\":\"mutest-progress\",\"version\":1,\"nonce\":\"$MUTEST_PROGRESS_NONCE\",\"instance_id\":\"$instance\""
  printf '{%s,"event":"header","seq":0,"elapsed_ms":0,"pid":%s,"process_start":{"kind":"linux-proc-starttime","ticks":%s},"exe":"%s","record_limit_bytes":16384,"file_limit_bytes":67108864}\n' "$prefix" "$$" "$ticks" "$exe" > "$file"
  printf '{%s,"event":"phase","seq":1,"elapsed_ms":0,"phase":"evaluation"}\n' "$prefix" >> "$file"
fi
printf '%s\n' 'warning: integration test `commands` links no mutant crate, so no mutation can reach its tests' >&2
/bin/mkdir -p "$results/fixture/lib"
printf '%s\n' '{"mutations":[{"mutation_id":1,"mutation_op":"eq_op_invert","display_name":"flips a comparison","origin_span":{"path":"src/lib.rs","begin":[1,1],"end":[1,5]}}]}' > "$results/fixture/lib/mutations.json"
printf '%s\n' '{"mutation_runs":[{"mutation_detection_matrix":{"overall_detections":"-"}}]}' > "$results/fixture/lib/evaluation.json"
printf '%s\n' 'mutations: 90%. 9 detected (0 timed out; 0 crashed); 1 undetected; 10 total'
if [ "$FIXTURE_FAILED" = yes ]; then
  printf '%s\n' 'error: the test harness of `launch` in package `fixture` did not build, so none of its mutations were evaluated' >&2
fi
# mutest writes the terminal event last; chock stops reading at one that reports an abnormal exit.
if [ -n "$MUTEST_PROGRESS_DIR" ]; then
  printf '{%s,"event":"terminal","seq":2,"elapsed_ms":0,"status":"completed","exit_code":%s}\n' "$prefix" "$FIXTURE_EXIT" >> "$file"
fi
exit "$FIXTURE_EXIT"
"#,
    );
    let failed = if harness == Harness::Broken {
        "yes"
    } else {
        "no"
    };
    let env = [("FIXTURE_EXIT", exit), ("FIXTURE_FAILED", failed)];
    with_tools(dir, args, &env, code)
}

/// Runs chock with only the fake tools of `dir/bin` on `PATH`, and asserts it exits with `code`.
#[cfg(unix)]
fn with_tools(dir: &Path, args: &[&str], env: &[(&str, &str)], code: i32) -> Ran {
    exited(tools(dir, args, env), code)
}

/// Runs `gate` alone with the fake tools and `env`, and gives its report.
#[cfg(unix)]
fn report_of(dir: &Path, gate: &str, env: &[(&str, &str)], code: i32) -> GateReport {
    let result = with_tools(dir, &["run", gate, "--json"], env, code);
    gate_of(&parsed(&result.out), gate).clone()
}

/// Runs chock with only the fake tools of `dir/bin` on `PATH`.
#[cfg(unix)]
fn tools(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Ran {
    ran(binary(dir, args)
        .env("PATH", dir.join("bin"))
        .envs(env.iter().copied()))
}

/// Writes the fake tool at `path` under `dir`, ready to run.
#[cfg(unix)]
fn tool(dir: &Path, path: &str, script: &str) {
    put(dir, path, script);
    make_runnable(&dir.join(path));
}

/// The calls that the fake tools of `dir` logged, one on each line.
#[cfg(unix)]
fn calls(dir: &Path) -> String {
    read(dir, "calls")
}

/// The text of the file at `path` under `dir`.
fn read(dir: &Path, path: &str) -> String {
    std::fs::read_to_string(dir.join(path)).unwrap()
}

#[cfg(unix)]
fn coverage_project(name: &str) -> Scratch {
    let dir = project(name, &[("src/lib.rs", "pub fn f() {}\n")]);
    put(
        &dir,
        "bin/coverage",
        r#"#!/bin/sh
printf 'coverage\n' >> calls
if [ "$FIXTURE_FAILED" = yes ]; then
  printf 'FAIL [0.001s] fixture fails_to_measure\n'
  printf 'error: test run failed\n' >&2
  exit 1
fi
printf 'SF:src/lib.rs\nDA:1,%s\nend_of_record\n' "$FIXTURE_HITS" > "$1"
"#,
    );
    tool(
        &dir,
        "bin/cargo",
        r#"#!/bin/sh
nothing='{"entries":[]}'
report='crap --lcov lcov.info --workspace --format json --exclude build.rs'
report="$report --exclude **/tests.rs --exclude **/*_tests.rs --exclude **/tests/**"
case "$*" in
  --version | 'crap --version') printf 'cargo fixture\n';;
  "$report --sort file" | "$report --baseline .chock/crap-baseline"*'.json --fail-regression')
    printf 'crap\n' >> calls
    printf '%s\n' "${FIXTURE_CRAP:-$nothing}";;
  *) printf 'unexpected invocation\n' >&2; exit 1;;
esac
"#,
    );
    make_runnable(&dir.join("bin/coverage"));
    put_record(&dir, "coverage", "uncovered line(s)", &[("src/lib.rs", 1)]);
    let config = Config::of(["coverage", "crap"]).with_coverage(["bin/coverage", "{lcov}"]);
    put_config(&dir, &config);
    put(
        &dir,
        &chock::gates::coverage::crap::baseline(),
        r#"{"entries":[]}"#,
    );
    dir
}

/// The stand-in records the rule file chock names and the first line it holds during the run.
#[cfg(unix)]
#[test]
fn typos_is_given_the_rule_for_hex_ids_in_a_file_that_is_gone_after_the_run() {
    let seen = "for a; do [ \"$n\" = y ] && f=\"$a\"; n=; [ \"$a\" = --config ] && n=y; done";
    let shown = "[ -z \"$f\" ] && echo fixture && exit 0\nread -r first < \"$f\"";
    let script = format!("#!/bin/sh\n{seen}\n{shown}\necho \"$f $first\" > asked\n");
    let dir = project("typos-rules", &[("src/lib.rs", "")]);
    tool(&dir, "bin/typos", &script);
    turn_on(&dir, &["typos"]);
    with_tools(&dir, &["run", "typos", "--json"], &[], 0);
    let asked = read(&dir, "asked");
    let (file, first) = asked.trim_end().rsplit_once(' ').unwrap();
    assert_eq!(first, "[default]");
    assert!(!Path::new(file).exists(), "{file}");
}

#[cfg(unix)]
#[test]
fn coverage_and_crap_share_only_the_report_from_their_own_invocation() {
    let dir = coverage_project("coverage-shared");
    let checks = [
        ["run", "coverage", "crap", "--json"],
        ["run", "crap", "coverage", "--json"],
    ];
    let mut expected = String::new();
    for args in checks {
        let result = with_tools(&dir, &args, &[("FIXTURE_HITS", "0")], 0);
        let report = parsed(&result.out);
        assert_eq!(gate_of(&report, "coverage").measured, Some(1));
        assert_eq!(gate_of(&report, "crap").verdict, Verdict::Pass);
        expected.push_str("coverage\ncrap\n");
        assert_eq!(calls(&dir), expected);
    }
    with_tools(
        &dir,
        &["baseline", "coverage", "crap"],
        &[("FIXTURE_HITS", "1")],
        0,
    );
    expected.push_str("coverage\ncrap\n");
    assert_eq!(calls(&dir), expected);
}

#[cfg(unix)]
#[test]
fn baseline_crap_keeps_a_higher_score_on_record_until_lower_asks_for_the_measured_one() {
    let (dir, record) = crap_project("crap-lower");
    let scored = |crap: f64| {
        serde_json::json!({"entries": [{"file": "src/lib.rs", "function": "f", "line": 1, "crap": crap}]})
            .to_string()
    };
    std::fs::write(&record, scored(20.0)).unwrap();
    let measured = scored(6.0);
    let env = [("FIXTURE_HITS", "1"), ("FIXTURE_CRAP", measured.as_str())];
    let on_record = || crap_held(&record);
    let kept = with_tools(&dir, &["baseline", "crap"], &env, 0);
    assert!(kept.out.contains("  recorded  crap "), "{}", kept.out);
    assert_eq!(on_record(), Some(20.0));
    let lowered = with_tools(&dir, &["baseline", "--lower", "crap"], &env, 0);
    assert!(lowered.out.contains("  lowered   crap "), "{}", lowered.out);
    assert_eq!(on_record(), Some(6.0));
}

#[cfg(unix)]
#[test]
fn a_local_run_with_no_crap_record_writes_the_first_one_from_the_scores_of_today() {
    let (dir, record) = crap_project("crap-first-record");
    std::fs::remove_file(&record).unwrap();
    let measured =
        r#"{"entries":[{"file":"src/lib.rs","function":"f","line":1,"coverage":0.0,"crap":6.0}]}"#;
    let env = [("FIXTURE_HITS", "0"), ("FIXTURE_CRAP", measured)];
    let first = with_tools(&dir, &["run", "coverage", "crap"], &env, 0);
    says(
        &first.err,
        "chock: wrote the first record for crap; commit ",
    );
    assert_eq!(crap_held(&record), Some(6.0));
}

/// A coverage project, and the path of its crap record.
#[cfg(unix)]
fn crap_project(name: &str) -> (Scratch, std::path::PathBuf) {
    let dir = coverage_project(name);
    let record = dir.join(chock::gates::coverage::crap::baseline());
    (dir, record)
}

/// The score of the first function in the crap record at `record`.
#[cfg(unix)]
fn crap_held(record: &Path) -> Option<f64> {
    let held = std::fs::read_to_string(record).unwrap();
    let held: serde_json::Value = serde_json::from_str(&held).unwrap();
    held.pointer("/entries/0/crap")?.as_f64()
}

#[test]
fn a_local_run_adopts_orphan_debt_without_weakening_missing_module_checks() {
    let dir = project(
        "adopt-orphans",
        &[
            ("src/lib.rs", "mod missing;\n"),
            ("src/orphan.rs", "pub fn old() {}\n"),
        ],
    );
    let config = Config::of(["modcheck"]);
    put_config(&dir, &config);
    // A module that names no file is no debt to record, so it fails with no record written.
    let unresolved = exits(&dir, &["run", "modcheck", "--json"], 1);
    says(&unresolved.out, "names no file");
    assert!(!dir.join(chock::run::baseline::FILE).exists());
    put(&dir, "src/lib.rs", "pub fn f() {}\n");
    // CI writes no record, so there the orphan fails.
    exits(&dir, &["run", "modcheck", "--ci", "--json"], 1);
    assert!(!dir.join(chock::run::baseline::FILE).exists());
    let first = exits(&dir, &["run", "modcheck", "--json"], 0);
    says(&first.err, "chock: wrote the first record for modcheck");
    let baseline = read(&dir, chock::run::baseline::FILE);
    let adopted = exits(&dir, &["run", "modcheck", "--json"], 0);
    assert_eq!(gate_of(&parsed(&adopted.out), "modcheck").measured, Some(1));
    let new = trips_after(&dir, "modcheck", "src/new.rs", "pub fn new() {}\n");
    says(&new.out, "src/new.rs");
    let broken = trips_after(&dir, "modcheck", "src/lib.rs", "mod missing;\n");
    says(&broken.out, "names no file");
    let said = ["cannot baseline unresolved correctness failures"];
    refused(&dir, &["baseline", "modcheck"], &said);
    assert_eq!(read(&dir, chock::run::baseline::FILE), baseline);
    assert_eq!(
        read(&dir, chock::project::config::FILE),
        document::render(&config)
    );
}

#[test]
fn feature_debt_can_be_adopted_but_a_new_feature_issue_cannot_hide_in_it() {
    let dir = lib_on("adopt-features", &["features"]);
    let manifest = format!("{MANIFEST}\n[features]\nstale = []\n");
    put(&dir, "Cargo.toml", &manifest);
    exits(&dir, &["run", "features", "--ci", "--json"], 1);
    exits(&dir, &["baseline", "features"], 0);
    exits(&dir, &["run", "features", "--json"], 0);
    let missing = "#[cfg(feature = \"missing\")] pub fn f() {}\n";
    let grew = trips_after(&dir, "features", "src/lib.rs", missing);
    says(&grew.out, "missing");
}

/// No CI project holds Lean, so this runs `admits` through the binary on each system instead.
#[test]
fn admits_records_a_lean_sorry_and_trips_on_one_more_unchecked_step() {
    let proof = "theorem a : True := sorry\n";
    let dir = project_on("admits", &[("Proofs/A.lean", proof)], &["admits"]);
    exits(&dir, &["run", "admits", "--json"], 0);
    let more = format!("{proof}-- sorry\naxiom b : False\n");
    let grew = trips_after(&dir, "admits", "Proofs/A.lean", &more);
    says(&grew.out, "Proofs/A.lean");
    says(&grew.out, "axiom");
}

/// A gate a filter drops is refused, never an empty or partial success, and CI cannot silently
/// drop a gate named `local_only` either.
#[test]
fn an_explicit_gate_filtered_out_never_becomes_an_empty_or_partial_success() {
    let dir = project("filtered-explicit", &[("src/lib.rs", "pub fn f() {}\n")]);
    for args in [
        vec!["run", "--fast", "lint", "codeslop", "--json"],
        vec!["run", "--fast", "lint", "manifest", "--json"],
    ] {
        let ran = refused(&dir, &args, &["leaves out what you named", "lint"]);
        assert_eq!(ran.out, "", "{args:?}");
        assert!(!dir.join(".chock/last-run.json").exists());
    }
    let local_only = Some(vec!["manifest".to_string()]);
    let config = Config {
        local_only,
        ..Config::of(["manifest"])
    };
    put_config(&dir, &config);
    let said = ["manifest", "leaves out what you named"];
    refused(&dir, &["run", "--ci", "manifest", "--json"], &said);
}

#[test]
fn an_empty_user_run_is_not_the_same_as_a_hook_with_no_assigned_checks() {
    let dir = lib_on("empty-selection", &["test"]);
    let said = ["no gate is left after --fast/--ci"];
    assert_eq!(refused(&dir, &["run", "--fast", "--json"], &said).out, "");
    let hook = exits(&dir, &["hook", "pre-commit"], 0);
    says(&hook.err, "nothing was measured");
    assert!(!dir.join(".chock/last-run.json").exists());
    let valid = parsed(&exits(&dir, &["run", "--fast", "modcheck", "--json"], 0).out);
    assert_eq!(gate_of(&valid, "modcheck").verdict, Verdict::Pass);
}

#[cfg(unix)]
#[test]
fn external_tool_wrappers_preserve_scope_and_execution_failures() {
    let dir = project("tool-wrappers", &[]);
    tool(
        &dir,
        "bin/cargo",
        r#"#!/bin/sh
case "$*" in
  --version | 'acl --version') printf 'cargo fixture\n';;
  'metadata --no-deps --format-version 1')
    printf '{"workspace_root":"%s","workspace_members":["private"],"packages":[{"id":"private","name":"private","manifest_path":"%s/Cargo.toml","publish":[],"targets":[{"name":"app","kind":["bin"]}]}]}\n' "$PWD" "$PWD";;
  'bsize --bin app' | 'acl --no-ui --quiet --fail-on-warnings --features testkit' | 'doc --no-deps --keep-going --workspace --features testkit')
    printf 'measured\n'
    if [ "$FIXTURE_FAILED" = yes ]; then printf 'error: fixture could not inspect\n' >&2; exit 1; fi;;
  *) printf 'unexpected invocation: %s\n' "$*" >&2; exit 1;;
esac
"#,
    );
    turn_on(&dir, &["bsize"]);
    for (failed, verdict, code) in [("no", Verdict::Pass, 0), ("yes", Verdict::CannotRun, 2)] {
        let report = report_of(&dir, "bsize", &[("FIXTURE_FAILED", failed)], code);
        assert_eq!(report.verdict, verdict);
    }
    let mut config = Config::of(["acl"]);
    config.features = Some(vec!["testkit".to_string()]);
    put_config(&dir, &config);
    let linux = cfg!(target_os = "linux");
    let acl = with_tools(
        &dir,
        &["run", "acl", "--json"],
        &[],
        if linux { 0 } else { 2 },
    );
    if !linux {
        says(&acl.err, "this system leaves out what you named: acl;");
    }
    with_tools(&dir, &["run", "doc", "--json"], &[], 0);
    with_tools(
        &dir,
        &["run", "doc", "--json"],
        &[("FIXTURE_FAILED", "yes")],
        2,
    );
    config.all_features = Some(true);
    put_config(&dir, &config);
    let result = with_tools(&dir, &["run", "acl", "--json"], &[], 2);
    if linux {
        says(&result.out, "cannot honor");
    }
    let result = with_tools(&dir, &["run", "bsize", "--json"], &[], 2);
    says(&result.out, "no feature flags");
}

#[cfg(unix)]
#[test]
fn doctor_checks_a_missing_pinned_toolchain_without_installing_it() {
    let rustup = r#"#!/bin/sh
if [ "$*" != 'toolchain list' ]; then exit 7; fi
printf 'stable-x86_64-unknown-linux-gnu (default)\n'
"#;
    let pins = "MUTEST_NIGHTLY=nightly-2026-09-26\n";
    let dir = pinned("missing-nightly", pins, &[("bin/rustup", rustup)]);
    let result = with_tools(&dir, &["doctor", "--json"], &[], 1);
    says(&result.out, "nightly-2026-09-26");
    says(&result.out, "not installed");
    put(
        &dir,
        "bin/rustup",
        "#!/bin/sh\nprintf 'unrecognized output\\n'\n",
    );
    let unreadable = with_tools(&dir, &["doctor", "--json"], &[], 2);
    says(&unreadable.out, "cannot_run_reason");
}

/// A pin of cargo-deny that `LOGGING_CARGO` can fetch or build.
#[cfg(unix)]
const DENY_PIN: &str = "CARGO_DENY_VERSION=0.20.2\n";

/// A project pinned to `pins`, with each of `tools` ready to run.
#[cfg(unix)]
fn pinned(name: &str, pins: &str, tools: &[(&str, &str)]) -> Scratch {
    let dir = project(name, &[("tool-versions.env", pins)]);
    for (path, script) in tools {
        tool(&dir, path, script);
    }
    dir
}

/// A cargo that logs what it was asked: `binstall -V` and a binstall fetch exit as the test says,
/// and `install --list` prints `LISTED`.
#[cfg(unix)]
const LOGGING_CARGO: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> cargo.log
case "$*" in
  "install --list") printf '%s' "$LISTED"; exit 0 ;;
  "binstall -V") exit "$BINSTALL_HERE" ;;
  binstall*) exit "$BINSTALL_FETCHES" ;;
esac
"#;

#[cfg(unix)]
#[test]
fn init_global_takes_a_prebuilt_release_through_binstall_and_compiles_when_it_cannot() {
    let fetched = "binstall -y --locked --disable-strategies quick-install cargo-deny@0.20.2";
    let compiled = "install cargo-deny --version 0.20.2 --locked";
    for (here, fetching, asked) in [
        ("0", "0", vec![fetched]),
        ("0", "1", vec![fetched, compiled]),
        ("1", "0", vec![compiled]),
    ] {
        let dir = pinned("init-binstall", DENY_PIN, &[("bin/cargo", LOGGING_CARGO)]);
        let env = [("BINSTALL_HERE", here), ("BINSTALL_FETCHES", fetching)];
        let ran = with_tools(&dir, &["init", "--global"], &env, 0);
        says(&ran.out, "  installing cargo-deny 0.20.2 — ");
        says(&ran.out, "  installed cargo-deny 0.20.2");
        // No rustup on this `PATH`: Miri is skipped, and that is no failed install.
        says(
            &ran.out,
            "  skipped   miri — only rustup installs it, and chock could not start rustup: ",
        );
        let log = read(&dir, "cargo.log");
        let deny_calls: Vec<&str> = log
            .lines()
            .filter(|line| line.contains("cargo-deny"))
            .collect();
        assert_eq!(
            deny_calls, asked,
            "binstall here {here}, fetching {fetching}"
        );
    }
}

/// A second `chock init --global` fetches nothing that is already at its pin.
#[cfg(unix)]
#[test]
fn init_global_keeps_a_tool_already_at_its_pin() {
    let dir = pinned("init-kept", DENY_PIN, &[("bin/cargo", LOGGING_CARGO)]);
    let listed = "cargo-deny v0.20.2:\n    cargo-deny\n";
    let env = [
        ("BINSTALL_HERE", "0"),
        ("BINSTALL_FETCHES", "0"),
        ("LISTED", listed),
    ];
    let ran = with_tools(&dir, &["init", "--global"], &env, 0);
    says(
        &ran.out,
        "  kept      cargo-deny 0.20.2 — already at its pin",
    );
    let log = read(&dir, "cargo.log");
    assert!(!log.contains("cargo-deny"), "{log}");
}

/// A rustup whose `nightly` holds what `RUSTUP_HAS` names, and that installs where `RUSTUP_ADDS` is 0.
#[cfg(unix)]
const LOGGING_RUSTUP: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> rustup.log
case "$1 $2 $RUSTUP_HAS" in
  "component list none") echo "error: toolchain 'nightly' is not installed" >&2; exit 1 ;;
  "component list both") printf 'miri-x86_64-unknown-linux-gnu\nrust-src\n'; exit 0 ;;
  "component list part") printf 'rust-src\n'; exit 0 ;;
esac
[ "$RUSTUP_ADDS" = 0 ] || echo 'error: no download' >&2
exit "$RUSTUP_ADDS"
"#;

#[cfg(unix)]
#[test]
fn init_global_adds_miri_to_the_nightly_toolchain_and_fails_where_rustup_refuses() {
    let listed = "component list --toolchain nightly --installed";
    let toolchain = "toolchain install nightly --profile minimal --no-self-update";
    let parts = "component add --toolchain nightly miri rust-src";
    let installed = "  installed miri — on the `nightly` toolchain";
    let refused = format!("  FAILED    miri — `rustup {toolchain}` failed: error: no download");
    for (has, adds, code, line, asked) in [
        (
            "both",
            "1",
            0,
            "  current   miri — on the `nightly` toolchain",
            vec![listed],
        ),
        ("part", "0", 0, installed, vec![listed, parts]),
        ("none", "0", 0, installed, vec![listed, toolchain, parts]),
        ("none", "1", 1, refused.as_str(), vec![listed, toolchain]),
    ] {
        let dir = pinned("init-miri", "", &[("bin/rustup", LOGGING_RUSTUP)]);
        let env = [("RUSTUP_HAS", has), ("RUSTUP_ADDS", adds)];
        let ran = with_tools(&dir, &["init", "--global"], &env, code);
        says(&ran.out, line);
        let log = read(&dir, "rustup.log");
        assert_eq!(log.lines().collect::<Vec<_>>(), asked, "{has} {adds}");
        let failed = "chock init: could not install: miri\n";
        assert_eq!(ran.err, if code == 0 { "" } else { failed }, "{has} {adds}");
    }
}

#[cfg(unix)]
#[test]
fn init_global_builds_the_fork_of_mutest_from_its_repository_and_fails_where_it_cannot() {
    let pins = "CARGO_MUTEST_VERSION=0.0.0\nOUTPOST_VERSION=0.0.0\n";
    let dir = pinned("init-fork", pins, &[("bin/cargo", LOGGING_CARGO)]);
    // No git on this `PATH`, so the newest commit of `main` cannot be asked for.
    let ran = with_tools(&dir, &["init", "--global"], &[], 1);
    says(
        &ran.out,
        "  checking  cargo-mutest — against `main` at https://github.com/outpostHQ/mutest-rs; a build of a new commit takes minutes\n  FAILED    cargo-mutest — could not start git: ",
    );
    assert!(!ran.out.contains("  local     cargo-mutest"), "{}", ran.out);
    // Any other tool that no registry holds is still the project's own to build.
    says(
        &ran.out,
        "  local     outpost — not on crates.io; build it from its checkout",
    );
    assert_eq!(ran.err, "chock init: could not install: cargo-mutest\n");
    // cargo was not asked to fetch or to build it: the install stopped at the repository.
    let log = read(&dir, "cargo.log");
    assert!(!log.contains("mutest"), "{log}");
}

/// A cargo that has no `mutest` command and no installed crate.
#[cfg(unix)]
const BARE_CARGO: &str = r#"#!/bin/sh
case "$1" in
  mutest) echo 'error: no such command: `mutest`' >&2; exit 101 ;;
esac
"#;

#[cfg(unix)]
#[test]
fn doctor_names_a_missing_fork_of_mutest_and_a_missing_miri_with_the_install_for_each() {
    let fakes = [("bin/cargo", BARE_CARGO), ("bin/rustup", LOGGING_RUSTUP)];
    let dir = pinned("doctor-fork", "CARGO_MUTEST_VERSION=0.0.0\n", &fakes);
    // A tool that only switched-off gates run is no failure, so `mutest` is on.
    put(
        &dir,
        ".chock/config.json",
        r#"{"version": 1, "enabled": ["miri", "mutest"]}"#,
    );
    let ran = with_tools(&dir, &["doctor"], &[("RUSTUP_HAS", "part")], 1);
    let row = |name: &str, said: &str| format!("  BROKEN   {name:<16} {said}\n");
    says(
        &ran.out,
        &row("cargo-mutest", "not installed: run `chock init --global`"),
    );
    says(
        &ran.out,
        &row(
            "miri",
            "the `nightly` toolchain lacks `miri` or `rust-src`: run `chock init --global`",
        ),
    );
    assert!(
        !ran.out.contains("build it from its checkout"),
        "{}",
        ran.out
    );
    // The same project with the check off has no row for Miri, and starts no rustup.
    put(
        &dir,
        ".chock/config.json",
        r#"{"version": 1, "enabled": ["slop"]}"#,
    );
    std::fs::remove_file(dir.join("rustup.log")).unwrap();
    let off = tools(&dir, &["doctor"], &[("RUSTUP_HAS", "part")]);
    assert!(!off.out.contains(" miri "), "{}", off.out);
    assert!(!dir.join("rustup.log").exists());
}

#[cfg(unix)]
#[test]
fn doctor_names_an_unstartable_declared_hook_without_executing_it() {
    let git = r#"#!/bin/sh
case "$*" in
  --version) printf 'git version 2.55.0\n';;
  'config --null --get-regexp '* )
    printf 'hook.chock-pre-commit.event\npre-commit\000hook.chock-pre-commit.command\n.chock/hooks/pre-commit\000';;
  *) exit 1;;
esac
"#;
    let dir = pinned("missing-declared-hook", "", &[("bin/git", git)]);
    put(&dir, ".git/HEAD", "ref: refs/heads/main\n");
    let result = with_tools(&dir, &["doctor", "--json"], &[], 1);
    says(&result.out, "chock-pre-commit");
    says(&result.out, "missing or not executable");
}

#[cfg(unix)]
#[test]
fn configured_features_reach_default_test_and_coverage_processes() {
    let dir = coverage_project("default-features");
    let config = Config {
        features: Some(vec!["testkit".to_string()]),
        no_default_features: Some(true),
        ..Config::of(["test", "coverage"])
    };
    put_config(&dir, &config);
    put(
        &dir,
        "bin/cargo",
        r#"#!/bin/sh
case "$*" in
  --version | 'nextest --version') printf 'cargo fixture\n';;
  'nextest run --workspace --no-tests=fail --no-fail-fast --no-default-features --features testkit')
    printf 'test-features\n' >> calls;;
  'llvm-cov nextest --workspace --no-tests=pass --no-fail-fast --lcov --output-path lcov.info --no-default-features --features testkit')
    printf 'coverage-features\n' >> calls
    printf 'SF:src/lib.rs\nDA:1,0\nend_of_record\n' > lcov.info;;
  'llvm-cov nextest --workspace --no-tests=fail --no-fail-fast --lcov --output-path lcov.info --no-default-features --features testkit')
    printf 'one-run\n' >> calls
    printf 'SF:src/lib.rs\nDA:1,0\nend_of_record\n' > lcov.info;;
  *) printf 'unexpected invocation: %s\n' "$*" >&2; exit 1;;
esac
"#,
    );
    let result = with_tools(&dir, &["run", "test", "coverage", "--json"], &[], 0);
    let report = parsed(&result.out);
    assert_eq!(gate_of(&report, "test").verdict, Verdict::Pass);
    assert_eq!(gate_of(&report, "coverage").measured, Some(1));
    let alone = ["test", "coverage"].map(|gate| tools(&dir, &["run", gate, "--no-cache"], &[]));
    assert_eq!(alone.map(|ran| ran.code), [0, 0], "each gate alone");
    assert_eq!(
        calls(&dir),
        "one-run\ntest-features\ncoverage-features\n",
        "both gates take one coverage run; each alone runs its own command"
    );
}

/// A push runs the suite for the members its change reaches: `b`, and `c`, which depends on `b`.
/// A change to the lock runs every member.
#[cfg(unix)]
#[test]
fn a_push_runs_the_suite_for_the_members_its_change_reaches() {
    let dir = project(
        "push-reach",
        &[
            ("crates/a/src/lib.rs", ""),
            ("crates/b/src/lib.rs", ""),
            ("crates/c/src/lib.rs", ""),
            ("Cargo.lock", ""),
        ],
    );
    turn_on(&dir, &["test"]);
    tool(
        &dir,
        "bin/cargo",
        r#"#!/bin/sh
case "$*" in
  --version | 'nextest --version') printf 'cargo fixture\n';;
  'metadata --no-deps --format-version 1') cat target/metadata.json;;
  'nextest run '*) printf '%s\n' "$*" >> target/calls;;
  *) printf 'unexpected invocation: %s\n' "$*" >&2; exit 1;;
esac
"#,
    );
    let root = dir.display().to_string();
    let member = |name: &str, uses: &str| {
        format!(
            r#"{{"id":"{name}","name":"{name}","manifest_path":"{root}/crates/{name}/Cargo.toml","dependencies":[{uses}]}}"#
        )
    };
    let packages = [
        member("a", ""),
        member("b", ""),
        member("c", r#"{"name":"b","source":null}"#),
    ];
    let metadata = format!(
        r#"{{"workspace_root":"{root}","workspace_members":["a","b","c"],"packages":[{}]}}"#,
        packages.join(",")
    );
    put(&dir, "target/metadata.json", &metadata);
    first_commit(&dir);
    git(&dir, &["branch", "base"]);
    assert!(
        git(&dir, &["branch", "--set-upstream-to", "base"])
            .status
            .success()
    );
    let push = |change: &str| {
        put(&dir, change, "// changed\n");
        git(&dir, &["commit", "-qam", "A change to push"]);
        let path = std::env::var("PATH").unwrap_or_default();
        ran(Command::new(env!("CARGO_BIN_EXE_chock"))
            .args(["hook", "pre-push", "origin", "url"])
            .current_dir(&dir)
            .env("PATH", format!("{}:{path}", dir.join("bin").display())))
    };
    let pushes = ["crates/b/src/lib.rs", "Cargo.lock"].map(push);
    let [narrowed, whole] = &pushes;
    assert_eq!(
        [narrowed.code, whole.code],
        [0, 0],
        "{}{}",
        narrowed.err,
        whole.err
    );
    says(
        &narrowed.err,
        "chock: the push tests b, c, which the change reaches",
    );
    let logged = read(&dir, "target/calls");
    let suites = [
        "nextest run --package b --package c --no-tests=pass --no-fail-fast",
        "nextest run --workspace --no-tests=fail --no-fail-fast",
    ];
    assert_eq!(logged.lines().collect::<Vec<_>>(), suites);
}

#[cfg(unix)]
#[test]
fn changed_external_coverage_inputs_cannot_reuse_a_previous_report() {
    let dir = coverage_project("coverage-external");
    for (hits, missed) in [("1", 0), ("0", 1)] {
        let report = report_of(&dir, "coverage", &[("FIXTURE_HITS", hits)], 0);
        assert_eq!(report.measured, Some(missed));
    }
    assert_eq!(calls(&dir), "coverage\ncoverage\n");
}

#[cfg(unix)]
#[test]
fn timeout_diagnostics_survive_the_run_record_and_explain() {
    let dir = coverage_project("coverage-timeout");
    put(
        &dir,
        "bin/coverage",
        r"#!/bin/sh
printf 'fixture is waiting for its input\n'
printf 'error: fixture cannot continue\n' >&2
while :; do :; done
",
    );
    let report = report_of(&dir, "coverage", &[("CHOCK_TIMEOUT", "1")], 2);
    let why = report.cannot_run_reason.as_deref().unwrap();
    says(why, "still running after 1s");
    says(why, "fixture is waiting for its input");
    says(why, "fixture cannot continue");
    let explained = tools(&dir, &["explain", "coverage"], &[]);
    says(&explained.out, "fixture cannot continue");
    // The reason stands in the gate's own line; nothing prints it a second time.
    let once = why.trim_end();
    assert_eq!(explained.out.matches(once).collect::<Vec<_>>(), [once]);
}

#[cfg(unix)]
#[test]
fn failed_coverage_is_not_retried_by_crap_or_recorded_as_a_new_baseline() {
    let dir = coverage_project("coverage-failed");
    let prior = read(&dir, chock::run::baseline::FILE);
    let env = [("FIXTURE_FAILED", "yes")];
    let failed = with_tools(&dir, &["run", "coverage", "crap", "--json"], &env, 2);
    let report = parsed(&failed.out);
    for name in ["coverage", "crap"] {
        assert_eq!(gate_of(&report, name).verdict, Verdict::CannotRun);
        assert_eq!(gate_of(&report, name).measured, None);
        says(
            gate_of(&report, name).cannot_run_reason.as_deref().unwrap(),
            "fails_to_measure",
        );
    }
    let explained = tools(&dir, &["explain", "coverage"], &env);
    says(&explained.out, "fails_to_measure");
    assert_eq!(calls(&dir), "coverage\n");
    with_tools(&dir, &["baseline", "coverage", "crap"], &env, 2);
    assert_eq!(calls(&dir), "coverage\ncoverage\n");
    assert_eq!(read(&dir, chock::run::baseline::FILE), prior);
}

#[cfg(unix)]
#[test]
fn mutation_scope_notes_reach_baseline_output_and_run_json() {
    let dir = lib_on("mutation-scope", &["mutest"]);
    let recorded = mutation_tool(&dir, &["baseline", "mutest"], "2", Harness::Built, 0);
    says(&recorded.err, "integration test commands");
    says(&recorded.err, "not mutation-covered");
    let baseline = read(&dir, chock::run::baseline::FILE);
    let result = mutation_tool(&dir, &["run", "mutest", "--json"], "2", Harness::Built, 0);
    let gate = first_gate(&result.out);
    assert_eq!((gate.verdict, gate.measured), (Verdict::Pass, Some(1)));
    let note = gate.findings.first().unwrap();
    assert_eq!(note.item.as_deref(), Some("integration test commands"));
    says(&note.message, "not mutation-covered");
    assert_eq!(read(&dir, chock::run::baseline::FILE), baseline);
}

/// Upstream mutest-rs as `cargo mutest`: it prints the fork's version, and its `run` refuses the
/// flag chock passes.
#[cfg(unix)]
const UPSTREAM_MUTEST: &str = r#"#!/bin/sh
case "$*" in
  --version) printf 'cargo 1.98.1\n'; exit 0 ;;
  'mutest run --help') printf 'Usage: cargo mutest run [OPTIONS]\n      --isolate <MODE>\n'; exit 0 ;;
  *) printf "error: unexpected argument '--require-progress' found\n" >&2; exit 2 ;;
esac
"#;

#[cfg(unix)]
#[test]
fn a_cargo_mutest_that_is_not_the_fork_stops_the_check_and_names_the_install() {
    let dir = lib_on("mutation-foreign", &["mutest"]);
    tool(&dir, "bin/cargo", UPSTREAM_MUTEST);
    let install = "run `chock init --global`: it builds `cargo-mutest` from the newest commit";
    let recorded = with_tools(&dir, &["baseline", "mutest"], &[], 2);
    let said = format!("{}{}", recorded.out, recorded.err);
    says(
        &said,
        "  SKIPPED   mutest       this machine's `cargo-mutest` is not a current build of Outpost's fork",
    );
    says(&said, &format!("\n  fix: {install}"));
    assert!(!said.contains("unexpected argument"), "{said}");
    let gate = first_gate(&with_tools(&dir, &["run", "mutest", "--json"], &[], 2).out);
    assert_eq!(gate.verdict, Verdict::CannotRun);
    says(gate.fix.as_deref().unwrap(), install);
}

#[cfg(unix)]
#[test]
fn mutation_target_failure_never_replaces_a_baseline_with_partial_results() {
    let dir = lib_on("mutation-failed-target", &["mutest"]);
    let unit = "mutation(s) no test killed";
    let series = put_record(&dir, "mutest", unit, &[("src/lib.rs#eq_op_invert", 7)]);
    for code in ["0", "4", "101"] {
        let result = mutation_tool(&dir, &["run", "mutest", "--json"], code, Harness::Broken, 2);
        let gate = first_gate(&result.out);
        assert_eq!((gate.verdict, gate.measured), (Verdict::CannotRun, None));
        says(gate.cannot_run_reason.as_deref().unwrap(), "launch");
        mutation_tool(&dir, &["baseline", "mutest"], code, Harness::Broken, 2);
        assert_eq!(record_of(&dir).gate("mutest"), series);
    }
}

#[test]
fn a_command_s_help_prints_its_own_lines_and_an_unknown_one_the_whole_usage() {
    let dir = scratch("command-help");
    let run = exits(&dir, &["run", "--help"], 0);
    says(&run.out, "chock run [GATE...]");
    assert!(!run.out.contains("chock doctor"), "{}", run.out);
    let unknown = exits(&dir, &["help", "nosuch"], 0);
    for line in USAGE_LINES {
        says(&unknown.out, line);
    }
}

/// `--downloads` skips every crate install and asks only the pin file's downloads, which are
/// none for a project that pins no `_URL` key, so this asks the network nothing at all.
#[test]
fn init_downloads_installs_no_crate_and_asks_only_the_pinned_downloads() {
    let dir = project("init-downloads", &[]);
    put(&dir, "tool-versions.env", "CARGO_DENY_VERSION=0.20.2\n");
    exits(&dir, &["init", "--downloads"], 0);
}

/// Five lines that the copies tests write in two files.
const COPIED: &str = "\
let total = add(price, tax);
if total > limit { refuse(total); }
store.put(total + fee * 3);
for row in rows { print(row, \"paid\"); }
return store.close(total);
";

/// A tree of two files that say the same.
fn copied(name: &str) -> Scratch {
    let dir = scratch(name);
    put(&dir, "a.rs", COPIED);
    put(&dir, "b.rs", COPIED);
    dir
}

#[test]
fn copies_names_the_places_that_say_the_same_and_trips_over_its_percent() {
    let dir = copied("copies");
    let ran = exits(&dir, &["copies", "--json"], 0);
    let found: &serde_json::Value = &serde_json::from_str(&ran.out).unwrap();
    let places = serde_json::json!([
        {"file": "a.rs", "line": 1, "end_line": 5},
        {"file": "b.rs", "line": 1, "end_line": 5},
    ]);
    let row = found.pointer("/rows/0").unwrap();
    assert_eq!(
        (&row["likeness"], &row["places"]),
        (&"identical".into(), &places)
    );
    exits(&dir, &["copies", "--max-percent", "99"], 1);
    exits(&dir, &["copies", "--max-percent", "100"], 0);
    let said = ["copies does not take `--nope`"];
    refused(&dir, &["copies", "--nope"], &said);
}

#[test]
fn mcp_answers_a_tool_call_on_stdin_with_one_line_of_json() {
    let dir = copied("mcp");
    let call = r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"copies"}}"#;
    let ran = fed(&dir, &["mcp"], format!("{call}\n"));
    assert_eq!((ran.code, ran.err.as_str()), (0, ""));
    let reply: &serde_json::Value = &serde_json::from_str(ran.out.trim()).unwrap();
    assert_eq!(
        (&reply["id"], reply.pointer("/result/isError").unwrap()),
        (&7.into(), &false.into())
    );
    let text = reply.pointer("/result/content/0/text").unwrap();
    let text = text.as_str().unwrap();
    let found: &serde_json::Value = &serde_json::from_str(text).unwrap();
    assert_eq!(found.pointer("/rows/0/likeness").unwrap(), "identical");
}

#[test]
fn lsp_answers_an_editor_until_its_input_ends() {
    let dir = copied("lsp");
    let start = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#;
    let framed = format!("Content-Length: {}\r\n\r\n{start}", start.len());
    let ran = fed(&dir, &["lsp"], &framed);
    assert_eq!((ran.code, ran.err.as_str()), (0, ""));
    assert!(ran.out.contains(r#""capabilities""#), "{}", ran.out);
    // A server behind that ends at once ends the bridge as well.
    let behind = fed(&dir, &["lsp", "--with", "rustc", "--version"], "");
    assert_eq!((behind.code, behind.err.as_str()), (0, ""));
}

#[test]
fn a_draft_on_stdin_is_compared_with_the_tree() {
    let dir = copied("draft");
    let ran = fed(
        &dir,
        &["copies", "--like", "-", "--lang", "rs", "--json"],
        COPIED,
    );
    assert_eq!((ran.code, ran.err.as_str()), (0, ""));
    let found: &serde_json::Value = &serde_json::from_str(&ran.out).unwrap();
    let place = |place: &serde_json::Value| place["file"].as_str().map(str::to_string);
    let files: Vec<String> = found["places"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(place)
        .collect();
    assert_eq!(
        (found["like"].as_str(), files),
        (
            Some("the draft"),
            vec!["a.rs".to_string(), "b.rs".to_string()]
        )
    );
}

#[test]
fn a_draft_that_is_no_text_is_refused() {
    let dir = copied("draft-bytes");
    let ran = fed(
        &dir,
        &["copies", "--like", "-", "--lang", "rs"],
        [0xff_u8, 0xfe],
    );
    assert_ne!(ran.code, 0, "{}", ran.out);
    says(&ran.err, "cannot read the code from stdin: ");
}

#[test]
fn a_server_takes_at_most_one_directory() {
    let dir = scratch("servers");
    for server in ["mcp", "lsp"] {
        let said = format!("{server} takes at most one directory");
        let said = [said.as_str()];
        refused(&dir, &[server, "a", "b"], &said);
    }
}

/// A commit that passes carries its passes in `.chock/cache.jsonl`, and a clone of that commit
/// recalls them; a commit that leaves a change out carries none, since they judged another tree.
#[test]
fn a_commit_carries_its_passes_to_a_clone_unless_it_leaves_a_change_out() {
    let said = |dir: &Path| exits(dir, &["hook", "pre-commit"], 0).err;
    let carried = ".chock/cache.jsonl carries 1 pass(es) into this commit";
    let dir = lib_on("carry", &["modcheck"]);
    exits(&dir, &["baseline", "modcheck"], 0);
    first_commit(&dir);
    put(&dir, "src/lib.rs", "pub fn g() {}\n");
    let partial = said(&dir);
    assert!(!partial.contains(carried), "a change left out: {partial}");
    assert!(git(&dir, &["add", "src/lib.rs"]).status.success());
    says(&said(&dir), carried);
    assert!(git(&dir, &["commit", "-q", "-m", "g"]).status.success());
    let other = scratch("carry-clone");
    let source = dir.to_str().unwrap();
    // A key holds the bytes of the files, so the clone keeps the line ends the test wrote.
    let clone = ["clone", "-q", "-c", "core.autocrlf=false", source, "."];
    assert!(git(&other, &clone).status.success());
    let ran = exits(&other, &["run", "modcheck", "--json"], 0);
    let recalled = gate_of(&parsed(&ran.out), "modcheck").recalled;
    assert!(recalled, "{}", ran.err);
}

#[test]
fn the_editor_plugins_carry_the_version_of_chock() {
    for manifest in [
        "vscode/package.json",
        "claude-code/chock-lsp/.claude-plugin/plugin.json",
    ] {
        let text = std::fs::read_to_string(repo().join("editors").join(manifest)).unwrap();
        let read: &serde_json::Value = &serde_json::from_str(&text).unwrap();
        assert_eq!(read["version"], env!("CARGO_PKG_VERSION"), "{manifest}");
    }
    let plugin = repo().join("editors/jetbrains/gradle.properties");
    let text = std::fs::read_to_string(plugin).unwrap();
    let version = text.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        (key.trim() == "version").then(|| value.trim())
    });
    assert_eq!(version, Some(env!("CARGO_PKG_VERSION")));
}
