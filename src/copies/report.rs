//! What `chock copies` says, as text and as JSON.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use serde::Serialize;

use super::Tree;
use super::asked::Asked;
use super::find::Pair;
use super::find::of;
use super::group::{Group, Place, copied, groups};
use super::plan::{Block, Match, Plan, Range, Side, said};
use super::since::Changed;

/// Lines of a file.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub(crate) struct At {
    pub(crate) file: String,
    pub(crate) line: u32,
    pub(crate) end_line: u32,
}

impl At {
    pub(crate) fn of(tree: &Tree, place: &Place) -> Self {
        let file = tree.files.get(place.file);
        let (line, end_line) = file.map_or((0, 0), |file| file.lines(&place.span()));
        let file = file.map_or_else(String::new, |file| file.shown.clone());
        Self {
            file,
            line,
            end_line,
        }
    }

    pub(crate) fn said(&self) -> String {
        format!("{}:{}-{}", self.file, self.line, self.end_line)
    }
}

/// A value that a place has of its own, and what the other places have for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Parameter {
    pub(crate) value: String,
    pub(crate) others: Vec<String>,
}

/// Lines that differ between the first place and another one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Differs {
    /// The number of the other place in the group, where the first place is 0.
    pub(crate) place: usize,
    pub(crate) first: Option<(u32, u32)>,
    pub(crate) other: Option<(u32, u32)>,
}

impl From<&(usize, Block)> for Differs {
    fn from((place, block): &(usize, Block)) -> Self {
        Self {
            place: *place,
            first: block.left,
            other: block.right,
        }
    }
}

impl From<(String, Vec<String>)> for Parameter {
    fn from((value, others): (String, Vec<String>)) -> Self {
        Self { value, others }
    }
}

/// Places that say the same, and what a person does with them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Row {
    pub(crate) likeness: &'static str,
    pub(crate) removable_lines: usize,
    pub(crate) places: Vec<At>,
    pub(crate) plan: Option<String>,
    pub(crate) parameters: Vec<Parameter>,
    pub(crate) blocks: Vec<Differs>,
}

impl Row {
    fn of(tree: &Tree, group: &Group) -> Self {
        let (plan, parameters, blocks) = planned(tree, group);
        Self {
            likeness: group.likeness.word(),
            removable_lines: group.lines,
            places: group.places.iter().map(|at| At::of(tree, at)).collect(),
            plan,
            parameters,
            blocks,
        }
    }
}

/// The plan of a group in one line, its parameters, and the blocks that differ.
fn planned(tree: &Tree, group: &Group) -> (Option<String>, Vec<Parameter>, Vec<Differs>) {
    let side = |place: &Place| Some(Side::of(tree.files.get(place.file)?, place.span()));
    let sides: Vec<Side<'_>> = group.places.iter().take(PLACES).filter_map(side).collect();
    let plan = Plan::of(&sides);
    let line = |plan: &Plan| said(plan.parameters.len(), plan.blocks.len());
    let (line, plan) = (plan.as_ref().map(line), plan.unwrap_or_default());
    let parameters = plan.parameters.into_iter().map(Parameter::from).collect();
    let blocks = plan.blocks.iter().map(Differs::from).collect();
    (line, parameters, blocks)
}

/// The copies of a tree.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct Report {
    pub(crate) chock: String,
    pub(crate) files: usize,
    /// Files that were not read: a program wrote them, or they are not text.
    pub(crate) left_out: usize,
    /// The revision that the lines changed since; none for the whole tree.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) since: Option<String>,
    pub(crate) code_lines: usize,
    pub(crate) copied_lines: usize,
    pub(crate) percent: f64,
    /// How many groups there are; `rows` can have fewer.
    pub(crate) groups: usize,
    pub(crate) rows: Vec<Row>,
}

