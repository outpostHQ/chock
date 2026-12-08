//! Cuts a suite into CI parts of about the same time, by the times the committed record holds per
//! system. Every runner reads the same record, so each cuts the same parts; no run writes it.

use std::collections::BTreeMap;
use std::path::Path;

use crate::gates::tools::miri::Part;

/// Each gate's units, such as mutest's files or Miri's tests, with their milliseconds per system.
pub(crate) const FILE: &str = ".chock/part-times.json";

/// Each unit's milliseconds on one system.
pub(crate) type Held = BTreeMap<String, u64>;

/// The milliseconds that the record holds for `gate` on `system`; none where there is no record.
/// # Errors
/// A record that cannot be read or does not parse, which would cut every part blind.
pub(crate) fn recorded(root: &Path, gate: &str, system: &str) -> Result<Held, String> {
    type Times = BTreeMap<String, BTreeMap<String, Held>>;
    let parse =
        |text: &str| serde_json::from_str::<Times>(text).map_err(|e| format!("{FILE}: {e}"));
    let mut times = crate::gates::metrics::parsed_if_there(root, FILE, parse)?;
    Ok(times
        .remove(gate)
        .and_then(|mut held| held.remove(system))
        .unwrap_or_default())
}

/// The system whose code a run tests: the one the target triple names, else this one.
pub(crate) fn system(target: Option<&str>) -> &str {
    let known = [
        ("windows", "windows"),
        ("apple", "macos"),
        ("linux", "linux"),
    ];
    let named = |triple: &str| known.into_iter().find(|(word, _)| triple.contains(word));
    target
        .and_then(named)
        .map_or(std::env::consts::OS, |(_, os)| os)
}

/// The units of `part`, each in one part: heaviest first, each to the lightest part. A unit weighs
/// its recorded time, else its `size` at the record's time per size, or with no record its size.
pub(crate) fn of(sized: Vec<(u64, String)>, record: &Held, part: Part) -> Vec<String> {
    let known = sized
        .iter()
        .filter_map(|(size, unit)| Some((*size, *record.get(unit)?)));
    let (all_size, all_ms) = known.fold((0_u64, 0_u64), |(all_size, all_ms), (size, ms)| {
        (all_size.saturating_add(size), all_ms.saturating_add(ms))
    });
    let weight = |size: u64, unit: &String| match record.get(unit) {
        Some(ms) => *ms,
        None => size
            .saturating_mul(all_ms)
            .checked_div(all_size)
            .unwrap_or(size),
    };
    let mut weighed: Vec<(u64, String)> = sized
        .into_iter()
        .map(|(size, unit)| (weight(size, &unit), unit))
        .collect();
    weighed.sort_by(|(a, x), (b, y)| b.cmp(a).then_with(|| x.cmp(y)));
    let mut totals = vec![0_u64; usize::try_from(part.of).unwrap_or(1).max(1)];
    let wanted = usize::try_from(part.index).unwrap_or(1).saturating_sub(1);
    let mut units = Vec::new();
    for (weight, unit) in weighed {
        // `totals` is never empty, so there is always a lightest part.
        let lightest = (totals.iter_mut().enumerate()).min_by_key(|(at, total)| (**total, *at));
        let mine = lightest.is_some_and(|(at, total)| {
            *total = total.saturating_add(weight.max(1));
            at == wanted
        });
        units.extend(mine.then_some(unit));
    }
    units.sort();
    units
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::owned;

    /// Units with their sizes, the record's times, and the parts they make.
    type Case<'a> = (
        &'a [(u64, &'a str)],
        &'a [(&'a str, u64)],
        &'a [&'a [&'a str]],
    );

    /// The parts of `all` cut by `record`, each a list of units.
    fn cut(all: &[(u64, &str)], record: &[(&str, u64)], of: u32) -> Vec<Vec<String>> {
        let record = record
            .iter()
            .map(|(unit, ms)| ((*unit).to_string(), *ms))
            .collect();
        let sized = || {
            all.iter()
                .map(|(n, unit)| (*n, (*unit).to_string()))
                .collect()
        };
        (1..=of)
            .map(|index| super::of(sized(), &record, Part { index, of }))
            .collect()
    }

    /// Each unit is in one part, the parts weigh about the same, and a unit the record lacks weighs
    /// its size at the record's time per size. Mutants: size alone; the record unread.
    #[test]
    fn the_parts_weigh_about_the_same_by_the_record_or_else_by_size() {
        // 9, 8 and 7 + 1, in any order: a unit that weighs nothing still weighs one.
        let seven = [
            (9, "a"),
            (1, "b"),
            (5, "c"),
            (4, "d"),
            (0, "e"),
            (3, "f"),
            (2, "g"),
        ];
        let turned: Vec<(u64, &str)> = seven.iter().rev().copied().collect();
        let short = [(10, "a"), (10, "b"), (40, "c")];
        let long = [(30, "a"), (10, "b"), (10, "c")];
        let thirds: &[&[&str]] = &[&["a"], &["b", "c", "g"], &["d", "e", "f"]];
        let cases: [Case<'_>; 6] = [
            (&seven, &[], thirds),
            (&turned, &[], thirds),
            (&[(10, "a")], &[], &[&["a"], &[]]),
            // `c` is 40 lines at 20 ms a line: 800 ms, heavier than `a` and `b` together.
            (&short, &[("a", 100), ("b", 300)], &[&["c"], &["a", "b"]]),
            (&short, &[], &[&["c"], &["a", "b"]]),
            // The record beats the sizes: the long `a` is quick, the short `b` slow.
            (&long, &[("a", 10), ("b", 500)], &[&["b"], &["a", "c"]]),
        ];
        for (all, record, parts) in cases {
            let wanted: Vec<Vec<String>> = parts.iter().map(|part| owned(part)).collect();
            let of = u32::try_from(parts.len()).unwrap();
            assert_eq!(cut(all, record, of), wanted, "{all:?} {record:?}");
        }
    }

    /// The record gives one gate's times on one system; an absent one is empty, a broken one an error.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn the_record_gives_one_gate_on_one_system_and_a_broken_one_is_an_error() {
        let times = r#"{"miri": {"macos": {"t": 9}}}"#;
        let (none, held, broken) = (
            crate::testdir::make("parts-none"),
            crate::testdir::tree("parts-held", &[(FILE, times)]),
            crate::testdir::tree("parts-broken", &[(FILE, "{")]),
        );
        let miri = |root: &Path| recorded(root, "miri", "macos");
        assert_eq!(miri(&none), Ok(BTreeMap::new()));
        assert_eq!(miri(&held), Ok([("t".to_string(), 9)].into()));
        assert!(miri(&broken).unwrap_err().starts_with(FILE));
    }

    #[test]
    fn a_target_names_the_system_whose_code_runs() {
        assert_eq!(system(Some("aarch64-apple-darwin")), "macos");
        assert_eq!(system(Some("x86_64-pc-windows-msvc")), "windows");
        assert_eq!(system(Some("x86_64-unknown-linux-gnu")), "linux");
        assert_eq!(system(Some("wasm32-unknown-unknown")), std::env::consts::OS);
        assert_eq!(system(None), std::env::consts::OS);
    }
}
