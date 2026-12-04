//! The shape of each unpushed commit message, never its prose: subject width and ending, body
//! length and line width, and a trailer crediting a tool.

use crate::run::report::Finding;
use crate::run::verdicts::Reads;
use crate::run::{Ctx, Gate, Group, Kind, Outcome};

/// The `commits` gate: the shape of each unpushed commit message.
pub const GATE: Gate = Gate::new(
    "commits",
    Group::Quality,
    Kind::Binary(check),
    "every commit not yet upstream has a subject that fits and a body that is not an essay",
)
.reading(Reads::tree_and(&[]).and_commits().versioned("commits-v1"));

/// The widest subject that does not wrap in a terminal or most review interfaces.
pub const SUBJECT: usize = 72;

/// The most non-blank body lines; past this a message is usually recounting the diff.
pub const BODY: usize = 12;

/// The widest body line that does not wrap where `git log` indents it.
pub const WIDTH: usize = 72;

/// The message limits a project allows; chock's numbers are only the default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The most characters a subject line may hold.
    pub subject: usize,
    /// The most non-blank lines below the subject.
    pub body: usize,
    /// The most characters a line below the subject may hold.
    pub width: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            subject: SUBJECT,
            body: BODY,
            width: WIDTH,
        }
    }
}

impl Limits {
    /// A project that named one limit keeps chock's answer for the other.
    #[must_use]
    pub fn of(said: Option<crate::project::config::Message>) -> Self {
        let Some(said) = said else {
            return Self::default();
        };
        Self {
            subject: said.subject.unwrap_or(SUBJECT),
            body: said.body.unwrap_or(BODY),
            width: said.width.unwrap_or(WIDTH),
        }
    }
}

/// A trailer that credits the tool rather than the person who decided.
const TOOL_TRAILERS: [&str; 3] = [
    "co-authored-by: claude",
    "generated with",
    "co-authored-by: ai",
];

fn check(ctx: &Ctx) -> Result<Outcome, String> {
    let messages = crate::project::vcs::unpushed(&ctx.root, ctx.vcs)?;
    let findings: Vec<Finding> = messages
        .iter()
        .flat_map(|(commit, message)| faults(commit, message, ctx.message))
        .collect();
    Ok(Outcome::of(findings))
}

/// A hash cut to eight characters; any other label is returned whole.
fn abbreviated(commit: &str) -> String {
    if commit.chars().all(|c| c.is_ascii_hexdigit()) {
        return commit.chars().take(8).collect();
    }
    commit.to_string()
}