impl Report {
    /// The copies that `pairs` are, or those in the lines that changed.
    pub(crate) fn of(
        tree: &Tree,
        pairs: &[Pair],
        asked: &Asked<'_>,
        changed: Option<&Changed>,
    ) -> Self {
        let counts = |shown: &str, line: u32| {
            let touched = |lines: &Vec<(u32, u32)>| {
                lines
                    .iter()
                    .any(|&(first, last)| first <= line && line <= last)
            };
            changed.is_none_or(|changed| changed.get(shown).is_some_and(touched))
        };
        let mut code_lines = 0;
        let mut copied_lines = 0;
        for (file, copied) in tree.files.iter().zip(copied(tree, pairs)) {
            let code: BTreeSet<u32> = file.tokens.iter().map(|token| token.line).collect();
            let of_interest = |line: &&u32| counts(&file.shown, **line);
            code_lines = code
                .iter()
                .filter(of_interest)
                .count()
                .saturating_add(code_lines);
            copied_lines = copied
                .iter()
                .filter(of_interest)
                .count()
                .saturating_add(copied_lines);
        }
        let of_interest = |place: &Place| {
            tree.files.get(place.file).is_some_and(|file| {
                let mut tokens = of(&file.tokens, place.span()).iter();
                tokens.any(|token| counts(&file.shown, token.line))
            })
        };
        let mut found = groups(tree, pairs);
        found.retain(|group| changed.is_none() || group.places.iter().any(of_interest));
        let top = if asked.top == 0 {
            found.len()
        } else {
            asked.top
        };
        let shown = found.iter().take(top);
        Self {
            chock: env!("CARGO_PKG_VERSION").to_string(),
            files: tree.files.len(),
            left_out: tree.left_out,
            since: asked.since.map(str::to_string),
            code_lines,
            copied_lines,
            percent: percent(copied_lines, code_lines),
            groups: found.len(),
            rows: shown.map(|group| Row::of(tree, group)).collect(),
        }
    }

    pub(crate) fn render(&self) -> String {
        let of = match &self.since {
            Some(rev) => format!("code line(s) changed since {rev}"),
            None => "code line(s)".to_string(),
        };
        let mut out = format!(
            "chock copies: {} of {} {of} ({:.1}%) are copied, in {} group(s); {} file(s) read, {} left out\n",
            self.copied_lines,
            self.code_lines,
            self.percent,
            self.groups,
            self.files,
            self.left_out
        );
        for row in &self.rows {
            out.push('\n');
            let _ = writeln!(
                out,
                "{}, {} place(s), {} removable line(s)",
                row.likeness,
                row.places.len(),
                row.removable_lines
            );
            for place in row.places.iter().take(PLACES) {
                let _ = writeln!(out, "  {}", place.said());
            }
            if row.places.len() > PLACES {
                let more = row.places.len().saturating_sub(PLACES);
                let _ = writeln!(out, "  and {more} more; `--json` has each one");
            }
            if let Some(plan) = &row.plan {
                let _ = writeln!(out, "  plan: {plan}");
            }
            for parameter in row.parameters.iter().take(PARAMETERS) {
                let others = parameter.others.join(" | ");
                let _ = writeln!(out, "    {} -> {others}", parameter.value);
            }
        }
        let more = self.groups.saturating_sub(self.rows.len());
        if more > 0 {
            let _ = writeln!(out, "\n{more} more group(s); `--top 0` shows all of them");
        }
        out
    }
}

/// How many places of a group the text shows and a plan compares.
const PLACES: usize = 8;

/// How many parameters of a group the text shows; JSON has all of them.
const PARAMETERS: usize = 8;

/// How much of `whole` the `part` is, out of 100 and rounded to two places.
pub(crate) fn percent(part: usize, whole: usize) -> f64 {
    let number = |n: usize| f64::from(u32::try_from(n).unwrap_or(u32::MAX));
    if whole == 0 {
        0.0
    } else {
        (number(part) * 10_000.0 / number(whole)).round() / 100.0
    }
}

/// A place that is like the one that was asked about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Alike {
    pub(crate) likeness: &'static str,
    /// Tokens that both places have.
    pub(crate) shared_tokens: usize,
    #[serde(flatten)]
    pub(crate) at: At,
    /// Which lines of the code that was asked about it is like.
    pub(crate) like: (u32, u32),
}

/// What is like some code, most alike first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Likes {
    pub(crate) chock: String,
    /// The code that was asked about.
    pub(crate) like: String,
    pub(crate) places: Vec<Alike>,
}

impl Likes {
    pub(crate) fn render(&self) -> String {
        let count = self.places.len();
        let mut out = format!("chock copies: {count} place(s) like {}\n", self.like);
        for place in &self.places {
            let _ = writeln!(
                out,
                "  {}  {}, {} token(s) the same as lines {}-{}",
                place.at.said(),
                place.likeness,
                place.shared_tokens,
                place.like.0,
                place.like.1
            );
        }
        out
    }
}

