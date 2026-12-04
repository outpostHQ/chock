//! Checks each tool reader against what the installed tool emits today. Opt-in, since each runs a
//! real tool: `cargo test --test contracts -- --ignored --test-threads 1`.

#![allow(
    clippy::unwrap_used,
    reason = "a failed unwrap in a test is the test failing, which is the point"
)]

#[path = "../src/testdir/scratch.rs"]
mod scratch_guard;

use std::path::Path;

use chock::run::baseline::{Baseline, Series};
use chock::run::report::{GateReport, Verdict};
use chock::run::{Ctx, Gate, run_one};
use scratch_guard::Scratch;

/// A scratch crate under `target/test-scratch/`, with its own `[workspace]` so cargo does not
/// treat it as part of chock.
fn scratch_crate(name: &str, manifest_tail: &str, files: &[(&str, &str)]) -> Scratch {
    let dir = scratch_guard::root().join(format!("{name}-{}", std::process::id()));
    let manifest = format!(
        "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n{manifest_tail}"
    );
    let mut written = vec![("Cargo.toml", manifest.as_str())];
    written.extend_from_slice(files);
    scratch_guard::holding(dir, &written)
}

/// Judged against an empty record, so every item the tool reports comes back as a finding.
fn judged(gate: &Gate, root: &Path) -> GateReport {
    let mut baseline = Baseline::empty("0.1.0");
    if let Some(unit) = gate.counts_in() {
        baseline.record(gate.name, unit, Series::new());
    }
    run_one(gate, &Ctx::for_root(root.to_path_buf(), baseline))
}

/// Each finding as the file it names and the item in it, which is how a `file#item` key reports.
fn found(report: &GateReport) -> Vec<(String, String)> {
    report
        .findings
        .iter()
        .map(|finding| {
            (
                finding.file.clone(),
                finding.item.clone().unwrap_or_default(),
            )
        })
        .collect()
}

/// Each tool on a crate it must trip on, with the one file and item it names. cargo-sort names
/// the directory it read, not the package, so its item is `None` here.
#[test]
#[ignore = "runs the installed cargo-sort, typos and cargo-machete"]
fn each_tool_still_names_the_file_and_the_item_it_trips_on() {
    // Assembled so the misspelling is never in this file's own text.
    let word = format!("{}h", "te");
    let text = format!("// {word} answer\n");
    let unsorted = "\n[dependencies]\nzeta = \"1\"\nalpha = \"1\"\n";
    let unused = "\n[dependencies]\nserde = \"1\"\n";
    for (gate, name, tail, lib, file, item) in [
        (
            &chock::gates::tools::SORT,
            "contract-sort",
            unsorted,
            "",
            "",
            None,
        ),
        (
            &chock::gates::tools::TYPOS,
            "contract-typos",
            "",
            text.as_str(),
            "src/lib.rs",
            Some(word.as_str()),
        ),
        (
            &chock::gates::tools::UNUSED,
            "contract-machete",
            unused,
            "pub fn f() {}\n",
            "Cargo.toml",
            Some("serde"),
        ),
    ] {
        let dir = scratch_crate(name, tail, &[("src/lib.rs", lib)]);
        let report = judged(gate, &dir);
        let named = dir.file_name().unwrap().to_string_lossy().to_string();
        let item = item.map_or(named, str::to_string);
        assert_eq!(
            (report.verdict, found(&report)),
            (Verdict::Tripped, vec![(file.to_string(), item)]),
            "{name}: {report:?}"
        );
    }
}

/// `x * 2` and `x + 2` agree at 2, so the one test cannot kill that mutation.
#[test]
#[ignore = "runs the installed cargo-mutest on its nightly"]
fn mutest_still_reports_a_survivor_where_the_survivor_gate_reads_it() {
    let lib = "pub fn double(x: u32) -> u32 {\n    x * 2\n}\n\n#[cfg(test)]\nmod tests {\n    \
               #[test]\n    fn two_doubles_to_four() {\n        assert_eq!(super::double(2), 4);\n    }\n}\n";
    let dir = scratch_crate("contract-mutest", "", &[("src/lib.rs", lib)]);
    let report = judged(&chock::gates::tools::MUTEST, &dir);
    assert!(
        found(&report).contains(&("src/lib.rs".to_string(), "math_op_add_mul_swap".to_string())),
        "{report:?}"
    );
}

/// A record every real score is above, so cargo-crap must report regressions for the gate to read.
/// The build script is in that record too, and the gate leaves it out: no test can reach it.
#[test]
#[ignore = "runs cargo-llvm-cov and the installed cargo-crap"]
fn cargo_crap_still_reports_a_regression_the_crap_gate_can_name() {
    let lib = "pub fn branchy(x: u32) -> u32 {\n    if x > 1 { 1 } else { 2 }\n}\n\n\
               pub fn seven() -> u32 {\n    7\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    \
               fn seven_is_seven() {\n        assert_eq!(super::seven(), 7);\n    }\n}\n";
    let build = "fn main() {\n    if std::env::var(\"X\").is_ok() {\n        println!(\"x\");\n    \
                 }\n}\n";
    let files = [("src/lib.rs", lib), ("build.rs", build)];
    let dir = scratch_crate("contract-crap", "", &files);
    let ctx = Ctx::for_root(dir.to_path_buf(), Baseline::empty("0.1.0"));
    chock::gates::coverage::ensure(&ctx).unwrap();
    let args = [
        "crap",
        "--lcov",
        chock::gates::coverage::crap::COVERAGE,
        "--workspace",
        "--format",
        "json",
    ];
    let out = chock::exec::run("cargo", &args, &dir).unwrap();
    let mut record: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    let entries = (record.get_mut("entries").unwrap()).as_array_mut().unwrap();
    assert!(
        entries
            .iter()
            .any(|entry| entry["file"].as_str().unwrap().ends_with("build.rs")),
        "{}",
        out.stdout
    );
    for entry in entries {
        entry["crap"] = serde_json::json!(0.5);
    }
    let held = chock::run::baseline::relativize(&record.to_string(), &dir);
    scratch_guard::put(&dir, &chock::gates::coverage::crap::baseline(), &held);
    let report = run_one(&chock::gates::coverage::crap::GATE, &ctx);
    assert_eq!(report.verdict, Verdict::Tripped, "{report:?}");
    let rendered: Vec<String> = report
        .findings
        .iter()
        .map(chock::run::report::Finding::render)
        .collect();
    for (name, scored) in [("branchy", true), ("build.rs", false)] {
        let named = rendered.iter().any(|line| line.contains(name));
        assert_eq!(named, scored, "{name}: {report:?}");
    }
}
