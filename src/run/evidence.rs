//! Records chock's verdict against the commit it judged, so a landing gate can ask for it later.

use std::path::Path;

use crate::exec;

/// The directory that marks an Outpost repository, the only kind of tree that records a verdict.
const REPOSITORY: &str = ".outpost";

const RECORDER: &str = "outpost";

const TOOL: &str = "chock";
const KIND: &str = "gate";

/// Records a run's exit code through `outpost`.
pub fn record(root: &Path, command: &str, code: u8) {
    recorded(RECORDER, root, command, code);
}

/// Whether `recorder` took the verdict. It is already reported, so a recorder that refuses changes
/// nothing, and one that cannot start is only told.
#[expect(clippy::print_stderr, reason = "the run tells the user on stderr")]
fn recorded(recorder: &str, root: &Path, command: &str, code: u8) -> bool {
    let Some(argv) = argv(Tree::of(root), command, code) else {
        return false;
    };
    let words: Vec<&str> = argv.iter().map(String::as_str).collect();
    let ran = exec::run(recorder, &words, root);
    if let Err(why) = &ran {
        eprintln!("chock: {recorder} did not record the verdict: {why}");
    }
    ran.is_ok()
}

/// Whether a tree records verdicts: whether it holds the `REPOSITORY` directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tree {
    /// The tree holds the directory, so it records a verdict.
    Recording,
    /// Any other tree: nothing records a verdict.
    Plain,
}

impl Tree {
    /// The tree at `root`.
    #[must_use]
    pub fn of(root: &Path) -> Self {
        if crate::project::descends_into(&root.join(REPOSITORY)) {
            Self::Recording
        } else {
            Self::Plain
        }
    }
}

/// The `outpost evidence record` arguments for a run, or `None` outside an Outpost repository.
#[must_use]
pub fn argv(tree: Tree, command: &str, code: u8) -> Option<Vec<String>> {
    (tree == Tree::Recording).then(|| {
        vec![
            "evidence".to_string(),
            "record".to_string(),
            "--kind".to_string(),
            KIND.to_string(),
            "--tool".to_string(),
            TOOL.to_string(),
            "--command".to_string(),
            command.to_string(),
            "--exit-code".to_string(),
            code.to_string(),
        ]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn a_tree_records_only_while_it_holds_the_repository_directory() {
        let root = crate::testdir::make("evidence-tree");
        assert_eq!(Tree::of(&root), Tree::Plain);
        assert!(!recorded("chock-no-such-recorder", &root, "chock run", 0));
        std::fs::create_dir_all(root.join(REPOSITORY)).unwrap();
        assert_eq!(Tree::of(&root), Tree::Recording);
        // A recorder that cannot start is told on stderr, and the run goes on.
        assert!(!recorded("chock-no-such-recorder", &root, "chock run", 0));
        assert!(
            recorded("true", &root, "chock run", 0),
            "a recorder that took it"
        );
    }

    #[test]
    fn a_tree_that_keeps_no_commits_records_nothing() {
        assert_eq!(argv(Tree::Plain, "chock run", 0), None);
    }

    #[test]
    fn a_passing_run_is_recorded_with_the_command_that_produced_it() {
        assert_eq!(
            argv(Tree::Recording, "chock run slop", 0).unwrap(),
            [
                "evidence",
                "record",
                "--kind",
                "gate",
                "--tool",
                "chock",
                "--command",
                "chock run slop",
                "--exit-code",
                "0"
            ]
        );
    }

    /// The recorder reads any non-zero code as a failure.
    #[test]
    fn a_run_that_could_not_gate_is_recorded_as_a_failure_not_an_absence() {
        let argv = argv(Tree::Recording, "chock run", 2).unwrap();
        assert_eq!(argv.last().map(String::as_str), Some("2"));
    }
}
