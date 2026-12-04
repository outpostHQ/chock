//! Whether each concept lives in one directory, read from Outpost's tree-wide reference graph.

use crate::gates::outpost::Tested;
use crate::run::baseline::{Keys, Series};
use crate::run::report::Finding;
use crate::run::verdicts::OUTPOST;
use crate::run::{Ctx, Gate, Group, Kind, Measurement};

/// Counts definitions whose callers reach past the directory that owns them, and directories
/// that hold more than one concern.
pub const GATE: Gate = Gate::new(
    "boundaries",
    Group::OptIn,
    Kind::AnnotatedRatchet {
        measure,
        keys: Keys::Items,
        unit: "file(s) off one concern, tree-wide",
    },
    "a definition whose callers are spread past the directory that owns it, and a directory \
     holding more than one concern; needs `outpost`",
)
.reading(OUTPOST);

/// The two tree-wide totals, the sites behind a total past its record, and the modularity caveat.
fn measure(ctx: &Ctx) -> Result<Measurement, String> {
    let check = super::once(ctx)?;
    let series = super::judged(ctx, graded)?;
    let mut findings = caveat(check);
    findings.extend(check.sites_over(&series, &ctx.record(GATE.name)));
    Ok(Measurement::of(series, findings))
}

/// A note when modularity is under Outpost's floor, where the totals move as files are added.
fn caveat(check: &super::Check) -> Vec<Finding> {
    check
        .measure(FOREIGN)
        .ok()
        .filter(|held| held.below_modularity_floor)
        .and_then(|held| held.modularity)
        .map(|modularity| {
            Finding::at(
                "",
                &format!(
                    "Outpost's modularity for this tree is {modularity:.2}, under its 0.3 floor: \
                     these totals are one partition among several and move as files are added"
                ),
            )
            .item("modularity")
        })
        .into_iter()
        .collect()
}

/// How many of a directory's coupled files sit outside its largest group.
const FOREIGN: &str = "mixed_directory_foreign_files_production";

/// Groups spread across directories, counted rather than keyed by hub, since hubs re-partition
/// when a file moves.
const SCATTERED: &str = "scattered_groups_production";

/// The same totals over what Outpost cannot place, each a row of its own.
const UNPLACED: [&str; 2] = [
    "mixed_directory_foreign_files_unknown",
    "scattered_groups_unknown",
];

/// Tree-wide rows, not per directory, so a file moving between directories is not new debt. What
/// Outpost cannot place counts where the directory is not a test one, and has no row at zero.
fn graded(check: &super::Check, tested: Tested<'_>) -> Result<Series, String> {
    let mut series = not_placed(check, tested)?;
    for name in [FOREIGN, SCATTERED] {
        series.set(name, check.measure(name).and_then(tallied)?);
    }
    Ok(series)
}

fn not_placed(check: &super::Check, tested: Tested<'_>) -> Result<Series, String> {
    let mut series = Series::new();
    for name in UNPLACED {
        let unplaced = check.measure(name)?;
        let in_tests: u64 = (unplaced.findings.iter())
            .filter(|found| tested(&format!("{}/", found.file), 0))
            .map(|found| found.measured.unwrap_or(1))
            .sum();
        let ships = tallied(unplaced)?.saturating_sub(in_tests);
        if ships > 0 {
            series.set(name, ships);
        }
    }
    Ok(series)
}

