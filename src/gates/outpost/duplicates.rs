//! Copied code that ships, as Outpost finds it: by shape rather than syntax, in any language. The
//! `duplication` gate is the Rust-only syntax-tree check.

use crate::gates::outpost::{Tested, UNKNOWN};
use crate::run::baseline::Keys;
use crate::run::report::{Detail, Place};
use crate::run::{Ctx, Details, Gate, Group, Kind, Measurement};

/// Counts shipped code that repeats elsewhere in the tree.
pub const GATE: Gate = Gate {
    name: "duplicates",
    about: "shipped code duplicated elsewhere in the tree, by shape rather than by syntax; needs \
            `outpost`",
    group: Group::OptIn,
    builds: false,
    reads: Some(crate::run::verdicts::OUTPOST),
    kind: Kind::AnnotatedRatchet {
        measure,
        keys: Keys::Items,
        unit: "duplicated line(s)",
    },
};

/// Counted in lines rather than copies, since lines are what folding a duplicate recovers.
const LINES: &str = "duplicate_lines";

/// Where Outpost names the other copies of each group.
const GROUPS: &str = "duplicate_groups";

/// The sides that can hold copies that ship beside the production one. A group with a copy in a
/// test is `mixed`, however many of its copies ship.
const SIDES: [&str; 2] = ["mixed", UNKNOWN];

fn measure(ctx: &Ctx) -> Result<Measurement, String> {
    super::judged(ctx, measured)
}

/// The lines of each copy, and where its other copies are. A group that Outpost does not call
/// production counts unless the places of its copies show that at most one of them ships.
fn measured(check: &super::Check, tested: Tested<'_>) -> Result<Measurement, String> {
    let groups = check.shipped(GROUPS, &SIDES, &|_| true);
    let mut groups = groups.unwrap_or_default();
    let in_tests = |found: &super::Finding| {
        let same =
            |group: &&&super::Finding| group.key() == found.key() && group.line == found.line;
        groups
            .iter()
            .find(same)
            .is_some_and(|group| Copies::of(group).shipped(group, tested) < 2)
    };
    let counted = check.shipped(LINES, &SIDES, &|found| !in_tests(found))?;
    let series = super::series(&counted);
    groups.retain(|group| series.get(&group.key()).is_some());
    let mut measured = Measurement::of(series, Vec::new());
    measured.details = details(&groups);
    Ok(measured)
}

/// The copies of a group beside the one it is reported at, read from a message such as "`walked`
/// is repeated in 3 places, also src/a.rs:4, src/b.rs:9; fold the copies into one".
#[derive(Debug, Default)]
struct Copies {
    /// The copies whose places the message lists.
    listed: Vec<Place>,
    /// How many more the message counts. Where it says no number, one more than it lists.
    unlisted: usize,
}

impl Copies {
    fn of(group: &super::Finding) -> Self {
        let said = group.message.as_deref().unwrap_or_default();
        let place = |place: &str| {
            let (file, line) = place.rsplit_once(':')?;
            Some(Place::at("copy", file, line.parse().ok()?))
        };
        let listed: Vec<Place> = said
            .split_once(", also ")
            .and_then(|(_, rest)| rest.rsplit_once(';'))
            .map_or_default(|(places, _)| places.split(", ").filter_map(place).collect());
        let all = said
            .split_once(" is repeated in ")
            .and_then(|(_, rest)| rest.split_once(" places"))
            .and_then(|(count, _)| count.parse::<usize>().ok());
        let here = listed.len() + 1;
        let unlisted = all.map_or(1, |all| all.saturating_sub(here));
        Self { listed, unlisted }
    }

    /// How many copies of the group may ship. One with no place given is not shown to be a test.
    fn shipped(&self, group: &super::Finding, tested: Tested<'_>) -> usize {
        let ships = |place: &&Place| {
            let line = usize::try_from(place.line).unwrap_or(usize::MAX);
            !tested(&place.file, line)
        };
        let here = usize::from(!group.in_tests(tested));
        here + self.listed.iter().filter(ships).count() + self.unlisted
    }
}

