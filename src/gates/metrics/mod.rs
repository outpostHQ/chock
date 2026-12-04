//! Counts over production code, parsed rather than matched: size, complexity, nesting, copies,
//! `unsafe`, functions nothing calls, and how tests assert. `prodlines` says what production is.

pub mod admits;
pub mod assertions;
pub mod bigfiles;
pub mod blocking;
pub mod clones;
pub mod complexity;
pub mod dead;
pub mod duplication;
pub mod lean;
pub mod lines;
pub mod nesting;
pub mod prodlines;
pub mod splits;
pub mod testlint;
pub mod unsafety;

/// A tree to measure: its directory name, its files as (path, source), and the rows it should give.
#[cfg(test)]
type TreeCase<'a> = (
    &'a str,
    Vec<(&'a str, String)>,
    crate::gates::testing::Rows<'a>,
);

/// What a rule's `hits` gives for one source: each pattern it found, at its line.
#[cfg(test)]
type Hits = Result<Vec<(&'static str, u32)>, String>;

/// Checks that `measure` reads each case's tree as the rows it expects, and that the tree the
/// parser rejects stops it with a reason that starts with `failure`.
#[cfg(test)]
fn each_tree_measures(
    measure: fn(&crate::run::Ctx) -> Result<crate::run::Measurement, String>,
    cases: &[TreeCase<'_>],
    failure: &str,
) {
    let measured = |name: &str, files: &[(&str, &str)]| {
        let dir = crate::testdir::tree(name, files);
        measure(&crate::run::Ctx::at(&dir)).map(|read| read.series)
    };
    for (name, files, expected) in cases {
        let series = measured(name, &crate::gates::testing::borrowed(files)).unwrap();
        assert_eq!(crate::testdir::rows(&series), *expected, "{name}");
    }
    let err = measured("unparsable", &crate::testdir::UNPARSABLE).unwrap_err();
    assert!(err.starts_with(failure), "{err}");
}

/// Checks that `hits` finds in each source the patterns, at the lines, that it expects.
#[cfg(test)]
fn hits_each(hits: fn(&str) -> Hits, cases: &[(&str, &[(&str, u32)])]) {
    for (src, expected) in cases {
        assert_eq!(hits(src).unwrap(), *expected, "{src}");
    }
}
