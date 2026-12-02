//! The copies gate: lines of code that another place in the tree also says, counted per file.
//! docs/copies.md holds the rule whole.

use std::collections::BTreeMap;

use crate::copies::{At, LIMITS, Tree, copied, groups};
use crate::run::baseline::{Keys, Series};
use crate::run::report::{Detail, Place};
use crate::run::{Ctx, Gate, Group, Kind, Measurement};

/// The `copies` gate: copied code in every language that chock reads, not only in Rust.
pub const GATE: Gate = Gate {
    name: "copies",
    about: "lines of code that another place in the tree says too, per file, in ten languages",
    group: Group::OptIn,
    builds: false,
    reads: Some(crate::run::verdicts::Reads::tree_and(&[]).versioned("copies-v1")),
    kind: Kind::AnnotatedRatchet {
        measure,
        keys: Keys::Items,
        unit: "copied line(s) of code",
    },
};

/// How many copies of one file a finding names, and how many places of each.
const NAMED: usize = 5;

const FIX: &str = "say it once: `chock copies` shows the places together and a plan to merge them";

/// For each file, how many of its lines are copies, with the places of the largest ones.
fn measure(ctx: &Ctx) -> Result<Measurement, String> {
    let tree = Tree::read(&ctx.listing, &ctx.root)?;
    let pairs = tree.pairs(LIMITS, None);
    let mut named: BTreeMap<usize, Vec<Place>> = BTreeMap::new();
    for group in groups(&tree, &pairs) {
        let places: Vec<At> = group.places.iter().map(|at| At::of(&tree, at)).collect();
        let files = group.places.iter().map(|at| at.file);
        for (number, (here, file)) in places.iter().zip(files).enumerate() {
            let found = named.entry(file).or_default();
            if found.iter().filter(|place| place.role == "copy").count() < NAMED {
                found.push(placed("copy", here));
                let (before, after) = places.split_at(number);
                let others = before.iter().chain(after.iter().skip(1)).take(NAMED);
                found.extend(others.map(|other| placed("same as", other)));
            }
        }
    }
    let mut read = Measurement::of(Series::new(), Vec::new());
    let counted = tree.files.iter().zip(copied(&tree, &pairs)).enumerate();
    let counted = counted.filter_map(|(at, (file, lines))| {
        Some((
            at,
            file.shown.as_str(),
            lines.first().copied()?,
            lines.len(),
        ))
    });
    for (at, shown, first, count) in counted {
        read.series
            .set(shown, u64::try_from(count).unwrap_or(u64::MAX));
        let places = named.remove(&at).unwrap_or_default();
        let fix = Some(FIX.to_string());
        let detail = Detail {
            line: Some(first),
            places,
            fix,
        };
        read.details.insert(shown.to_string(), detail);
    }
    Ok(read)
}

fn placed(role: &str, at: &At) -> Place {
    Place::at(role, &at.file, at.line).through(at.end_line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::Held;

    const COPY: &str = "let total = add(price, tax);\nif total > limit { refuse(total); }\n\
                        store.put(total + fee * 3);\nfor row in rows { print(row, \"paid\"); }\n";

    fn said(place: &Place) -> String {
        format!(
            "{} {}:{}-{:?}",
            place.role, place.file, place.line, place.last
        )
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn each_file_counts_its_copied_lines_and_names_the_places() {
        let second = format!("one();\n{COPY}two(3);\n{COPY}");
        let files = [
            ("src/a.rs", COPY),
            ("src/b.rs", second.as_str()),
            ("src/c.rs", "x();\n"),
            ("d.py", COPY),
        ];
        let ctx = Held::tree("gate-copies", &files);
        let read = measure(&ctx).unwrap();
        let counts: Vec<(&str, u64)> = read
            .series
            .0
            .iter()
            .map(|(file, count)| (file.as_str(), *count))
            .collect();
        assert_eq!(counts, [("src/a.rs", 4), ("src/b.rs", 8)]);
        let detail = read.details.get("src/b.rs").unwrap();
        assert_eq!(detail.line, Some(2));
        assert_eq!(detail.fix.as_deref(), Some(FIX));
        let places: Vec<String> = detail.places.iter().map(said).collect();
        assert_eq!(
            places,
            [
                "copy src/b.rs:2-Some(5)",
                "same as src/a.rs:1-Some(4)",
                "same as src/b.rs:7-Some(10)",
                "copy src/b.rs:7-Some(10)",
                "same as src/a.rs:1-Some(4)",
                "same as src/b.rs:2-Some(5)",
            ]
        );
        assert_eq!(
            read.details.keys().collect::<Vec<_>>(),
            ["src/a.rs", "src/b.rs"]
        );
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_finding_names_some_copies_and_some_places_of_each() {
        let many: Vec<String> = (0..8).map(|at| format!("f{at}.rs")).collect();
        let files: Vec<(&str, &str)> = many.iter().map(|name| (name.as_str(), COPY)).collect();
        let ctx = Held::tree("gate-copies-places", &files);
        let read = measure(&ctx).unwrap();
        let places = &read.details.get("f0.rs").unwrap().places;
        let roles: Vec<&str> = places.iter().map(|place| place.role.as_str()).collect();
        assert_eq!(
            roles,
            [
                "copy", "same as", "same as", "same as", "same as", "same as"
            ]
        );
        let one = format!("{COPY}k(1);\n").repeat(8);
        let ctx = Held::tree("gate-copies-own", &[("a.rs", one.as_str()), ("b.rs", COPY)]);
        let read = measure(&ctx).unwrap();
        let places = &read.details.get("a.rs").unwrap().places;
        let copies = places.iter().filter(|place| place.role == "copy").map(said);
        let lines = [
            "1-Some(5)",
            "6-Some(10)",
            "11-Some(15)",
            "16-Some(20)",
            "21-Some(25)",
        ];
        let named: Vec<String> = lines
            .iter()
            .map(|lines| format!("copy a.rs:{lines}"))
            .collect();
        assert_eq!(copies.collect::<Vec<_>>(), named);
        let after = &read.details.get("b.rs").unwrap().places;
        let first = after
            .first()
            .map(|place| (place.role.as_str(), place.file.as_str()));
        assert_eq!(first, Some(("copy", "b.rs")), "a file after a full one");
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_tree_with_no_copy_has_no_count_and_one_that_cannot_be_read_has_no_answer() {
        let ctx = Held::tree("gate-copies-none", &[("a.rs", COPY)]);
        let read = measure(&ctx).unwrap();
        assert_eq!(
            (&read.series.0, &read.details),
            (
                &std::collections::BTreeMap::new(),
                &std::collections::BTreeMap::new()
            )
        );
        let mut ctx = Held::tree("gate-copies-gone", &[]);
        ctx.root = ctx.root.join("none");
        assert!(measure(&ctx).is_err());
    }
}
