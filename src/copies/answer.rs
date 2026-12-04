//! One question about copies and its answer, for the command and for the servers.

use std::path::Path;

use super::asked::{About, Asked};
use super::report::{Likes, Report, Two};
use super::{Tree, like, page, since};
use crate::project::Listing;
use crate::project::document;

/// What a question about copies brings back.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Answer {
    Tree(Box<Report>),
    Like(Likes),
    Two(Box<Two>),
}

impl Answer {
    pub(crate) fn json(&self) -> String {
        match self {
            Self::Tree(report) => serde_json::to_string_pretty(report),
            Self::Like(likes) => serde_json::to_string_pretty(likes),
            Self::Two(two) => serde_json::to_string_pretty(two),
        }
        .unwrap_or_default()
    }

    pub(crate) fn text(&self) -> String {
        match self {
            Self::Tree(report) => report.render(),
            Self::Like(likes) => likes.render(),
            Self::Two(two) => two.render(),
        }
    }

    /// Whether more of the lines are copies than was allowed.
    pub(crate) fn is_over(&self, most: Option<f64>) -> bool {
        match (self, most) {
            (Self::Tree(report), Some(most)) => report.percent > most,
            _ => false,
        }
    }
}

/// Answers a question about the tree at `root`; `draft` brings the code that was typed.
///
/// # Errors
///
/// When the tree, git or the page file does not let the question be answered.
pub(crate) fn answer(
    root: &Path,
    asked: &Asked<'_>,
    draft: impl FnOnce() -> Result<String, String>,
) -> Result<Answer, String> {
    let listing = std::sync::OnceLock::<Result<Listing, String>>::new();
    let read = || Tree::read(&listing, root);
    match &asked.about {
        About::Two(left, right) => {
            let two = like::two(root, left, right)?;
            Ok(Answer::Two(Box::new(two)))
        }
        About::Like(lines) => like::like(read()?, root, lines, asked.limits).map(Answer::Like),
        About::Draft(ending) => {
            like::draft(read()?, ending, draft()?, asked.limits).map(Answer::Like)
        }
        About::Tree => {
            let tree = read()?;
            let changed = asked.since.map(|rev| since::changed(root, rev));
            let changed = changed.transpose()?;
            let pairs = tree.pairs(asked.limits, None);
            let report = Report::of(&tree, &pairs, asked, changed.as_ref());
            if let Some(path) = asked.html {
                let page = page::page(&tree, &report);
                let written =
                    std::path::absolute(path).and_then(|whole| document::write(&whole, &page));
                written.map_err(|why| format!("cannot write {path}: {why}"))?;
            }
            Ok(Answer::Tree(Box::new(report)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::samples::COPY;
    use super::*;
    use crate::testdir;

    fn asked(root: &Path, words: &str) -> Result<Answer, String> {
        let words: Vec<&str> = words.split_whitespace().collect();
        answer(root, &Asked::read(&words)?, || Ok(COPY.to_string()))
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn each_question_has_its_answer_as_text_and_as_json() {
        let root = testdir::tree("copies-answer", &[("a.rs", COPY), ("b.rs", COPY)]);
        for (words, text, key) in [
            ("", "chock copies: 10 of 10 code line(s) (100.0%)", "rows"),
            (
                "--like a.rs:1-5",
                "chock copies: 1 place(s) like a.rs:1-5",
                "places",
            ),
            (
                "--like - --lang rs",
                "chock copies: 2 place(s) like the draft",
                "places",
            ),
            (
                "--compare a.rs:1-5 b.rs:1-5",
                "chock copies: identical, 100%",
                "values",
            ),
        ] {
            let found = asked(&root, words).unwrap();
            assert!(found.text().starts_with(text), "{}", found.text());
            let json: serde_json::Value = serde_json::from_str(&found.json()).unwrap();
            assert!(
                json.get(key).is_some_and(serde_json::Value::is_array),
                "{json}"
            );
        }
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn only_a_tree_with_more_copies_than_allowed_is_over() {
        let one = format!("{COPY}{COPY}");
        let half = super::super::samples::code(9, 10);
        let root = testdir::tree("copies-over", &[("a.rs", &one), ("b.rs", &half)]);
        let found = asked(&root, "").unwrap();
        assert!(found.is_over(Some(49.9)));
        assert!(!found.is_over(Some(50.0)) && !found.is_over(Some(50.1)) && !found.is_over(None));
        let likes = asked(&root, "--like a.rs:1-5").unwrap();
        assert!(!likes.is_over(Some(0.0)));
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn the_page_is_written_where_it_was_asked_for() {
        let root = testdir::tree("copies-page", &[("a.rs", COPY), ("b.rs", COPY)]);
        let page = root.join("page.html");
        let path = page.to_string_lossy().into_owned();
        let words = ["--html", path.as_str()];
        answer(&root, &Asked::read(&words).unwrap(), || Err(String::new())).unwrap();
        assert!(std::fs::read_to_string(&page).unwrap().contains("a.rs:1-5"));
        let gone = root.join("none/page.html").to_string_lossy().into_owned();
        let words = ["--html", gone.as_str()];
        let why = answer(&root, &Asked::read(&words).unwrap(), || Err(String::new())).unwrap_err();
        assert!(why.starts_with(&format!("cannot write {gone}: ")), "{why}");
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn what_stops_a_question_is_said() {
        let root = testdir::tree("copies-stops", &[("a.rs", COPY)]);
        let draft = Asked::read(&["--like", "-", "--lang", "rs"]).unwrap();
        let why = answer(&root, &draft, || Err("no stdin".to_string()));
        assert_eq!(why, Err("no stdin".to_string()));
        assert!(asked(&root, "--like none.rs:1-2").is_err());
        assert!(asked(&root, "--compare a.rs:1-2 none.rs:1-2").is_err());
        assert!(asked(&root, "--since -x").is_err());
        assert!(asked(&root.join("none"), "").is_err());
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start git")]
    fn the_changed_lines_of_a_tree_are_those_that_git_names() {
        let root = testdir::repo(
            "copies-answer-since",
            &[("a.rs", COPY), ("b.rs", "one();\n")],
        );
        std::fs::write(root.join("b.rs"), super::super::samples::shifted(&[])).unwrap();
        let found = asked(&root, "--since HEAD").unwrap();
        let text = "chock copies: 5 of 5 code line(s) changed since HEAD (100.0%)";
        assert!(found.text().starts_with(text), "{}", found.text());
    }
}
