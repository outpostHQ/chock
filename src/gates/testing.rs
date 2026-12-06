//! What the tests of several gates share.

use std::collections::BTreeMap;
use std::path::Path;

use crate::exec;
use crate::run::report::{Detail, Finding, GateReport, Grade, Place};
use crate::run::{Ctx, Inspection, Measurement};

/// The manifest of a one-package crate that is its own workspace, so cargo never climbs to chock's.
pub(crate) const FIXTURE: &str =
    "[workspace]\n[package]\nname = \"fixture\"\nversion = \"0.0.0\"\nedition = \"2021\"\n";

/// A tree of one crate that cargo reads: [`FIXTURE`], and `lib` as its `src/lib.rs`.
pub(crate) fn one_crate(name: &str, lib: &str) -> crate::testdir::Scratch {
    let files = [("Cargo.toml", FIXTURE), ("src/lib.rs", lib)];
    crate::testdir::tree(name, &files)
}

/// The `(path, text)` pairs a test's tree is made from.
pub(crate) type Files<'a> = &'a [(&'a str, &'a str)];

/// The `(key, value)` rows of a series a test expects.
pub(crate) type Rows<'a> = &'a [(&'a str, u64)];

/// The rule each finding names, in order; a finding that names none is left out.
pub(crate) fn items<'a>(found: impl IntoIterator<Item = &'a Finding>) -> Vec<String> {
    found.into_iter().filter_map(|f| f.item.clone()).collect()
}

/// Files a test built as owned text, borrowed as the `(path, text)` pairs a tree is made from.
pub(crate) fn borrowed<'a>(files: &'a [(&'a str, String)]) -> Vec<(&'a str, &'a str)> {
    files
        .iter()
        .map(|(at, text)| (*at, text.as_str()))
        .collect()
}

/// The root of a project that exists only in a test's data.
pub(crate) fn root() -> &'static Path {
    Path::new("/w/proj")
}

/// A tool's run that printed `stdout`, ended with `code` and said why on stderr.
pub(crate) fn ran(stdout: &str, code: Option<i32>) -> exec::Output {
    exec::Output::of(code, stdout, "it broke")
}

/// Asserts that the findings, each rendered as one line, are `want`, in order.
#[track_caller]
pub(crate) fn assert_rendered(found: &[Finding], want: &[&str]) {
    assert_eq!(Finding::rendered(found), want);
}

/// A tool's run that printed `stdout` and `stderr` and exited with `code`.
pub(crate) fn said(code: i32, stdout: &str, stderr: &str) -> exec::Output {
    exec::Output::of(Some(code), stdout, stderr)
}

/// The detail a measurement gives for `key`, once its count there is checked to be `count`.
#[track_caller]
pub(crate) fn detail(read: &Measurement, key: &str, count: u64) -> Detail {
    assert_eq!(read.series.get(key), Some(count), "{key}");
    read.details.get(key).cloned().unwrap_or_default()
}

/// Checks that a detail keeps the first of `lines` as its line and each later one as a place in `file`.
#[track_caller]
pub(crate) fn assert_hits(detail: Option<&Detail>, file: &str, lines: &[u32], case: &str) {
    let detail = detail.cloned().unwrap_or_default();
    let places: Vec<Place> = (lines.iter().skip(1))
        .map(|&line| Place::at("hit", file, line))
        .collect();
    assert_eq!(detail.line, lines.first().copied(), "{case}");
    assert_eq!(detail.places, places, "{case}");
}

/// A candidate finding as `file:line item: message; places`, once it is checked to be one.
#[track_caller]
pub(crate) fn candidate(finding: &Finding) -> String {
    assert_eq!(finding.grade, Grade::Candidate);
    let places: Vec<String> = finding.places.iter().map(Place::render).collect();
    let (line, item) = (finding.line.unwrap_or_default(), finding.item.as_deref());
    let item = item.unwrap_or_default();
    format!(
        "{}:{line} {item}: {}; {}",
        finding.file,
        finding.message,
        places.join(", ")
    )
}

/// The debt an inspection found, each finding rendered, where nothing blocks.
pub(crate) fn debt(inspected: Result<Inspection, String>) -> Vec<String> {
    let inspection = inspected.unwrap();
    assert_eq!(Finding::rendered(&inspection.blockers), [""; 0]);
    Finding::rendered(&inspection.debt)
}

/// What `inspect` finds in a scratch tree `name` of `files`; it must run.
pub(crate) fn inspected(
    name: &str,
    inspect: fn(&Ctx) -> Result<Inspection, String>,
    files: Files<'_>,
) -> Inspection {
    inspect(&crate::testdir::Held::tree(name, files)).unwrap()
}

/// Asserts that `inspect` finds nothing in a scratch tree of each of `trees`.
pub(crate) fn each_clean(
    name: &str,
    inspect: fn(&Ctx) -> Result<Inspection, String>,
    trees: &[Files<'_>],
) {
    for files in trees {
        let found = inspected(name, inspect, files);
        assert_eq!(found, Inspection::default(), "{files:?}");
    }
}

/// Asserts that `inspect` finds in a scratch tree of `files` first an `item` at `file`, as a blocker
/// where `blocks` and as debt where not, with none of the other kind; and nothing in each of `clean`.
pub(crate) fn finds_then_clean(
    name: &str,
    inspect: fn(&Ctx) -> Result<Inspection, String>,
    (files, blocks, file, item): (Files<'_>, bool, &str, &str),
    clean: &[Files<'_>],
) {
    let mut found = inspected(name, inspect, files);
    if blocks {
        std::mem::swap(&mut found.debt, &mut found.blockers);
    }
    assert_eq!(found.blockers, Vec::new());
    first_at(&found.debt, file, item);
    each_clean(name, inspect, clean);
}

/// The files of `files` keyed by path, each text as `held` keeps it.
pub(crate) fn keyed_texts<V>(files: Files<'_>, held: fn(&str) -> V) -> BTreeMap<String, V> {
    let keyed = |(path, src): &(&str, &str)| ((*path).to_string(), held(src));
    files.iter().map(keyed).collect()
}

/// Asserts that the first of `found` is at `file` and names `item`.
pub(crate) fn first_at(found: &[Finding], file: &str, item: &str) {
    let first = found.first().unwrap();
    assert_eq!(
        (first.file.as_str(), first.item.as_deref()),
        (file, Some(item))
    );
}

/// Asserts that `read` refuses what a tool printed past what chock keeps.
pub(crate) fn refuses_cut_off<T: std::fmt::Debug>(
    stdout: &str,
    read: impl FnOnce(&exec::Output) -> Result<T, String>,
) {
    let err = read(&ran(stdout, Some(1)).cut_off()).unwrap_err();
    assert!(err.contains("more than chock keeps"), "{err}");
}

/// A tool that answers each call with `answer`, and writes the words of each call into `calls`.
pub(crate) fn recorded(
    calls: &std::cell::RefCell<Vec<String>>,
    answer: exec::Output,
) -> impl Fn(&[&str]) -> Result<exec::Output, String> + '_ {
    move |args: &[&str]| {
        calls.borrow_mut().push(args.join(" "));
        Ok(answer.clone())
    }
}

/// Each finding as its line and the part of its message before `cut`.
pub(crate) fn lines_said(found: &[Finding], cut: &str) -> Vec<String> {
    let said = |finding: &Finding| {
        let before = finding.message.split(cut).next().unwrap_or_default();
        format!("{}: {before}", finding.line.unwrap_or_default())
    };
    found.iter().map(said).collect()
}

/// Why `inspect` stops once `file` of the tree no longer reads as text.
pub(crate) fn unreadable(
    ctx: &Ctx,
    file: &str,
    inspect: fn(&Ctx) -> Result<Inspection, String>,
) -> String {
    std::fs::write(ctx.root.join(file), [0xff, 0xfe]).unwrap();
    inspect(ctx).map(|found| found.debt).unwrap_err()
}

/// The file of the first finding of `report` that measured `count`.
pub(crate) fn measured_in(report: &GateReport, count: u64) -> Option<&str> {
    let found = report
        .findings
        .iter()
        .find(|it| it.numbers.measured == Some(count));
    found.map(|it| it.file.as_str())
}