/// A value that two places do not have in common.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Other {
    pub(crate) left: String,
    pub(crate) right: String,
    pub(crate) lines: (u32, u32),
    /// Whether each place declares the name for itself, so it needs no parameter.
    pub(crate) own: bool,
}

/// What two places have in common.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Two {
    pub(crate) chock: String,
    pub(crate) left: At,
    pub(crate) right: At,
    /// None where they are not alike.
    pub(crate) likeness: Option<&'static str>,
    /// Tokens that agree, in percent of both places.
    pub(crate) percent: usize,
    pub(crate) plan: String,
    pub(crate) values: Vec<Other>,
    /// Lines that only one place has, or that the two have in its place.
    pub(crate) blocks: Vec<(Range, Range)>,
}

impl Two {
    pub(crate) fn of(places: (At, At), found: &Match) -> Self {
        let other = |value: &super::plan::Value| Other {
            left: value.left.clone(),
            right: value.right.clone(),
            lines: value.lines,
            own: value.own,
        };
        let alike = found.likeness.map(|_| found).into_iter();
        Self {
            chock: env!("CARGO_PKG_VERSION").to_string(),
            left: places.0,
            right: places.1,
            likeness: found.likeness.map(super::Likeness::word),
            percent: found.percent,
            plan: found.plan(),
            values: alike
                .clone()
                .flat_map(|found| &found.values)
                .map(other)
                .collect(),
            blocks: alike
                .flat_map(|found| &found.blocks)
                .map(|block| (block.left, block.right))
                .collect(),
        }
    }

