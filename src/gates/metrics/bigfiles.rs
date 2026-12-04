//! The file-size ratchet: a Rust file over the budget may shrink but never grow, and no other file
//! may cross it.

use crate::gates::metrics::splits;
use crate::run::baseline::Keys;
use crate::run::verdicts::Reads;
use crate::run::{Ctx, Gate, Group, Kind, Measurement};

/// Production lines a file may hold before it is listed and held to its own count.
pub const BUDGET: usize = 1000;

/// The `bigfiles` gate: no Rust file grows past its size budget.
pub const GATE: Gate = Gate::new(
    "bigfiles",
    Group::Quality,
    Kind::AnnotatedRatchet {
        measure,
        keys: Keys::Items,
        unit: "production lines",
    },
    "a Rust file over 1000 production lines grew, or a new one crossed the budget",
)
.reading(Reads::tree("bigfiles-v1"));

fn measure(ctx: &Ctx) -> Result<Measurement, String> {
    read(ctx, BUDGET)
}

/// The files over the budget, each with its count and the parts that could leave it; a file under
/// it is left out so it may grow.
fn read(ctx: &Ctx, budget: usize) -> Result<Measurement, String> {
    splits::measured(ctx, &|lines| lines > budget, &|file, _| Some(file.lines))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gates::testing::{Files, Rows};
    use crate::run::Group;
    use crate::run::baseline::{Keys, Series};
    use crate::testdir::Held;

    fn over_budget(ctx: &Ctx, budget: usize) -> Result<Series, String> {
        read(ctx, budget).map(|read| read.series)
    }

    /// A file under or at the budget is absent; one over it is recorded with its production count,
    /// not its length, keyed by its path from the root. A file gated test-only is not measured.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_file_over_the_budget_is_recorded_with_its_own_count() {
        // Three production lines: two `fn` lines and the empty line a trailing newline leaves.
        let two = [("src/lib.rs", "fn a() {}\nfn b() {}\n")];
        let tested = "fn a() {}\n#[cfg(test)]\nmod tests {\nfn t() {}\nfn u() {}\nfn v() {}\n}\n";
        let gated = [
            ("src/lib.rs", "#[cfg(test)]\nmod fixtures;\n"),
            ("src/fixtures.rs", "fn f() {}\nfn g() {}\nfn h() {}\n"),
        ];
        let cases: [(Files<'_>, usize, Rows<'_>); 6] = [
            (&two, 5, &[]),
            (&two, 3, &[]),
            (&two, 2, &[("src/lib.rs", 3)]),
            (
                &[("src/deep/inner.rs", "fn a() {}\nfn b() {}\n")],
                1,
                &[("src/deep/inner.rs", 3)],
            ),
            (&[("src/lib.rs", tested)], 1, &[("src/lib.rs", 2)]),
            (&gated, 0, &[("src/lib.rs", 1)]),
        ];
        for (files, budget, want) in cases {
            let root = Held::tree("bigfiles", files);
            let series = over_budget(&root, budget).unwrap();
            assert_eq!(series, Series::of(want), "{files:?} over {budget}");
        }
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_file_the_parser_rejects_stops_the_gate_rather_than_scoring_it_zero() {
        let root = Held::tree("bigfiles-unparsable", &crate::testdir::UNPARSABLE);
        let err = over_budget(&root, 0).unwrap_err();
        assert!(err.starts_with("src/lib.rs: line 1:"), "{err}");
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn the_budget_the_gate_runs_with_is_a_thousand_production_lines() {
        // Blank lines count and parse at no cost: a thousand lines of code took minutes under Miri.
        let over = format!("fn f() {{}}\n{}", "\n".repeat(999));
        let under = format!("fn g() {{}}\n{}", "\n".repeat(998));
        let root = Held::tree(
            "bigfiles-budget",
            &[
                ("src/big.rs", over.as_str()),
                ("src/small.rs", under.as_str()),
            ],
        );
        let series = measure(&root).unwrap().series;
        assert_eq!(series.get("src/big.rs"), Some(1001));
        assert_eq!(series.get("src/small.rs"), None);
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_file_over_the_budget_names_the_part_that_could_leave_it() {
        // As in the budget test above: blank lines count the same and parse at no cost under Miri.
        let body = format!("    let _ = 0;\n{}", "\n".repeat(149));
        let src = format!(
            "pub fn entry() {{\n    a();\n    other();\n}}\nfn a() {{\n    a1();\n}}\n\
             fn a1() {{\n{body}}}\nfn other() {{\n{body}}}\n"
        );
        let root = Held::tree("bigfiles-part", &[("src/big.rs", src.as_str())]);
        let mut read = read(&root, 100).unwrap();
        let told = read.details.remove("src/big.rs").unwrap();
        assert_eq!(
            told.fix.as_deref(),
            Some("move `a` with the items only it uses (2 items, 155 lines) to `src/big/a.rs`")
        );
    }

    #[test]
    fn the_gate_is_a_ratchet_over_items_counted_in_production_lines() {
        assert_eq!(GATE.name, "bigfiles");
        assert_eq!(crate::run::rerun(GATE.name), "chock run bigfiles");
        assert_eq!(GATE.group, Group::Quality);
        assert_eq!(
            GATE.kind.ratcheted(),
            Some((Keys::Items, "production lines"))
        );
    }
}