/// What is wrong with the shape of one commit's message, each fault naming the short hash.
#[must_use]
pub fn faults(commit: &str, message: &str, limits: Limits) -> Vec<Finding> {
    let short = abbreviated(commit);
    let fault = |what: &str| Finding::at("", what).item(&short);
    let mut found = Vec::new();
    let mut lines = message.lines();
    let Some(subject) = lines.next() else {
        found.push(fault("the message is empty"));
        return found;
    };
    if subject.chars().count() > limits.subject {
        found.push(fault(&format!(
            "the subject is {} characters; past {} it wraps where it is read",
            subject.chars().count(),
            limits.subject
        )));
    }
    if subject.ends_with('.') {
        found.push(fault(
            "the subject ends in a full stop, which reads as half a sentence",
        ));
    }
    let rest: Vec<&str> = lines.collect();
    if rest.first().is_some_and(|line| !line.trim().is_empty()) {
        found.push(fault(
            "the body starts on the line below the subject, with no blank between",
        ));
    }
    let body = rest.iter().filter(|line| !line.trim().is_empty()).count();
    if body > limits.body {
        found.push(fault(&format!(
            "the body is {body} lines; past {} it is recounting the diff, which the diff says",
            limits.body
        )));
    }
    // A body line with no space, such as a URL or a path, has no place to wrap.
    let wide = (2..)
        .zip(rest)
        .filter(|(_, line)| line.chars().count() > limits.width && line.trim().contains(' '));
    found.extend(wide.map(|(line, text)| {
        fault(&format!(
            "line {} is {} characters; past {} it wraps where it is read",
            line,
            text.chars().count(),
            limits.width
        ))
    }));
    let lowered = message.to_lowercase();
    if TOOL_TRAILERS.iter().any(|mark| lowered.contains(mark)) {
        found.push(fault(
            "a trailer credits a tool; the person who decided is the author",
        ));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_that_writes_longer_messages_sets_its_own_limits() {
        let theirs = Limits::of(Some(crate::project::config::Message {
            subject: Some(100),
            body: Some(60),
            width: Some(100),
        }));
        let long = format!(
            "{}\n\n{}{}",
            "x".repeat(90),
            "a line\n".repeat(39),
            "a word ".repeat(13)
        );
        assert_eq!(faults("abcdef1234", &long, theirs), Vec::<Finding>::new());
        let refused = rendered(&long);
        assert_eq!(
            refused,
            vec![
                format!(
                    "abcdef12: the subject is 90 characters; past {SUBJECT} it wraps where it is read"
                ),
                format!(
                    "abcdef12: the body is 40 lines; past {BODY} it is recounting the diff, which the diff says"
                ),
                format!(
                    "abcdef12: line 42 is 91 characters; past {WIDTH} it wraps where it is read"
                ),
            ]
        );
    }

    #[test]
    fn naming_one_limit_keeps_chocks_answer_for_the_other() {
        let wider = Limits::of(Some(crate::project::config::Message {
            subject: Some(100),
            body: None,
            width: None,
        }));
        assert_eq!(wider.subject, 100);
        assert_eq!(wider.body, BODY);
        assert_eq!(wider.width, WIDTH);
    }

    #[test]
    fn a_project_that_names_no_limits_gets_chocks_own() {
        assert_eq!(Limits::of(None), Limits::default());
        assert_eq!(Limits::default().subject, SUBJECT);
        assert_eq!(Limits::default().body, BODY);
        assert_eq!(Limits::default().width, WIDTH);
    }

    fn rendered(message: &str) -> Vec<String> {
        faults("abcdef1234", message, Limits::default())
            .iter()
            .map(Finding::render)
            .collect()
    }

    #[test]
    fn a_message_with_a_short_subject_and_a_short_body_is_clean() {
        assert_eq!(
            rendered(
                "Stop the walk descending into .outpost\n\nIt read the repository's own\nbookkeeping as source.\n"
            ),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_subject_wider_than_a_log_line_is_reported_with_its_width() {
        let long = "x".repeat(80);
        assert_eq!(
            rendered(&long),
            ["abcdef12: the subject is 80 characters; past 72 it wraps where it is read"]
        );
    }

    #[test]
    fn a_subject_at_exactly_the_width_is_allowed_and_one_past_it_is_not() {
        assert_eq!(rendered(&"x".repeat(SUBJECT)), Vec::<String>::new());
        assert_eq!(
            rendered(&"x".repeat(SUBJECT + 1)),
            [format!(
                "abcdef12: the subject is {} characters; past {SUBJECT} it wraps where it is read",
                SUBJECT + 1
            )]
        );
    }

    /// Blank lines between paragraphs do not count against the body.
    #[test]
    fn a_body_of_exactly_the_limit_is_not_reported() {
        for (reason, times) in [("a reason\n", BODY), ("a reason\n\n", 10)] {
            let message = format!("Fix the walk\n\n{}", reason.repeat(times));
            assert_eq!(rendered(&message), Vec::<String>::new(), "{message}");
        }
    }

    #[test]
    fn a_subject_ending_in_a_full_stop_is_reported() {
        assert_eq!(
            rendered("Fix the walk."),
            ["abcdef12: the subject ends in a full stop, which reads as half a sentence"]
        );
    }

    #[test]
    fn a_body_that_starts_without_a_blank_line_is_reported() {
        assert_eq!(
            rendered("Fix the walk\nIt descended into .outpost."),
            ["abcdef12: the body starts on the line below the subject, with no blank between"]
        );
    }

    #[test]
    fn a_body_past_the_limit_is_reported_with_its_length() {
        let essay = format!("Fix the walk\n\n{}", "a reason\n".repeat(13));
        assert_eq!(
            rendered(&essay),
            [
                "abcdef12: the body is 13 lines; past 12 it is recounting the diff, which the diff says"
            ]
        );
    }

    #[test]
    fn a_body_line_past_the_width_is_reported_by_its_line_and_a_url_is_not() {
        let at_width = format!("a {}", "x".repeat(WIDTH - 2));
        let past = format!("a {}", "x".repeat(WIDTH - 1));
        let url = format!("https://example.com/{}", "x".repeat(WIDTH));
        let message = format!("Fix the walk\n\n{at_width}\n{past}\n  {url}\n");
        assert_eq!(
            rendered(&message),
            [format!(
                "abcdef12: line 4 is {} characters; past {WIDTH} it wraps where it is read",
                WIDTH + 1
            )]
        );
    }

    #[test]
    fn a_trailer_crediting_a_tool_is_reported_whatever_its_case() {
        assert_eq!(
            rendered("Fix the walk\n\nCo-Authored-By: Claude <noreply@anthropic.com>"),
            ["abcdef12: a trailer credits a tool; the person who decided is the author"]
        );
        assert_eq!(
            rendered("Fix the walk\n\n🤖 Generated with something"),
            ["abcdef12: a trailer credits a tool; the person who decided is the author"]
        );
    }

    #[test]
    fn a_label_that_is_not_a_hash_is_shown_whole() {
        assert_eq!(abbreviated("abcdef1234567"), "abcdef12");
        assert_eq!(abbreviated("abc"), "abc");
        assert_eq!(abbreviated("this message"), "this message");
    }

    /// Each commit a push would carry is judged under its own short hash.
    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn each_commit_a_push_would_carry_is_judged() {
        let dir = crate::testdir::repo("commits-unpushed", &[("a.txt", "")]);
        let commit = "-c user.name=t -c user.email=t@e commit -q --allow-empty -m Change.";
        for step in ["branch base", "branch -u base", commit] {
            let args: Vec<&str> = step.split(' ').collect();
            assert!(
                crate::exec::run("git", &args, &dir).unwrap().success(),
                "{step}"
            );
        }
        let mut ctx = Ctx::at(&dir);
        ctx.vcs = Some(crate::project::vcs::Kind::Git);
        let found = check(&ctx).unwrap().findings;
        let said: Vec<&str> = found.iter().map(|it| it.message.as_str()).collect();
        let full_stop = "the subject ends in a full stop, which reads as half a sentence";
        assert_eq!(said, [full_stop]);
    }

    #[test]
    fn an_empty_message_is_reported_rather_than_read_as_clean() {
        assert_eq!(rendered(""), ["abcdef12: the message is empty"]);
    }
}