/// Where each group's other copies are, under the key its lines are counted by.
fn details(groups: &[&super::Finding]) -> Details {
    let mut details = Details::new();
    for group in groups {
        let detail = Detail {
            line: group.line,
            places: Copies::of(group).listed,
            fix: None,
        };
        details.entry(group.key()).or_insert(detail);
    }
    details
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::baseline::Series;

    fn checked_from(json: &str) -> crate::gates::outpost::Check {
        crate::gates::outpost::checked(&crate::exec::Output::of(Some(0), json, "")).unwrap()
    }

    /// A check with these findings on each side of each measure, as Outpost writes them: every side
    /// is there, and one with nothing to report is empty.
    fn sides(found: &[(&str, &str)]) -> crate::gates::outpost::Check {
        let row = |measure: &str| {
            let on = found.iter().filter(|(side, _)| *side == measure);
            let findings: Vec<&str> = on.map(|(_, finding)| *finding).collect();
            format!(
                r#"{{"measure": "{measure}", "verdict": "passed", "findings": [{}]}}"#,
                findings.join(", ")
            )
        };
        let rows: Vec<String> = ["duplicate_groups", "duplicate_lines"]
            .iter()
            .flat_map(|of| {
                ["production", "test", "mixed", "unknown"].map(|on| format!("{of}_{on}"))
            })
            .map(|measure| row(&measure))
            .collect();
        checked_from(&format!(
            r#"{{"contract": 1, "measures": [{}]}}"#,
            rows.join(", ")
        ))
    }

    /// Code under `tests/`, and lines past 50 of any file, are test code.
    fn tested(file: &str, line: usize) -> bool {
        file.starts_with("tests/") || line > 50
    }

    /// A group of copies of `walked` at src/a.rs:4, whose message goes on as `rest` after its name.
    fn copies(side: &str, rest: &str) -> Vec<String> {
        let lines = r#"{"file": "src/a.rs", "line": 4, "item": "walked", "measured": 5}"#;
        let group = format!(
            r#"{{"file": "src/a.rs", "line": 4, "item": "walked", "measured": 1,
                "message": "`walked` {rest}"}}"#
        );
        let on = [
            (format!("duplicate_lines_{side}"), lines.to_string()),
            (format!("duplicate_groups_{side}"), group),
        ];
        let found: Vec<(&str, &str)> = on.iter().map(|(m, f)| (m.as_str(), f.as_str())).collect();
        let check = sides(&found);
        let read = measured(&check, &tested).unwrap().series;
        let keys = read.0.iter().map(|(key, held)| format!("{key}={held}"));
        keys.collect()
    }

    const COUNTED: [&str; 1] = ["src/a.rs#walked=5"];

    #[test]
    fn a_duplicated_definition_is_keyed_by_its_name_and_valued_by_its_lines() {
        let walked =
            r#"{"file": "src/gates/prodlines.rs", "line": 280, "item": "walked", "measured": 5}"#;
        let metadata =
            r#"{"file": "src/project.rs", "line": 38, "item": "metadata", "measured": 3}"#;
        let check = sides(&[
            ("duplicate_lines_production", walked),
            ("duplicate_lines_production", metadata),
            (
                "duplicate_lines_test",
                r#"{"file": "src/t.rs", "line": 1, "item": "fixture", "measured": 9}"#,
            ),
        ]);
        let series = measured(&check, &tested).unwrap().series;
        assert_eq!(series.get("src/gates/prodlines.rs#walked"), Some(5));
        assert_eq!(series.get("src/project.rs#metadata"), Some(3));
        assert_eq!(series.get("src/t.rs#fixture"), None);
    }

    /// The contract: code Outpost cannot place never reads as clean. It counts where chock does not
    /// know its copies to be test code: one not listed, not readable or in other words may ship.
    #[test]
    fn copies_outpost_cannot_place_count_unless_at_most_one_of_them_ships() {
        for side in ["mixed", "unknown"] {
            for rest in [
                "is repeated in 2 places, also src/b.rs:9; fold the copies into one",
                "is repeated in 3 places, also src/b.rs:9, tests/t.rs:3; fold the copies into one",
                "is repeated in 5 places, also tests/t.rs:3, tests/u.rs:3; fold them into one",
                "is repeated in 2 places, also src/b.rs; fold the copies into one",
                "appears again, also tests/t.rs:3; fold the copies into one",
                "appears again",
            ] {
                assert_eq!(copies(side, rest), COUNTED, "{side}: {rest}");
            }
            for rest in [
                "is repeated in 2 places, also tests/t.rs:3; fold the copies into one",
                "is repeated in 3 places, also tests/t.rs:3, src/b.rs:51; fold them into one",
            ] {
                assert_eq!(copies(side, rest), [""; 0], "{side}: {rest}");
            }
        }
    }

    /// Outpost says which of these ship, and chock does not say otherwise.
    #[test]
    fn a_production_group_counts_wherever_its_copies_are() {
        let rest = "is repeated in 2 places, also tests/t.rs:3; fold the copies into one";
        assert_eq!(copies("production", rest), COUNTED);
    }

    #[test]
    fn a_group_whose_own_place_is_test_code_needs_two_more_that_ship() {
        let found = |message: &str| {
            let lines = r#"{"file": "tests/t.rs", "line": 4, "item": "w", "measured": 5}"#;
            let group = format!(
                r#"{{"file": "tests/t.rs", "line": 4, "item": "w", "message": "`w` is repeated in {message}; fold"}}"#
            );
            let check = sides(&[
                ("duplicate_lines_unknown", lines),
                ("duplicate_groups_unknown", &group),
            ]);
            measured(&check, &tested)
                .unwrap()
                .series
                .get("tests/t.rs#w")
        };
        assert_eq!(found("2 places, also src/a.rs:1"), None);
        assert_eq!(found("3 places, also src/a.rs:1, src/b.rs:1"), Some(5));
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn the_gate_reads_which_copies_are_test_code_in_the_tree() {
        let source = "fn w() {}\n#[cfg(test)]\nmod t {\n    fn w() {}\n}\nfn v() {}\n";
        for (other, held) in [(4, None), (6, Some(5))] {
            let files = [("Cargo.toml", ""), ("src/lib.rs", source)];
            let ctx = crate::testdir::Held::tree("duplicates-tree", &files);
            let found = format!(
                r#"{{"file": "src/lib.rs", "line": 1, "item": "w", "measured": 5,
                    "message": "`w` is repeated in 2 places, also src/lib.rs:{other}; fold"}}"#
            );
            let on = ["duplicate_lines_mixed", "duplicate_groups_mixed"];
            let check = sides(&on.map(|side| (side, found.as_str())));
            assert!(ctx.checked.set(Ok(check)).is_ok());
            assert_eq!(measure(&ctx).unwrap().series.get("src/lib.rs#w"), held);
        }
    }

    /// Two groups can have one key: each is judged by its own line.
    #[test]
    fn a_finding_is_judged_by_the_group_at_its_own_line() {
        let line = |line: u32, measured: u32| {
            format!(
                r#"{{"file": "src/a.rs", "line": {line}, "item": "new", "measured": {measured}}}"#
            )
        };
        let group = |line: u32, other: &str| {
            format!(
                r#"{{"file": "src/a.rs", "line": {line}, "item": "new",
                    "message": "`new` is repeated in 2 places, also {other}; fold"}}"#
            )
        };
        let check = sides(&[
            ("duplicate_lines_mixed", &line(1, 9)),
            ("duplicate_lines_mixed", &line(20, 4)),
            ("duplicate_groups_mixed", &group(1, "tests/t.rs:3")),
            ("duplicate_groups_mixed", &group(20, "src/b.rs:3")),
        ]);
        let series = measured(&check, &tested).unwrap().series;
        assert_eq!(series.get("src/a.rs#new"), Some(4));
    }

    #[test]
    fn a_tree_with_nothing_duplicated_records_nothing() {
        assert_eq!(
            measured(&sides(&[]), &tested).unwrap().series,
            Series::new()
        );
    }

    #[test]
    fn a_side_outpost_does_not_answer_for_is_a_gate_that_could_not_run() {
        let row = |measure: &str, verdict: &str| {
            format!(
                r#"{{"measure": "{measure}", "verdict": "{verdict}",
                    "cannot_run_reason": "no files were indexed", "findings": []}}"#
            )
        };
        let all = ["production", "mixed", "unknown"].map(|on| format!("duplicate_lines_{on}"));
        for (gone, name) in all.iter().enumerate() {
            let with = |verdict: &str| {
                let rows: Vec<String> = all
                    .iter()
                    .enumerate()
                    .filter(|(at, _)| *at != gone || verdict != "gone")
                    .map(|(at, name)| row(name, if at == gone { verdict } else { "passed" }))
                    .collect();
                let check = checked_from(&format!(
                    r#"{{"contract": 1, "measures": [{}]}}"#,
                    rows.join(", ")
                ));
                measured(&check, &tested).map(|read| read.series)
            };
            let stopped = with("cannot_run").unwrap_err();
            assert!(
                stopped.contains("no files were indexed"),
                "{name}: {stopped}"
            );
            let missing = with("gone").unwrap_err();
            assert!(
                missing.starts_with("outpost no longer reports"),
                "{name}: {missing}"
            );
            assert_eq!(with("passed"), Ok(Series::new()));
        }
    }

    /// Each group names its other copies at the key its lines are counted by.
    #[test]
    fn a_duplicate_names_where_its_other_copies_are() {
        let lines = |file: &str, line: u32, item: &str| {
            format!(r#"{{"file": "{file}", "line": {line}, "item": "{item}", "measured": 5}}"#)
        };
        let group = |file: &str, line: u32, item: &str, message: &str| {
            format!(
                r#"{{"file": "{file}", "line": {line}, "item": "{item}", "message": "{message}"}}"#
            )
        };
        let check = sides(&[
            (
                "duplicate_lines_production",
                &lines("src/a.rs", 4, "walked"),
            ),
            ("duplicate_lines_mixed", &lines("src/d.rs", 2, "bad")),
            (
                "duplicate_groups_production",
                &group("src/f.rs", 1, "plain", "no list here"),
            ),
            (
                "duplicate_groups_production",
                &group(
                    "src/a.rs",
                    4,
                    "walked",
                    "`walked` is repeated in 3 places, also src/b.rs:9, src/c.rs:12; fold the copies into one",
                ),
            ),
            (
                "duplicate_groups_mixed",
                &group(
                    "src/d.rs",
                    2,
                    "bad",
                    "`bad` is repeated in 2 places, also src/e.rs; fold the copies into one",
                ),
            ),
        ]);
        let places = |group: Vec<(&str, u32)>| -> Vec<Place> {
            let place = |(file, line): (&str, u32)| Place::at("copy", file, line);
            group.into_iter().map(place).collect()
        };
        let detail = |line: u32, at: Vec<(&str, u32)>| Detail {
            line: Some(line),
            places: places(at),
            fix: None,
        };
        let expected = Details::from([
            (
                "src/a.rs#walked".to_string(),
                detail(4, vec![("src/b.rs", 9), ("src/c.rs", 12)]),
            ),
            ("src/d.rs#bad".to_string(), detail(2, Vec::new())),
        ]);
        assert_eq!(measured(&check, &tested).unwrap().details, expected);
    }

    /// An Outpost that does not name the copies still counts their lines, on every side.
    #[test]
    fn a_duplicate_with_no_groups_still_counts_its_lines() {
        let check = checked_from(
            r#"{"contract": 1, "measures": [
              {"measure": "duplicate_lines_production", "verdict": "passed", "findings": []},
              {"measure": "duplicate_lines_mixed", "verdict": "passed", "findings": []},
              {"measure": "duplicate_lines_unknown", "verdict": "passed", "findings": [
                {"file": "tests/a.rs", "line": 4, "item": "walked", "measured": 5}]}]}"#,
        );
        let measured = measured(&check, &tested).unwrap();
        assert_eq!(measured.details, Details::new());
        assert_eq!(measured.series.get("tests/a.rs#walked"), Some(5));
    }
}
