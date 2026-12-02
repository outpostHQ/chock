//! The passes a commit carries in `.chock/cache.jsonl`, so another clone or worktree with the same
//! files recalls them. Only a local run reads them: CI judges every gate again.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::run::report::{GateReport, Verdict};

/// The passes, one to a line, so git can keep the lines of two branches that both wrote it.
pub const FILE: &str = ".chock/cache.jsonl";

/// The file that tells git to merge `FILE` by keeping the lines of both sides.
pub const ATTRIBUTES: &str = ".chock/.gitattributes";

/// The line of `ATTRIBUTES` that `FILE` needs.
const MERGED: &str = "cache.jsonl merge=union linguist-generated=true";

/// The largest report a line holds. A larger one, such as Miri's time for each test, stays local.
const LARGEST: usize = 64 * 1024;

/// One pass: the gate, the key another clone gives it, and the report it recalls.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Carried {
    /// The gate that passed.
    pub gate: String,
    /// The key another clone gives the pass.
    pub key: String,
    /// What the gate reported.
    pub report: GateReport,
}

impl Carried {
    /// The pass `report` of `gate`, under the key another clone gives it.
    #[must_use]
    pub fn new(gate: &str, key: &str, report: GateReport) -> Self {
        Self {
            gate: gate.to_string(),
            key: key.to_string(),
            report,
        }
    }
}

/// The pass the file holds for this gate under this key. A line that cannot be read is no pass.
#[must_use]
pub fn recall(root: &Path, gate: &str, key: &str) -> Option<GateReport> {
    let text = std::fs::read_to_string(root.join(FILE)).ok()?;
    let mut lines = text
        .lines()
        .filter_map(|line| serde_json::from_str::<Carried>(line).ok());
    let found = lines.find(|line| line.gate == gate && line.key == key)?;
    (found.report.verdict == Verdict::Pass).then_some(found.report)
}

/// The file for these passes: one line each, by gate. A verdict that is no pass, that left a record
/// to write, or that is larger than `LARGEST`, has no line.
#[must_use]
pub fn text(carried: &[Carried]) -> String {
    let fits = |line: &String| line.len() <= LARGEST;
    let passed = |carried: &&Carried| {
        carried.report.verdict == Verdict::Pass && crate::run::verdicts::keepable(&carried.report)
    };
    let mut lines: Vec<(&str, String)> = carried
        .iter()
        .filter(passed)
        .filter_map(|carried| Some((carried.gate.as_str(), serde_json::to_string(carried).ok()?)))
        .filter(|(_, line)| fits(line))
        .collect();
    lines.sort();
    lines.dedup_by(|later, first| later.0 == first.0);
    lines.into_iter().map(|(_, line)| line + "\n").collect()
}

/// The attributes file with the line `FILE` needs, or `None` where it holds that line already.
#[must_use]
pub fn attributes(held: &str) -> Option<String> {
    if held.lines().any(|line| line.trim() == MERGED) {
        return None;
    }
    let ends = held.is_empty() || held.ends_with('\n');
    Some(format!("{held}{}{MERGED}\n", if ends { "" } else { "\n" }))
}

/// Writes `text` to `file` and adds it to the index; `Ok(false)` where git did not add it.
fn written(root: &Path, index: Option<&Path>, file: &str, text: &str) -> Result<bool, String> {
    let staging = crate::project::vcs::Staging::before(root, index, file);
    let path = root.join(file);
    let made = path.parent().map_or(Ok(()), std::fs::create_dir_all);
    made.and_then(|()| crate::project::document::write(&path, text))
        .map_err(|why| format!("could not write {file}: {why}"))?;
    Ok(staging
        .and_then(|staging| staging.add(root, file))
        .is_some())
}

