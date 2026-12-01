//! Production code longer than the tree's density explains, measured by Outpost with comments and
//! strings discarded.

use crate::gates::outpost::{Tested, UNKNOWN};
use crate::run::baseline::{Keys, Series};
use crate::run::{Ctx, Gate, Group, Kind};

/// Counts production code that is longer than the density of this tree explains.
pub const GATE: Gate = Gate {
    name: "padding",
    about: "production code longer than this tree's own density explains; needs `outpost`",
    group: Group::OptIn,
    builds: false,
    reads: Some(crate::run::verdicts::OUTPOST),
    kind: Kind::Ratchet {
        measure,
        keys: Keys::Items,
        unit: "line(s) over",
    },
};

const MEASURE: &str = "excess_lines_production";

const LINES: &str = "excess_lines";

fn measure(ctx: &Ctx) -> Result<Series, String> {
    super::judged(ctx, over_the_bar)
}

/// Every entity over the bar that ships, as Outpost or chock places it, provided two runs can be
/// compared against that bar.
fn over_the_bar(check: &super::Check, tested: Tested<'_>) -> Result<Series, String> {
    comparable(Scale::of(check.measure(MEASURE)?), check.bar.as_ref())?;
    let counted = check.shipped(LINES, &[UNKNOWN], &|found| !found.in_tests(tested))?;
    Ok(super::series(&counted))
}

/// The scale a measure reads its values on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scale {
    /// Against a bar taken from the tree, which can move.
    Relative,
    /// On a fixed scale.
    Absolute,
}

impl Scale {
    fn of(measure: &super::Measure) -> Self {
        if measure.relative {
            Self::Relative
        } else {
            Self::Absolute
        }
    }
}

