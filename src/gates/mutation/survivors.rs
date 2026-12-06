//! Reads mutest's totals and splits its surviving mutants into those that point at a missing test
//! and quiet ones that often no test could kill.

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::run::baseline::Series;
use crate::run::report::Finding;

/// What an undetected mutation says about the suite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    /// It changed a decision and no test noticed, so there is a test to write.
    Telling,
    /// It removed or defaulted a value nothing observes; often the mutant behaves identically.
    Quiet,
}

/// Operators that change which way the code branches, so a survivor marks an untested boundary,
/// loop or match arm.
const TELLING: [&str; 11] = [
    "relational_op_eq_swap",
    "relational_op_invert",
    "eq_op_invert",
    "continue_break_swap",
    "range_limit_swap",
    "match_arm_delete",
    "match_guard_value",
    "logical_op_and_or_swap",
    "bool_expr_negate",
    "math_op_add_mul_swap",
    "unary_op_delete",
];

/// What a survivor of this mutation operator says about the suite.
#[must_use]
pub fn signal_of(operator: &str) -> Signal {
    if TELLING.contains(&operator) {
        Signal::Telling
    } else {
        Signal::Quiet
    }
}

/// One mutation the suite let through.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Survivor {
    /// The mutation operator, such as `eq_op_invert`.
    pub operator: String,
    /// The file the mutation changed, from the workspace root.
    pub file: String,
    /// The line of the change, counted from 1.
    pub line: u32,
    /// What the mutation did, in mutest's words.
    pub what: String,
}

#[cfg(test)]
impl Survivor {
    /// A survivor of `operator` at `line` of src/a.rs, which `what` describes.
    pub(super) fn in_a(operator: &str, line: u32, what: &str) -> Self {
        let (operator, what) = (operator.to_string(), what.to_string());
        let file = "src/a.rs".to_string();
        Self {
            operator,
            file,
            line,
            what,
        }
    }
}

/// A span of a file from the workspace root: its first place and the place just past it, each a
/// line and a column in characters, counted from 1.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Span {
    /// The file, from the workspace root.
    pub path: String,
    /// The line and column of the first character.
    pub begin: (u32, u32),
    /// The line and column just past the last character.
    pub end: (u32, u32),
}

impl Survivor {
    /// What this survivor says about the suite, from its operator.
    #[must_use]
    pub fn signal(&self) -> Signal {
        signal_of(&self.operator)
    }

    /// The baseline key: file and operator, not line, since a line moves with every edit above it.
    #[must_use]
    pub fn key(&self) -> String {
        format!("{}#{}", self.file, self.operator)
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct Totals {
    pub undetected: u64,
    pub timed_out: u64,
    pub total: u64,
}

impl Totals {
    pub(super) fn add(self, next: Self) -> Option<Self> {
        Some(Self {
            undetected: self.undetected.checked_add(next.undetected)?,
            timed_out: self.timed_out.checked_add(next.timed_out)?,
            total: self.total.checked_add(next.total)?,
        })
    }
}

/// Telling survivors, counted per file and operator. Quiet ones get no key, so a new one never
/// fails a build.
#[must_use]
pub fn telling(survivors: &[Survivor]) -> BTreeMap<String, u64> {
    let mut counted = BTreeMap::new();
    for survivor in survivors.iter().filter(|s| s.signal() == Signal::Telling) {
        let count = counted.entry(survivor.key()).or_insert(0);
        *count = u64::saturating_add(*count, 1);
    }
    counted
}

/// Each telling survivor, where it is: a finding under a key that rose past its record, and a lead
/// under one the record holds, so a passing run still names the survivors left.
#[must_use]
pub fn sites(survivors: &[Survivor], was: &Series) -> Vec<Finding> {
    let now = telling(survivors);
    let over =
        |key: &String| (now.get(key)).is_some_and(|count| *count > was.get(key).unwrap_or(0));
    let named = survivors
        .iter()
        .filter(|survivor| now.contains_key(&survivor.key()));
    named
        .map(|survivor| {
            let said = format!("no test caught: {} ({})", survivor.what, survivor.operator);
            let found = Finding::at(&survivor.file, &said).line(survivor.line);
            if over(&survivor.key()) {
                found
            } else {
                found.candidate()
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn survivor(operator: &str, line: u32) -> Survivor {
        Survivor::in_a(operator, line, "does a thing")
    }

    #[test]
    fn a_boundary_operator_is_worth_chasing_and_a_deleted_call_is_not() {
        assert_eq!(signal_of("relational_op_eq_swap"), Signal::Telling);
        assert_eq!(signal_of("continue_break_swap"), Signal::Telling);
        assert_eq!(signal_of("call_delete"), Signal::Quiet);
        assert_eq!(signal_of("call_value_default_shadow"), Signal::Quiet);
    }

    #[test]
    fn an_operator_nobody_has_classified_is_quiet_rather_than_a_failure() {
        assert_eq!(signal_of("some_operator_added_next_year"), Signal::Quiet);
    }

    #[test]
    fn a_survivor_is_keyed_by_file_and_operator_so_an_edit_above_it_is_not_new_debt() {
        let survivor = Survivor {
            operator: "eq_op_invert".to_string(),
            file: "src/a.rs".to_string(),
            line: 42,
            what: String::new(),
        };
        assert_eq!(survivor.key(), "src/a.rs#eq_op_invert");
    }

    #[test]
    fn telling_survivors_are_counted_per_file_and_operator() {
        let found = [
            survivor("continue_break_swap", 1),
            survivor("continue_break_swap", 9),
            survivor("eq_op_invert", 3),
        ];
        let counted = telling(&found);
        assert_eq!(counted.get("src/a.rs#continue_break_swap"), Some(&2));
        assert_eq!(counted.get("src/a.rs#eq_op_invert"), Some(&1));
    }

    #[test]
    fn a_quiet_survivor_is_read_but_never_keyed() {
        let found = [survivor("call_delete", 1)];
        assert_eq!(found[0].signal(), Signal::Quiet);
        assert_eq!(telling(&found), BTreeMap::new());
    }

    #[test]
    fn a_run_that_detected_everything_yields_nothing_to_chase() {
        assert_eq!(telling(&[]), BTreeMap::new());
    }

    #[test]
    fn a_count_past_its_record_names_each_telling_survivor_and_one_at_it_leads_to_each() {
        let found = [
            survivor("eq_op_invert", 3),
            survivor("eq_op_invert", 7),
            survivor("continue_break_swap", 5),
            survivor("call_delete", 9),
        ];
        let was = Series(BTreeMap::from([
            ("src/a.rs#eq_op_invert".to_string(), 1),
            ("src/a.rs#continue_break_swap".to_string(), 1),
        ]));
        let told = |operator: &str, line: u32| {
            let said = format!("no test caught: does a thing ({operator})");
            Finding::at("src/a.rs", &said).line(line)
        };
        let twice = [told("eq_op_invert", 3), told("eq_op_invert", 7)];
        let held = told("continue_break_swap", 5).candidate();
        assert_eq!(
            sites(&found, &was),
            [twice[0].clone(), twice[1].clone(), held]
        );
        assert_eq!(
            sites(&found, &Series::default()),
            [
                twice[0].clone(),
                twice[1].clone(),
                told("continue_break_swap", 5)
            ]
        );
    }
}