/// Writes these passes and the attributes beside them, and adds both to the commit the hook gates,
/// whose index is `index`. Says what it did; `None` where there was no pass to write.
#[must_use]
pub fn carry(root: &Path, carried: &[Carried], index: Option<&Path>) -> Option<String> {
    let lines = text(carried);
    if lines.is_empty() {
        return None;
    }
    let count = lines.lines().count();
    let held = std::fs::read_to_string(root.join(ATTRIBUTES)).unwrap_or_default();
    let files = [(ATTRIBUTES, attributes(&held)), (FILE, Some(lines))];
    let mut unstaged = Vec::new();
    for (file, wanted) in files {
        let Some(wanted) = wanted else { continue };
        match written(root, index, file, &wanted) {
            Ok(true) => {}
            Ok(false) => unstaged.push(file),
            Err(why) => return Some(why),
        }
    }
    Some(if unstaged.is_empty() {
        format!("{FILE} carries {count} pass(es) into this commit")
    } else {
        let files = unstaged.join(" and ");
        format!("wrote {files}, which git did not stage: commit with this change")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A line is a pass that measured and wrote nothing, small enough to commit: one for each
    /// gate, in the order of the gates, so two commits of one tree write the same file.
    #[test]
    fn only_a_small_pass_with_nothing_to_write_gets_a_line_and_each_gate_one() {
        let large = GateReport {
            tests_ms: (0..LARGEST).map(|at| (at.to_string(), 1)).collect(),
            ..GateReport::passing("c")
        };
        let wrote = GateReport {
            tightened: Some(crate::run::baseline::Series::new()),
            ..GateReport::passing("b")
        };
        let all = [
            Carried::new("z", "k1", GateReport::passing("z")),
            Carried::new("a", "k2", GateReport::passing("a")),
            Carried::new("a", "k3", GateReport::passing("a")),
            Carried::new("b", "k4", wrote),
            Carried::new("c", "k5", large),
            Carried::new(
                "d",
                "k6",
                GateReport::new("d", Verdict::Tripped, "chock run d"),
            ),
        ];
        let said = text(&all);
        let keys: Vec<(String, String)> = said
            .lines()
            .map(|line| serde_json::from_str::<Carried>(line).unwrap())
            .map(|line| (line.gate, line.key))
            .collect();
        let expected = [("a", "k2"), ("z", "k1")].map(|(g, k)| (g.to_string(), k.to_string()));
        assert_eq!(keys, expected);
        assert_eq!(text(&[]), "");
    }

    /// A pass answers for its gate under its key alone; a tripped line, or one cut short, never.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_line_answers_only_for_its_gate_under_its_key_and_only_with_a_pass() {
        let tripped = GateReport::new("t", Verdict::Tripped, "chock run t");
        let line =
            |gate, key, report| serde_json::to_string(&Carried::new(gate, key, report)).unwrap();
        let file = [
            line("a", "k", GateReport::passing("a")),
            line("t", "k", tripped),
            "{ cut".to_string(),
        ];
        let dir = crate::testdir::tree("committed", &[(FILE, &file.join("\n"))]);
        assert_eq!(recall(&dir, "a", "k"), Some(GateReport::passing("a")));
        assert_eq!(recall(&dir, "a", "other"), None);
        assert_eq!(recall(&dir, "b", "k"), None);
        assert_eq!(recall(&dir, "t", "k"), None, "a trip is judged again");
        let none = crate::testdir::tree("committed", &[]);
        assert_eq!(recall(&none, "a", "k"), None);
    }

    /// A commit carries its passes and the merge line in its index; outside git both are written
    /// and left for the person to commit, and a file that cannot be written stops the carry.
    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn a_commit_carries_its_passes_and_the_merge_line_in_its_index() {
        assert_eq!(carry(Path::new("/"), &[], None), None, "no pass, no file");
        let passes = [Carried::new("a", "k", GateReport::passing("a"))];
        let outside = crate::testdir::tree("carried-outside", &[]);
        let left = format!(
            "wrote {ATTRIBUTES} and {FILE}, which git did not stage: commit with this change"
        );
        assert_eq!(carry(&outside, &passes, None), Some(left));
        let dir = crate::testdir::repo("carried", &[("a.rs", "fn a() {}\n")]);
        let said = carry(&dir, &passes, None);
        let into = format!("{FILE} carries 1 pass(es) into this commit");
        assert_eq!(said, Some(into.clone()));
        let staged = crate::exec::run("git", &["diff", "--cached", "--name-only"], &dir).unwrap();
        assert_eq!(staged.stdout, format!("{ATTRIBUTES}\n{FILE}\n"));
        assert_eq!(recall(&dir, "a", "k"), Some(GateReport::passing("a")));
        assert_eq!(
            carry(&dir, &passes, None),
            Some(into),
            "the merge line once"
        );
        std::fs::remove_file(dir.join(FILE)).unwrap();
        std::fs::create_dir(dir.join(FILE)).unwrap();
        let stopped = carry(&dir, &passes, None).unwrap();
        assert!(
            stopped.starts_with(&format!("could not write {FILE}: ")),
            "{stopped}"
        );
    }

    /// The attributes gain the merge line once, after what they held.
    #[test]
    fn the_attributes_gain_the_merge_line_once() {
        let line = format!("{MERGED}\n");
        assert_eq!(attributes(""), Some(line.clone()));
        assert_eq!(attributes("x -diff"), Some(format!("x -diff\n{line}")));
        assert_eq!(attributes("x -diff\n"), Some(format!("x -diff\n{line}")));
        assert_eq!(attributes(&format!("x\n  {MERGED}\n")), None);
    }
}
