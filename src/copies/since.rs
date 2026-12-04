//! The lines that changed since a revision.

use std::collections::BTreeMap;
use std::path::Path;

use crate::exec;

/// For each file, the first and the last line of each change; a file with no line is not in it.
pub(crate) type Changed = BTreeMap<String, Vec<(u32, u32)>>;

const NAMES: [&str; 2] = ["-c", "core.quotePath=false"];

const DIFF: [&str; 6] = [
    "diff",
    "--unified=0",
    "--no-color",
    "--no-ext-diff",
    "--no-prefix",
    "--relative",
];

/// Reads the changes since `rev`, with the files that git does not hold yet.
///
/// # Errors
///
/// When git cannot run, does not know `rev`, or says more than chock reads.
pub(crate) fn changed(root: &Path, rev: &str) -> Result<Changed, String> {
    if rev.starts_with('-') {
        return Err(format!("`{rev}` is not a revision"));
    }
    let mut found = hunks(&git(
        root,
        &[&NAMES[..], &DIFF[..], &[rev, "--"][..]].concat(),
    )?);
    let others = ["ls-files", "--others", "--exclude-standard"];
    for path in git(root, &[&NAMES[..], &others[..]].concat())?.lines() {
        found.insert(path.to_string(), vec![(1, u32::MAX)]);
    }
    Ok(found)
}

fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    said(exec::tool(root, "git", args)?)
}

/// What git printed, where it ran well and chock read all of it.
fn said(out: exec::Output) -> Result<String, String> {
    let cut = out.truncated.then_some("it says more than chock reads");
    let why = cut.or_else(|| (!out.success()).then(|| out.why_it_failed()));
    let why = why.map(|why| format!("git could not list the changes: {why}"));
    why.map_or(Ok(out.stdout), Err)
}

/// The lines that a diff with no context adds to each file.
fn hunks(diff: &str) -> Changed {
    let mut found = Changed::new();
    let (mut file, mut body) = ("", 0_u32);
    for line in diff.lines() {
        if body > 0 && line.starts_with(['+', '-']) {
            body = body.saturating_sub(1);
        } else if let Some(path) = line.strip_prefix("+++ ") {
            file = path.trim_end_matches('\t');
        } else if let Some([(_, removed), (first, added)]) = hunk(line) {
            body = removed.saturating_add(added);
            if added > 0 {
                let lines = (first, first.saturating_add(added.saturating_sub(1)));
                found.entry(file.to_string()).or_default().push(lines);
            }
        }
    }
    found
}

/// The first line and the count on each side of a hunk; none for a line that is no hunk.
fn hunk(line: &str) -> Option<[(u32, u32); 2]> {
    let (removed, rest) = line.strip_prefix("@@ -")?.split_once(" +")?;
    let side = |said: &str| {
        let (first, count) = said.split_once(',').unwrap_or((said, "1"));
        Some((first.parse().ok()?, count.parse().ok()?))
    };
    Some([side(removed)?, side(rest.split(' ').next()?)?])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::{repo, tree};

    fn changes(of: &[(&str, &[(u32, u32)])]) -> Changed {
        let change = |(file, lines): &(&str, &[(u32, u32)])| (file.to_string(), lines.to_vec());
        of.iter().map(change).collect()
    }

    #[test]
    fn a_hunk_has_the_lines_it_adds() {
        let diff = "diff --git a.rs a.rs\nindex 1..2 100644\n--- a.rs\n+++ a.rs\n@@ -1 +1 @@ fn x\n-a\n+b\n\
                    @@ -5,2 +6,3 @@\n-c\n-d\n+e\n+f\n+g\n@@ -9,2 +11,0 @@\n-h\n-i\n\
                    --- b.rs\n+++ b c.rs\t\n@@ -0,0 +1,2 @@\n+j\n+k\n";
        assert_eq!(
            hunks(diff),
            changes(&[("a.rs", &[(1, 1), (6, 8)]), ("b c.rs", &[(1, 2)])])
        );
        assert_eq!(hunks(""), changes(&[]));
    }

    /// An added line that starts with `++ ` looks like the name of a file.
    #[test]
    fn a_line_of_a_hunk_is_never_a_file_or_a_hunk() {
        let diff = "+++ a.c\n@@ -1 +1,2 @@\n--- x\n+++ b.c\n+@@ -1 +1 @@\n@@ -9 +10 @@\n-x\n+y\n";
        assert_eq!(hunks(diff), changes(&[("a.c", &[(1, 2), (10, 10)])]));
        let removed = "+++ a.c\n@@ -1,2 +0,0 @@\n-x\n-++ b.c\n@@ -9 +10 @@\n+y\n-z\n";
        assert_eq!(hunks(removed), changes(&[("a.c", &[(10, 10)])]));
    }

    #[test]
    fn a_line_that_is_no_hunk_has_none() {
        assert_eq!(hunk("@@ -1,2 +3,4 @@ x +5"), Some([(1, 2), (3, 4)]));
        assert_eq!(hunk("@@ -1 +3 @@"), Some([(1, 1), (3, 1)]));
        for line in [
            "@@ -1",
            "@@ -x +1 @@",
            "@@ -1 +x @@",
            "@@ -1,x +1 @@",
            "-@@ -1 +1 @@",
            "",
        ] {
            assert_eq!(hunk(line), None, "{line}");
        }
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start git")]
    fn git_says_what_changed_and_which_files_are_new() {
        let before = [("a.rs", "a\nb\nc\n"), ("in/é b.rs", "a\n"), ("c.rs", "a\n")];
        let root = repo("copies-since", &before);
        let after = [
            ("a.rs", "a\nx\ny\nc\n"),
            ("in/é b.rs", "b\n"),
            ("new ü.rs", "a\n"),
        ];
        for (path, text) in after {
            std::fs::write(root.join(path), text).unwrap();
        }
        assert_eq!(
            changed(&root, "HEAD"),
            Ok(changes(&[
                ("a.rs", &[(2, 3)]),
                ("in/é b.rs", &[(1, 1)]),
                ("new ü.rs", &[(1, u32::MAX)])
            ]))
        );
        assert_eq!(
            changed(&root.join("in"), "HEAD"),
            Ok(changes(&[("é b.rs", &[(1, 1)])]))
        );
    }

    #[test]
    fn what_git_said_counts_only_where_it_ran_well_and_was_read_whole() {
        let out = |code, cut| exec::Output {
            truncated: cut,
            ..exec::Output::of(Some(code), "a.rs\n", "fatal: no\n")
        };
        assert_eq!(said(out(0, false)), Ok("a.rs\n".to_string()));
        let why = |said: &str| Err(format!("git could not list the changes: {said}"));
        assert_eq!(said(out(0, true)), why("it says more than chock reads"));
        assert_eq!(said(out(1, true)), why("it says more than chock reads"));
        assert_eq!(said(out(128, false)), why("fatal: no"));
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start git")]
    fn a_revision_that_git_does_not_know_is_no_answer() {
        let root = repo("copies-since-no-rev", &[("a.rs", "a\n")]);
        let why = changed(&root, "nope").unwrap_err();
        assert!(why.starts_with("git could not list the changes: "), "{why}");
        assert!(why.contains("nope"), "{why}");
        assert_eq!(
            changed(&root, "--output=x"),
            Err("`--output=x` is not a revision".to_string())
        );
        let bare = tree("copies-since-no-git", &[("a.rs", "a\n")]);
        assert!(changed(&bare.join("none"), "HEAD").is_err());
    }
}