/// Whether two runs of this measure can be compared. An unpinned bar is this tree's median
/// density, so an entity nobody edited crosses it when anything else moves.
fn comparable(scale: Scale, bar: Option<&super::Bar>) -> Result<(), String> {
    if scale == Scale::Absolute {
        return Ok(());
    }
    match bar {
        None => Err(
            "outpost reports no density bar, so what this was measured against cannot be \
                     read; a newer outpost carries one"
                .to_string(),
        ),
        Some(bar) if !bar.pinned => Err(format!(
            "this tree's own median density of {:.2} over {} entities is the bar, so it moves \
             whenever the tree does and no two runs compare: pin it with `outpost check --pin-bar`",
            bar.tree_median, bar.population
        )),
        Some(_) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checked_from(json: &str) -> crate::gates::outpost::Check {
        crate::gates::outpost::checked(&crate::exec::Output::of(Some(0), json, "")).unwrap()
    }

    fn nothing_tested(_: &str, _: usize) -> bool {
        false
    }

    /// These sides with nothing found, each with its verdict.
    fn sides(verdicts: &[(&str, &str)]) -> crate::gates::outpost::Check {
        let mut rows = Vec::new();
        for (side, verdict) in verdicts {
            rows.push(format!(
                r#"{{"measure": "excess_lines_{side}", "verdict": "{verdict}", "findings": [],
                    "cannot_run_reason": "the grammar could not open the tree"}}"#
            ));
        }
        let rows = rows.join(", ");
        checked_from(&format!(r#"{{"contract": 1, "measures": [{rows}]}}"#))
    }

    /// Whether a test bar stays put or moves with the tree.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Anchor {
        /// A pinned bar.
        Pinned,
        /// The tree's own median.
        Median,
    }

    fn bar(tree_median: f64, anchor: Anchor) -> crate::gates::outpost::Bar {
        crate::gates::outpost::Bar {
            tree_median,
            population: 724,
            pinned: anchor == Anchor::Pinned,
        }
    }

    #[test]
    fn a_measure_judged_against_an_unpinned_tree_median_cannot_be_ratcheted() {
        let why = comparable(Scale::Relative, Some(&bar(7.57, Anchor::Median))).unwrap_err();
        assert!(why.contains("outpost check --pin-bar"), "{why}");
        assert!(why.contains("7.57"), "{why}");
        assert!(why.contains("724"), "{why}");
    }

    #[test]
    fn a_pinned_bar_is_the_same_yardstick_twice_and_compares() {
        assert_eq!(
            comparable(Scale::Relative, Some(&bar(7.57, Anchor::Pinned))),
            Ok(())
        );
    }

    #[test]
    fn an_outpost_that_reports_no_bar_at_all_stops_the_gate() {
        let why = comparable(Scale::Relative, None).unwrap_err();
        assert!(why.contains("no density bar"), "{why}");
    }

    #[test]
    fn a_measure_that_is_not_relative_needs_no_bar_to_be_comparable() {
        assert_eq!(comparable(Scale::Absolute, None), Ok(()));
    }

    #[test]
    fn an_entity_over_the_trees_density_is_keyed_by_its_name_and_valued_by_its_excess() {
        let check = checked_from(
            r#"{"contract": 1, "measures": [
              {"measure": "excess_lines_production", "verdict": "passed", "findings": [
                {"file": "src/hooks.rs", "line": 28, "item": "hook_bodies", "measured": 7},
                {"file": "src/gates/profile.rs", "line": 105, "item": "free_wins", "measured": 1}]},
              {"measure": "excess_lines_unknown", "verdict": "passed", "findings": []}]}"#,
        );
        let series = over_the_bar(&check, &nothing_tested).unwrap();
        assert_eq!(series.get("src/hooks.rs#hook_bodies"), Some(7));
        assert_eq!(series.get("src/gates/profile.rs#free_wins"), Some(1));
    }

    #[test]
    fn a_relative_measure_reaches_its_series_only_where_the_bar_is_pinned() {
        let over = |pinned: bool| {
            let check = format!(
                r#"{{"contract": 1,
                  "bar": {{"density": 7.5, "tree_median": 7.5, "population": 725, "pinned": {pinned}}},
                  "measures": [
                  {{"measure": "excess_lines_production", "verdict": "passed", "relative": true,
                   "findings": [{{"file": "src/a.rs", "item": "f", "measured": 4}}]}},
                  {{"measure": "excess_lines_unknown", "verdict": "passed", "findings": []}}]}}"#
            );
            over_the_bar(&checked_from(&check), &nothing_tested)
        };
        let why = over(false).unwrap_err();
        assert!(why.contains("outpost check --pin-bar"), "{why}");
        assert_eq!(over(true).unwrap().get("src/a.rs#f"), Some(4));
    }

    /// The contract: an entity Outpost cannot place counts, unless chock knows it as test code.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn an_entity_outpost_cannot_place_counts_unless_it_is_test_code() {
        let source = "fn opened() {}\n#[cfg(test)]\nmod t {\n    fn checked() {}\n}\n";
        let files = [("Cargo.toml", ""), ("src/lib.rs", source)];
        let ctx = crate::testdir::Held::tree("padding-unplaced", &files);
        let check = checked_from(
            r#"{"contract": 1, "measures": [
              {"measure": "excess_lines_production", "verdict": "passed", "findings": [
                {"file": "src/lib.rs", "line": 4, "item": "shipped", "measured": 2}]},
              {"measure": "excess_lines_unknown", "verdict": "passed", "findings": [
                {"file": "src/lib.rs", "line": 1, "item": "opened", "measured": 7},
                {"file": "src/lib.rs", "line": 4, "item": "checked", "measured": 8},
                {"file": "py/app.py", "item": "read", "measured": 3}]}]}"#,
        );
        assert!(ctx.checked.set(Ok(check)).is_ok());
        let expected = [
            ("py/app.py#read", 3),
            ("src/lib.rs#opened", 7),
            ("src/lib.rs#shipped", 2),
        ];
        assert_eq!(crate::testdir::rows(&measure(&ctx).unwrap()), expected);
    }

    #[test]
    fn a_tree_at_its_own_density_records_nothing() {
        let check = sides(&[("production", "passed"), ("unknown", "passed")]);
        assert_eq!(over_the_bar(&check, &nothing_tested), Ok(Series::new()));
    }

    #[test]
    fn a_side_outpost_stopped_reporting_is_a_gate_that_could_not_run() {
        let stops = |held: &[(&str, &str)]| over_the_bar(&sides(held), &nothing_tested);
        let why = |side: &str| {
            Err(format!(
                "outpost no longer reports `excess_lines_{side}`, so nothing measured it"
            ))
        };
        assert_eq!(stops(&[]), why("production"));
        assert_eq!(stops(&[("production", "passed")]), why("unknown"));
    }

    #[test]
    fn a_side_that_could_not_run_refuses_rather_than_reading_as_clean() {
        for (shipped, unplaced) in [("cannot_run", "passed"), ("passed", "cannot_run")] {
            let check = sides(&[("production", shipped), ("unknown", unplaced)]);
            let why = over_the_bar(&check, &nothing_tested).unwrap_err();
            assert!(why.contains("could not open"), "{why}");
        }
    }
}
