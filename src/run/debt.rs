//! The debt a project's baseline holds, largest first, with what to do about each kind.

use std::fmt::Write as _;

use serde::Serialize;

use crate::run::baseline::Baseline;
use crate::run::report::Format;

/// How many of a gate's largest records are listed; the rest are counted.
const SHOWN: usize = 5;

/// One gate's recorded debt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Debt {
    /// The gate that holds the debt.
    pub gate: String,
    /// What the gate counts, such as `orphan module file(s)`.
    pub unit: String,
    /// The sum of every record.
    pub total: u64,
    /// Every record above zero, largest first.
    pub items: Vec<Held>,
    /// What to do about this kind of debt, where chock knows.
    pub fix: Option<&'static str>,
}

/// One record: a file, or a file and the function or lint inside it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Held {
    /// The file, or the file and the function or lint, as the baseline keys it.
    pub key: String,
    /// The number the baseline holds for it.
    pub count: u64,
}

/// Every gate holding debt, in the order a run takes them.
#[must_use]
pub fn owed(baseline: &Baseline) -> Vec<Debt> {
    crate::gates::registry()
        .iter()
        .filter_map(|gate| {
            let mut items: Vec<Held> = baseline
                .gate(gate.name)
                .0
                .into_iter()
                .filter(|(_, count)| *count > 0)
                .map(|(key, count)| Held { key, count })
                .collect();
            items.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.key.cmp(&b.key)));
            let unit = baseline.unit(gate.name).or(gate.counts_in())?.to_string();
            (!items.is_empty()).then(|| Debt {
                gate: gate.name.to_string(),
                total: items.iter().map(|held| held.count).sum(),
                unit,
                items,
                fix: crate::gates::fixes::fix(gate.name),
            })
        })
        .collect()
}

/// The debt for a person: each gate's total, its largest records, and the fix.
#[must_use]
pub fn render(owed: &[Debt]) -> String {
    if owed.is_empty() {
        return "The baseline holds no debt.\n".to_string();
    }
    let mut out =
        "Debt on record. A commit that measures less lowers the record and keeps it lower.\n"
            .to_string();
    for debt in owed {
        let _ = write!(
            out,
            "\n{} — {} {} in {} place(s)\n",
            debt.gate,
            debt.total,
            debt.unit,
            debt.items.len()
        );
        let said = |held: &Held| format!("{}: {}", held.key, held.count);
        out.push_str(&crate::run::report::listed(&debt.items, SHOWN, said, ""));
        if let Some(fix) = debt.fix {
            let _ = writeln!(out, "  fix: {fix}");
        }
    }
    out
}

/// The debt of the shared baseline under `root`, then of each check that keeps its own record.
fn on_record(root: &std::path::Path) -> Result<Vec<Debt>, String> {
    let held = crate::project::document::read::<Baseline>(root).map_err(|e| e.to_string())?;
    let mut owed = owed(&held.unwrap_or_else(|| Baseline::empty(env!("CARGO_PKG_VERSION"))));
    for (name, _) in crate::gates::OWN_BASELINE {
        owed.extend(crate::gates::own_debt(root, name)?);
    }
    Ok(owed)
}

/// The debt recorded under `root`, rendered for a person or, with `json`, for an agent.
/// # Errors
/// When a baseline under `root` does not read.
pub fn shown(root: &std::path::Path, format: Format) -> Result<String, String> {
    let owed = on_record(root)?;
    Ok(match format {
        Format::Json => format!("{}\n", render_json(&owed)),
        Format::Text => render(&owed),
    })
}

