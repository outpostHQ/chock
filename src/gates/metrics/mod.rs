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

/// A function of a file, which a baseline keys as `file#name`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Site {
    /// Where the function lives, as reports show the path.
    pub file: String,
    /// What the source calls the function.
    pub name: String,
}

impl Site {
    /// The function the source in `file` calls `name`.
    #[must_use]
    pub fn of(file: &str, name: impl Into<String>) -> Self {
        let (file, name) = (file.to_string(), name.into());
        Self { file, name }
    }

    /// `file#name`, the key a baseline holds the function under.
    #[must_use]
    pub fn key(&self) -> String {
        format!("{}#{}", self.file, self.name)
    }
}

/// What `parse` reads in the text of `file` under `root`, or the default where the tree holds no
/// such file.
/// # Errors
/// When the file is there but cannot be read, or `parse` refuses its text.
pub(crate) fn parsed_if_there<T: Default>(
    root: &std::path::Path,
    file: &str,
    parse: impl FnOnce(&str) -> Result<T, String>,
) -> Result<T, String> {
    match std::fs::read_to_string(root.join(file)) {
        Ok(text) => parse(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(format!("{file}: {e}")),
    }
}

/// A tree to measure: its directory name, its files as (path, source), and the rows it should give.
#[cfg(test)]
type TreeCase<'a> = (
    &'a str,
    Vec<(&'a str, String)>,
    crate::gates::testing::Rows<'a>,
);

/// What a rule's `hits` gives for one source: each pattern it found, at its line.
pub(crate) type Hits = Result<Vec<(&'static str, u32)>, String>;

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::Group;
    use crate::run::baseline::Keys;

    /// Each ratchet here is named and run again alike, sits in the quality group, and says what it
    /// counts.
    #[test]
    fn each_ratchet_is_named_and_rerun_alike_and_says_what_it_counts() {
        let ratchets = [
            (bigfiles::GATE, "bigfiles", "production lines"),
            (complexity::GATE, "complexity", "cognitive"),
            (duplication::GATE, "duplication", "duplicate(s)"),
        ];
        for (gate, name, unit) in ratchets {
            let said = (gate.name, crate::run::rerun(gate.name), gate.group);
            let want = (name, format!("chock run {name}"), Group::Quality);
            assert_eq!(said, want, "{name}");
            assert_eq!(gate.kind.ratcheted(), Some((Keys::Items, unit)), "{name}");
        }
    }
}