/// Outpost's own total for the measure; a missing total is an error, never a zero.
fn tallied(measured: &super::Measure) -> Result<u64, String> {
    measured.measured.ok_or_else(|| {
        format!(
            "outpost reported `{}` as measured with no total, so nothing measured it",
            measured.measure
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec;

    fn checked(rows: &str) -> super::super::Check {
        let out = exec::Output::of(
            Some(0),
            &format!(r#"{{"contract":1,"measures":[{rows}]}}"#),
            "",
        );
        super::super::checked(&out).unwrap()
    }

    /// The two rows, each with what goes before its findings: a total, and any flags. Outpost
    /// places everything.
    fn rows(mixed: &str, scattered: &str) -> String {
        let placed = unplaced(&total(0), "", &total(0));
        format!(
            r#"{{"measure":"{FOREIGN}","verdict":"passed",{mixed}"findings":[]}},
               {{"measure":"{SCATTERED}","verdict":"passed",{scattered}"findings":[]}},{placed}"#
        )
    }

    /// The rows of what Outpost cannot place, each with its total, and the foreign findings.
    fn unplaced(foreign: &str, found: &str, scattered: &str) -> String {
        let [a, b] = UNPLACED;
        format!(
            r#"{{"measure":"{a}","verdict":"passed",{foreign}"findings":[{found}]}},
               {{"measure":"{b}","verdict":"passed",{scattered}"findings":[]}}"#
        )
    }

    fn under_tests(directory: &str, _: usize) -> bool {
        directory.starts_with("tests/")
    }

    fn total(measured: u64) -> String {
        format!(r#""measured":{measured},"#)
    }

    fn at(directory: &str, measured: u64) -> String {
        format!(r#"{{"file":"{directory}","measured":{measured}}}"#)
    }

    /// The rows are tree-wide, so a directory that re-clustered does not move them and names no
    /// row of its own; a tree with every concept in one place records both rows at zero.
    #[test]
    fn the_tree_records_the_count_of_files_outside_the_concern_of_their_directory() {
        for (foreign, scattered) in [(35, 0), (33, 0), (0, 0)] {
            let found = graded(
                &checked(&rows(&total(foreign), &total(scattered))),
                &under_tests,
            );
            let found = found.unwrap();
            let held = (
                found.get(FOREIGN),
                found.get(SCATTERED),
                found.get("src#mixed"),
            );
            assert_eq!(held, (Some(foreign), Some(scattered), None));
        }
    }

    #[test]
    fn groups_spread_across_directories_are_counted_rather_than_named() {
        let spread = format!(
            r#"{{"measure":"{FOREIGN}","verdict":"passed","measured":4,"findings":[]}},
               {{"measure":"{SCATTERED}","verdict":"passed","measured":2,"findings":[{},{}]}},{}"#,
            at("a/hub.rs", 7),
            at("b/hub.rs", 3),
            unplaced(&total(0), "", &total(0))
        );
        let found = graded(&checked(&spread), &under_tests).unwrap();
        assert_eq!(found.get(SCATTERED), Some(2));
        assert_eq!(found.get("a/hub.rs#mixed"), None);
    }

    /// The contract: what Outpost cannot place counts, unless its directory holds only tests.
    #[test]
    fn what_outpost_cannot_place_counts_outside_test_directories() {
        let judged = |foreign: &str, found: &str, scattered: &str| {
            let placed = format!(
                r#"{{"measure":"{FOREIGN}","verdict":"passed","measured":4,"findings":[]}},
                   {{"measure":"{SCATTERED}","verdict":"passed","measured":0,"findings":[]}},{}"#,
                unplaced(foreign, found, scattered)
            );
            graded(&checked(&placed), &under_tests)
        };
        let dirs = [at("src/win", 3), at("tests", 2), at("tests/common", 1)].join(",");
        let found = judged(&total(6), &dirs, &total(5)).unwrap();
        assert_eq!(
            crate::testdir::rows(&found),
            [
                (FOREIGN, 4),
                (UNPLACED[0], 3),
                (SCATTERED, 0),
                (UNPLACED[1], 5)
            ]
        );
        let only_tests = judged(&total(2), &at("tests", 2), &total(0)).unwrap();
        assert_eq!(only_tests.get(UNPLACED[0]), None);
        assert_eq!(only_tests.get(UNPLACED[1]), None);
        for (foreign, scattered) in [(String::new(), total(0)), (total(0), String::new())] {
            let why = judged(&foreign, "", &scattered).unwrap_err();
            assert!(why.contains("no total"), "{why}");
        }
    }

    /// A measure reported with no total, a side or a measure Outpost no longer reports, and a
    /// measure that could not run each stop the gate.
    #[test]
    fn a_measure_reported_with_no_total_stops_the_gate() {
        let placed_only = format!(
            r#"{{"measure":"{FOREIGN}","verdict":"passed","measured":4,"findings":[]}},
               {{"measure":"{SCATTERED}","verdict":"passed","measured":0,"findings":[]}}"#
        );
        let only_one =
            format!(r#"{{"measure":"{FOREIGN}","verdict":"passed","measured":0,"findings":[]}}"#);
        let refused = format!(
            r#"{{"measure":"{FOREIGN}","verdict":"cannot_run","cannot_run_reason":"no graph","findings":[]}},
               {{"measure":"{SCATTERED}","verdict":"passed","findings":[]}}"#
        );
        let cases: [(String, &[&str]); 5] = [
            (rows("", &total(0)), &["no total", FOREIGN]),
            (rows(&total(0), ""), &["no total", SCATTERED]),
            (placed_only, &[UNPLACED[0]]),
            (only_one, &[]),
            (refused, &[]),
        ];
        for (reported, said) in cases {
            let why = graded(&checked(&reported), &under_tests).unwrap_err();
            assert!(said.iter().all(|part| why.contains(part)), "{why}");
        }
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_tree_under_the_modularity_floor_is_measured_and_says_so() {
        let flagged = r#""below_modularity_floor":true,"modularity":0.1718,"measured":15,"#;
        let ctx = crate::testdir::Held::tree("boundaries-floor", &[("src/lib.rs", "")]);
        assert!(
            ctx.checked
                .set(Ok(checked(&rows(flagged, &total(1)))))
                .is_ok()
        );
        let measured = measure(&ctx).unwrap();
        assert_eq!(
            (measured.series.get(FOREIGN), measured.series.get(SCATTERED)),
            (Some(15), Some(1))
        );
        let said: Vec<(Option<&str>, bool)> = measured
            .findings
            .iter()
            .map(|note| (note.item.as_deref(), note.message.contains("0.17")))
            .collect();
        assert_eq!(said, [(Some("modularity"), true)]);
        assert_eq!(caveat(&checked(&rows(&total(15), &total(1)))), Vec::new());
    }
}