/// The debt for an agent: every record, not only the largest.
#[must_use]
pub fn render_json(owed: &[Debt]) -> String {
    #[derive(Serialize)]
    struct Owed<'a> {
        debt: &'a [Debt],
    }
    serde_json::to_string(&Owed { debt: owed }).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::baseline::Series;

    fn holding(gate: &str, pairs: &[(&str, u64)]) -> Baseline {
        let mut baseline = Baseline::empty("0.1.0");
        baseline.record(gate, "over-long comment block(s)", Series::of(pairs));
        baseline
    }

    #[test]
    fn debt_is_listed_largest_first_with_zeroes_left_out_and_the_fix_beneath() {
        let held = holding("slop", &[("src/a.rs", 2), ("src/b.rs", 7), ("src/c.rs", 0)]);
        let owed = owed(&held);
        assert_eq!(
            owed,
            [Debt {
                gate: "slop".to_string(),
                unit: "over-long comment block(s)".to_string(),
                total: 9,
                items: vec![
                    Held {
                        key: "src/b.rs".to_string(),
                        count: 7
                    },
                    Held {
                        key: "src/a.rs".to_string(),
                        count: 2
                    },
                ],
                fix: crate::gates::fixes::fix("slop"),
            }]
        );
        assert_eq!(
            render(&owed),
            format!(
                "Debt on record. A commit that measures less lowers the record and keeps it lower.\n\nslop — 9 over-long comment block(s) in 2 place(s)\n  src/b.rs: 7\n  src/a.rs: 2\n  fix: {}\n",
                crate::gates::fixes::fix("slop").unwrap()
            )
        );
        assert!(render_json(&owed).starts_with(
            r#"{"debt":[{"gate":"slop","unit":"over-long comment block(s)","total":9"#
        ));
        let unfixed: Vec<Debt> = owed
            .into_iter()
            .map(|debt| Debt { fix: None, ..debt })
            .collect();
        assert!(!render(&unfixed).contains("fix:"), "no advice, no fix");
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn the_record_on_disk_is_shown_to_a_person_or_an_agent_and_an_unreadable_one_is_refused() {
        let dir = crate::testdir::make("debt-shown");
        assert_eq!(
            shown(&dir, Format::Text).unwrap(),
            "The baseline holds no debt.\n"
        );
        assert_eq!(shown(&dir, Format::Json).unwrap(), "{\"debt\":[]}\n");
        let file = dir.join(crate::run::baseline::FILE);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let held = holding("slop", &[("src/a.rs", 2)]);
        crate::project::document::write(&file, &crate::project::document::render(&held)).unwrap();
        let told = shown(&dir, Format::Text).unwrap();
        assert!(
            told.contains("slop — 2 over-long comment block(s) in 1 place(s)"),
            "{told}"
        );
        assert!(
            shown(&dir, Format::Json)
                .unwrap()
                .starts_with(r#"{"debt":[{"gate":"slop""#)
        );
        std::fs::write(&file, "not json").unwrap();
        assert!(shown(&dir, Format::Text).is_err());
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_gate_that_keeps_its_own_record_has_its_debt_shown_with_the_rest_and_names_it() {
        let (dir, file) = crate::testdir::crap_record("debt-own-record");
        let held_at = |name: &str| crate::run::baseline::held_at(&dir, name);
        let told = shown(&dir, Format::Text).unwrap();
        assert!(
            told.contains(
                "crap — 1 function(s) over CRAP 30 in 1 place(s)\n  src/a.rs: parse: 42\n"
            ),
            "{told}"
        );
        assert_eq!(held_at("crap"), ["held      src/a.rs: parse: 42"]);
        assert_eq!(held_at("dupdeps"), Vec::<String>::new());
        std::fs::write(&file, "not json").unwrap();
        let why = shown(&dir, Format::Text).unwrap_err();
        assert!(why.contains("a report chock cannot read"), "{why}");
        let unread = held_at("crap").join("\n");
        assert!(
            unread.starts_with("cannot read the baseline to show what it holds: "),
            "{unread}"
        );
    }

    #[test]
    fn past_five_records_the_rest_are_counted_and_none_held_says_so() {
        let pairs: Vec<(String, u64)> = (1..=7).map(|n| (format!("src/f{n}.rs"), n)).collect();
        let pairs: Vec<(&str, u64)> = pairs.iter().map(|(k, n)| (k.as_str(), *n)).collect();
        let shown = render(&owed(&holding("slop", &pairs)));
        assert!(shown.contains("  src/f3.rs: 3\n  and 2 more\n"), "{shown}");
        assert!(!shown.contains("src/f2.rs"), "{shown}");
        assert_eq!(
            render(&owed(&holding("slop", &[("src/a.rs", 0)]))),
            "The baseline holds no debt.\n"
        );
    }
}
