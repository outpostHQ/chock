//! What the tests of several gates share.

use std::path::Path;

use crate::exec;
use crate::run::report::Finding;
use crate::run::{Ctx, Inspection};

/// The manifest of a one-package crate that is its own workspace, so cargo never climbs to chock's.
pub(crate) const FIXTURE: &str =
    "[workspace]\n[package]\nname = \"fixture\"\nversion = \"0.0.0\"\nedition = \"2021\"\n";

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

/// The debt an inspection found, each finding rendered, where nothing blocks.
pub(crate) fn debt(inspected: Result<Inspection, String>) -> Vec<String> {
    let inspection = inspected.unwrap();
    assert_eq!(Finding::rendered(&inspection.blockers), [""; 0]);
    Finding::rendered(&inspection.debt)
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