    pub(crate) fn render(&self) -> String {
        let likeness = self.likeness.unwrap_or("not alike");
        let mut out = format!(
            "chock copies: {likeness}, {}% of the tokens agree\n  {}\n  {}\n  plan: {}\n",
            self.percent,
            self.left.said(),
            self.right.said(),
            self.plan
        );
        for value in &self.values {
            let own = if value.own { " (each declares it)" } else { "" };
            let _ = writeln!(
                out,
                "  value: {} (line {}) | {} (line {}){own}",
                value.left, value.lines.0, value.right, value.lines.1
            );
        }
        for (left, right) in &self.blocks {
            let said = |lines: &Option<(u32, u32)>| match lines {
                Some((first, last)) => format!("lines {first}-{last}"),
                None => "nothing".to_string(),
            };
            let _ = writeln!(out, "  differs: {} | {}", said(left), said(right));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::super::samples::{COPY, code, paired};
    use super::*;

    /// The report on some files, as `words` ask for it.
    fn report(files: &[(&str, &str)], words: &[&str], changed: Option<&Changed>) -> Report {
        let (tree, pairs) = paired(files);
        Report::of(&tree, &pairs, &Asked::read(words).unwrap(), changed)
    }

    const VERSION: &str = env!("CARGO_PKG_VERSION");

    #[test]
    fn a_report_counts_the_lines_and_shows_each_group_with_its_plan() {
        let other = COPY.replace("limit", "most");
        let mut report = report(
            &[("a.rs", COPY), ("b.rs", &other), ("c.rs", "x();\n\n")],
            &[],
            None,
        );
        report.left_out = 2;
        assert_eq!(
            report.render(),
            "chock copies: 10 of 11 code line(s) (90.9%) are copied, in 1 group(s); 3 file(s) read, \
             2 left out\n\nrenamed, 2 place(s), 5 removable line(s)\n  a.rs:1-5\n  b.rs:1-5\n  \
             plan: keep one; 1 value becomes a parameter\n    limit -> most\n"
        );
        assert_eq!(
            serde_json::to_value(&report).unwrap(),
            serde_json::json!({
                "chock": VERSION, "files": 3, "left_out": 2, "code_lines": 11, "copied_lines": 10,
                "percent": 90.91, "groups": 1,
                "rows": [{
                    "likeness": "renamed", "removable_lines": 5,
                    "places": [
                        {"file": "a.rs", "line": 1, "end_line": 5},
                        {"file": "b.rs", "line": 1, "end_line": 5},
                    ],
                    "plan": "keep one; 1 value becomes a parameter",
                    "parameters": [{"value": "limit", "others": ["most"]}],
                    "blocks": [],
                }],
            })
        );
    }

    #[test]
    fn a_report_on_changed_lines_counts_only_those() {
        let second = format!("one();\n{COPY}");
        let files = [
            ("a.rs", COPY),
            ("b.rs", second.as_str()),
            ("c.rs", COPY),
            ("d.rs", "x();\ny();\n"),
        ];
        let changed = Changed::from([
            ("b.rs".to_string(), vec![(1, 2), (6, 6)]),
            ("d.rs".to_string(), vec![(2, 2)]),
        ]);
        let found = report(&files, &["--since", "main"], Some(&changed));
        assert_eq!((found.code_lines, found.copied_lines), (4, 2));
        assert_eq!((found.groups, found.rows.len()), (1, 1));
        assert!(found.render().starts_with(
            "chock copies: 2 of 4 code line(s) changed since main (50.0%) are copied, in 1 group(s)"
        ));
        let changed = Changed::from([("d.rs".to_string(), vec![(1, 2)])]);
        let found = report(&files, &["--since", "main"], Some(&changed));
        assert_eq!(
            (found.code_lines, found.copied_lines, found.groups),
            (2, 0, 0)
        );
        let json = serde_json::to_value(&found).unwrap();
        assert_eq!(json.get("since"), Some(&serde_json::json!("main")));
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri takes too long over places too large to compare")]
    fn a_group_too_large_to_compare_has_no_plan() {
        let large = code(7, 700);
        let found = report(&[("a.rs", &large), ("b.rs", &large)], &[], None);
        let row = found.rows.first().unwrap();
        assert_eq!((row.plan.as_deref(), row.places.len()), (None, 2));
        let text = found.render();
        assert!(!text.contains("plan:"), "{text}");
    }

    #[test]
    fn a_report_shows_the_first_groups_and_says_how_many_more_there_are() {
        let other = code(5, 9);
        let files = [
            ("a.rs", COPY),
            ("b.rs", COPY),
            ("c.rs", &other),
            ("d.rs", &other),
        ];
        let top = |count| report(&files, &["--top", count], None);
        let (one, all) = (top("1"), top("0"));
        let more = "\n1 more group(s); `--top 0` shows all of them\n";
        let text = one.render();
        assert!(
            text.ends_with(more) && !all.render().contains("more group(s)"),
            "{text}"
        );
        let rows = [one.groups, one.rows.len(), all.groups, all.rows.len()];
        assert_eq!(rows, [2, 1, 2, 2]);
    }

    #[test]
    fn a_long_group_is_cut_in_the_text_and_whole_in_the_json() {
        let names: Vec<String> = (0..10).map(|at| format!("f{at}.rs")).collect();
        let texts: Vec<String> = (0..10)
            .map(|at| COPY.replace("limit", &format!("most{at}")))
            .collect();
        let files: Vec<(&str, &str)> = names
            .iter()
            .map(String::as_str)
            .zip(texts.iter().map(String::as_str))
            .collect();
        let text = report(files.get(..8).unwrap(), &[], None).render();
        assert!(
            text.contains("  f7.rs:1-5\n") && !text.contains("more;"),
            "{text}"
        );
        let found = report(&files, &[], None);
        let first = found.rows.first().unwrap();
        let places: Vec<String> = first.places.iter().map(At::said).collect();
        let all: Vec<String> = names.iter().map(|name| format!("{name}:1-5")).collect();
        assert_eq!(places, all);
        let text = found.render();
        assert!(
            text.contains("  f7.rs:1-5\n  and 2 more; `--json` has each one\n"),
            "{text}"
        );
        assert!(!text.contains("f8.rs"), "{text}");
        let limit = first
            .parameters
            .first()
            .map(|parameter| (&parameter.value, &parameter.others));
        let others: Vec<String> = (1..8).map(|at| format!("most{at}")).collect();
        assert_eq!(
            limit,
            Some((&"most0".to_string(), &others)),
            "the plan is for eight places"
        );
    }

    #[test]
    fn the_text_shows_some_parameters_and_the_json_all_of_them() {
        let texts = [0, 1].map(|file| {
            let line =
                |at: usize| format!("same{at}(this{at}, that{at}, v{file}x{at}, more{at});\n");
            (0..9).map(line).collect::<String>() + "last(one, two, three);\n"
        });
        let found = report(&[("a.rs", &texts[0]), ("b.rs", &texts[1])], &[], None);
        let values = found
            .rows
            .first()
            .unwrap()
            .parameters
            .iter()
            .map(|parameter| &parameter.value);
        let all: Vec<String> = (0..9).map(|at| format!("v0x{at}")).collect();
        assert_eq!(values.collect::<Vec<_>>(), all.iter().collect::<Vec<_>>());
        let text = found.render();
        assert!(
            text.contains("v0x7 -> v1x7\n") && !text.contains("v0x8"),
            "{text}"
        );
    }

    #[test]
    fn a_block_of_a_group_has_its_place() {
        let (before, after) = (code(5, 6), code(6, 6));
        let first = format!("{before}{after}");
        let second = format!("{before}log.write(now(), 7);\n{after}");
        let found = report(&[("a.rs", &first), ("b.rs", &second)], &[], None);
        let first = found.rows.first().unwrap();
        assert_eq!(first.likeness, "edited");
        assert_eq!(
            serde_json::to_value(&first.blocks).unwrap(),
            serde_json::json!([{"place": 1, "first": null, "other": [7, 7]}])
        );
    }

    #[test]
    fn a_part_of_a_whole_has_two_digits() {
        for (part, whole, percent_of) in [
            (0, 0, 0.0),
            (1, 3, 33.33),
            (2, 3, 66.67),
            (3, 3, 100.0),
            (5, 0, 0.0),
        ] {
            assert!(
                (percent(part, whole) - percent_of).abs() < 1e-9,
                "{part} of {whole}"
            );
        }
    }

    fn at(file: &str, line: u32, end_line: u32) -> At {
        At {
            file: file.to_string(),
            line,
            end_line,
        }
    }

    #[test]
    fn what_is_like_some_code_says_which_lines_of_it() {
        let place = Alike {
            likeness: "renamed",
            shared_tokens: 46,
            at: at("b.rs", 7, 11),
            like: (1, 5),
        };
        let likes = Likes {
            chock: VERSION.to_string(),
            like: "a.rs:1-5".to_string(),
            places: vec![place],
        };
        assert_eq!(
            likes.render(),
            "chock copies: 1 place(s) like a.rs:1-5\n  b.rs:7-11  renamed, 46 token(s) the same as \
             lines 1-5\n"
        );
        assert_eq!(
            serde_json::to_value(&likes).unwrap(),
            serde_json::json!({
                "chock": VERSION, "like": "a.rs:1-5",
                "places": [{"likeness": "renamed", "shared_tokens": 46, "file": "b.rs", "line": 7,
                            "end_line": 11, "like": [1, 5]}],
            })
        );
    }

    #[test]
    fn two_places_say_what_they_do_not_have_in_common() {
        let value = |left: &str, right: &str, own| super::super::plan::Value {
            left: left.to_string(),
            right: right.to_string(),
            lines: (2, 9),
            own,
        };
        let mut found = Match {
            likeness: Some(super::super::Likeness::Edited),
            percent: 81,
            values: vec![value("limit", "most", false), value("a", "b", true)],
            blocks: vec![
                Block {
                    left: Some((3, 4)),
                    right: None,
                },
                Block {
                    left: None,
                    right: Some((8, 8)),
                },
            ],
        };
        let two = Two::of((at("a.rs", 1, 5), at("b.rs", 6, 11)), &found);
        assert_eq!(
            two.render(),
            "chock copies: edited, 81% of the tokens agree\n  a.rs:1-5\n  b.rs:6-11\n  plan: keep \
             the common part; 1 value becomes a parameter, and 2 blocks differ\n  value: limit \
             (line 2) | most (line 9)\n  value: a (line 2) | b (line 9) (each declares it)\n  \
             differs: lines 3-4 | nothing\n  differs: nothing | lines 8-8\n"
        );
        found.likeness = None;
        let two = Two::of((at("a.rs", 1, 5), at("b.rs", 6, 11)), &found);
        assert_eq!(
            two.render(),
            "chock copies: not alike, 81% of the tokens agree\n  a.rs:1-5\n  b.rs:6-11\n  plan: keep \
             both: they say different things\n"
        );
        assert_eq!(
            serde_json::to_value(&two).unwrap().get("likeness"),
            Some(&serde_json::Value::Null)
        );
    }
}
