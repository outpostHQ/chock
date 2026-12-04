//! `chock lean`: every line a tree could lose, file by file. It reads no record and writes none.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use serde::Serialize;

use super::repeats::Repeat;
use super::shapes::Seen;
use super::{Tree, read_tree};
use crate::copies::Lines;
use crate::gates::metrics::prodlines::{self, Code};
use crate::run::Ctx;

/// What the caller asked for: test code too, and the fewest removable lines a listed file has.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Asked {
    /// Set by `--tests`: read test code as well as production code.
    pub tests: bool,
    /// Set by `--min`: a file with fewer removable lines gets no row.
    pub min: u64,
}

/// The flags of `chock lean`, and the one path it may name.
/// # Errors
/// When a flag is unknown, `--min` lacks a number, or more than one path is given.
pub fn asked<'a>(args: &[&'a str]) -> Result<(Asked, Option<&'a str>), String> {
    let mut asked = Asked::default();
    let mut path = None;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match *arg {
            "--tests" => asked.tests = true,
            "--min" => {
                let given = rest.next().and_then(|n| n.parse().ok());
                asked.min = given.ok_or("lean: `--min` takes a number of lines")?;
            }
            flag if flag.starts_with('-') => return Err(format!("lean does not take `{flag}`")),
            dir if path.is_none() => path = Some(dir),
            _ => return Err("lean takes at most one path".to_string()),
        }
    }
    Ok((asked, path))
}

/// One place that could go. `evidence` is `exact` for a fact the source settles and `estimate`
/// for a shape a person must judge; `twin` is the other copy of a repeat or a mirror.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Cut {
    /// Where the place starts, counted from 1.
    pub line: u32,
    /// Where the place ends, counted from 1.
    pub end_line: u32,
    /// What sort of place it is, such as a forwarder or a repeat.
    pub kind: &'static str,
    /// How many lines the fix would remove.
    pub removable_lines: u64,
    /// What to change, in words a person can act on.
    pub fix: String,
    /// The other copy, as `path:line`, where the place has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub twin: Option<String>,
    /// `exact` or `estimate`, as the doc above the type says.
    pub evidence: &'static str,
}

impl Cut {
    /// A place whose `lines` run from first to last, which a person must judge.
    pub fn estimate(kind: &'static str, lines: (u32, u32), removable: u64, fix: &str) -> Self {
        Self {
            line: lines.0,
            end_line: lines.1,
            kind,
            removable_lines: removable,
            fix: fix.to_string(),
            twin: None,
            evidence: "estimate",
        }
    }
}

/// One file: its lines, the lines it could lose, and each place in line order.
#[derive(Debug, Serialize)]
pub struct Row {
    /// The file, relative to the root.
    pub path: String,
    /// How long the file is now.
    pub lines: u64,
    /// The sum over the file's places.
    pub removable_lines: u64,
    /// Each place in the file, in line order.
    pub places: Vec<Cut>,
}

/// The whole tree. `files` and `lines` count production files; `rows` puts the file that could
/// lose the most lines first.
#[derive(Debug, Serialize)]
pub struct Report {
    /// The version of chock that wrote the report.
    pub chock: String,
    /// How many production files the tree holds.
    pub files: usize,
    /// How long those files are, summed.
    pub lines: u64,
    /// The sum over every place, rows that `min` drops included.
    pub removable_lines: u64,
    /// The removable lines of each sort of place.
    pub by_kind: BTreeMap<&'static str, u64>,
    /// How `lines` is counted, so a reader can count the same way.
    pub lines_counted: &'static str,
    /// Whether test code was read too.
    pub tests: bool,
    /// The fewest removable lines a file needs for a row.
    pub min: u64,
    /// The files that could not be read.
    pub unread: Vec<String>,
    /// One per file, the file that could lose the most first.
    pub rows: Vec<Row>,
}

/// How `lines` is counted, said in the report so a reader can count the same way.
const COUNTED: &str = "each line of a .rs file outside its #[cfg(test)] modules, blank and \
                       comment lines too; test files are not in `files` or `lines`";

/// Each forwarder as an exact cut of its own lines.
fn forwarders(tree: &Tree) -> Vec<(&str, Cut)> {
    let cut = |it: &super::Forwarder, shown: &str| {
        let fix = it.shows(shown).fix.unwrap_or_default();
        let lines = u64::from(it.last.saturating_add(1).saturating_sub(it.line));
        let mut cut = Cut::estimate("forwarder", (it.line, it.last), lines, &fix);
        cut.evidence = "exact";
        cut
    };
    (tree.forwarders.iter())
        .map(|(shown, it)| (&**shown, cut(it, shown)))
        .collect()
}

/// Each copy of one repeated group, with its part of the lines the merge removes, so the group
/// counts once. A copy's twin is the first other copy.
fn copies(repeat: &Repeat) -> Vec<(&str, Cut)> {
    let fix = repeat.fix();
    let mut cuts = Vec::new();
    for (at, (site, share)) in repeat.sites.iter().zip(repeat.shares()).enumerate() {
        let other = (repeat.sites.iter().enumerate()).find(|(it, _)| *it != at);
        let mut cut = Cut::estimate("repeat", (site.first, site.last), share, &fix);
        cut.twin = other.map(|(_, twin)| format!("{}:{}", twin.file, twin.first));
        cuts.push((site.file.as_str(), cut));
    }
    cuts
}

/// The copies of each repeated group. A group of test code is in only where asked.
fn repeats<'g>(tree: &Tree, groups: &'g [Repeat], asked: Asked) -> Vec<(&'g str, Cut)> {
    let in_tests = tree.corpus.test_starts();
    let test = |site: &Lines| in_tests.contains(&(site.file.as_str(), site.first));
    let kept = |repeat: &&Repeat| asked.tests || !repeat.sites.first().is_some_and(test);
    groups.iter().filter(kept).flat_map(copies).collect()
}

/// The tree under `ctx` as a report.
/// # Errors
/// When the tree cannot be walked, or a file that a crate compiles cannot be read or parsed.
pub fn survey(ctx: &Ctx, asked: Asked, version: &str) -> Result<Report, String> {
    let tree = read_tree(ctx)?;
    let groups = tree.corpus.repeats();
    let mut seen = Seen::default();
    let mut cuts = forwarders(&tree);
    cuts.extend(repeats(&tree, &groups, asked));
    let production = tree.lines.keys().map(|shown| (shown, Code::Production));
    let tests = tree.tests.iter().map(|shown| (shown, Code::Test));
    // A file that does not parse holds no shape.
    let parsed = |shown: &str| {
        let src = std::fs::read_to_string(ctx.root.join(shown)).unwrap_or_default();
        prodlines::parse_rust(&src).ok()
    };
    let files = production.chain(tests);
    for (shown, file, code) in files.filter_map(|(shown, code)| Some((shown, parsed(shown)?, code)))
    {
        seen.read(shown, &file, code);
    }
    cuts.extend(seen.cuts(&tree.lines));
    let whole = |shown: &str| {
        let read = std::fs::read_to_string(ctx.root.join(shown));
        read.map_or(0, |src| {
            u64::try_from(src.split('\n').count()).unwrap_or(u64::MAX)
        })
    };
    let mut report = tally(&tree.lines, cuts, asked, &whole);
    report.chock = version.to_string();
    report.unread = tree.unread;
    Ok(report)
}

/// The cuts as rows and totals. `whole` gives the length of a file `lines` does not hold, which
/// is a test file. The totals cover every file; `asked.min` only drops rows.
fn tally(
    lines: &BTreeMap<String, u64>,
    cuts: Vec<(&str, Cut)>,
    asked: Asked,
    whole: &dyn Fn(&str) -> u64,
) -> Report {
    let mut by_kind = BTreeMap::new();
    let mut by_file: BTreeMap<&str, Vec<Cut>> = BTreeMap::new();
    for (shown, cut) in cuts {
        let total = by_kind.entry(cut.kind).or_default();
        *total = u64::saturating_add(*total, cut.removable_lines);
        by_file.entry(shown).or_default().push(cut);
    }
    let row = |(path, mut places): (&str, Vec<Cut>)| {
        places.sort_by_key(|it| (it.line, it.end_line));
        Row {
            lines: lines.get(path).copied().unwrap_or_else(|| whole(path)),
            removable_lines: places.iter().map(|it| it.removable_lines).sum(),
            path: path.to_string(),
            places,
        }
    };
    let mut rows: Vec<Row> = by_file.into_iter().map(row).collect();
    rows.retain(|it| it.removable_lines >= asked.min);
    rows.sort_by(|a, b| (b.removable_lines, &a.path).cmp(&(a.removable_lines, &b.path)));
    Report {
        chock: String::new(),
        files: lines.len(),
        lines: lines.values().sum(),
        removable_lines: by_kind.values().sum(),
        by_kind,
        lines_counted: COUNTED,
        tests: asked.tests,
        min: asked.min,
        unread: Vec::new(),
        rows,
    }
}

/// How many rows the text shows; `--json` holds every row and every place.
const SHOWN: usize = 30;

impl Report {
    /// Zero for a report that read each file, else the files it could not read.
    /// # Errors
    /// When a file could not be read, naming each such file.
    pub fn whole(&self) -> Result<u8, String> {
        match self.unread.as_slice() {
            [] => Ok(0),
            unread => Err(format!("could not read {}", unread.join(", "))),
        }
    }

    /// The whole report as pretty JSON, every row and place included.
    #[must_use]
    pub fn render_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    /// The totals, the kinds, and the files that could lose the most lines.
    #[must_use]
    pub fn render(&self) -> String {
        let mut out = format!(
            "chock lean: {} removable line(s) in {} production file(s) of {} line(s)\n",
            self.removable_lines, self.files, self.lines
        );
        for (kind, lines) in &self.by_kind {
            let _ = writeln!(out, "  {lines:>8}  {kind}");
        }
        if !self.rows.is_empty() {
            out.push_str("\n removable    lines  file\n");
        }
        for row in self.rows.iter().take(SHOWN) {
            let _ = writeln!(
                out,
                "  {:>8} {:>8}  {}",
                row.removable_lines, row.lines, row.path
            );
        }
        if let Some(more) = self.rows.len().checked_sub(SHOWN).filter(|more| *more > 0) {
            let _ = writeln!(out, "  and {more} more file(s); `--json` lists every place");
        }
        for file in &self.unread {
            let _ = writeln!(out, "  not read: {file}");
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gates::metrics::lean::tests::copy;
    use crate::testdir::Held;

    #[test]
    fn the_flags_and_the_path_are_read_in_any_order() {
        assert_eq!(asked(&[]), Ok((Asked::default(), None)));
        let all = Asked {
            tests: true,
            min: 12,
        };
        assert_eq!(
            asked(&["--min", "12", "crates/a", "--tests"]),
            Ok((all, Some("crates/a")))
        );
    }

    #[test]
    fn a_flag_it_does_not_know_a_second_path_or_a_min_that_is_no_number_is_refused() {
        assert_eq!(
            asked(&["--fast"]),
            Err("lean does not take `--fast`".to_string())
        );
        assert_eq!(
            asked(&["a", "b"]),
            Err("lean takes at most one path".to_string())
        );
        let no_number = Err("lean: `--min` takes a number of lines".to_string());
        assert_eq!(asked(&["--min", "many"]), no_number);
        assert_eq!(asked(&["--min"]), no_number);
    }

    fn cut(kind: &'static str, line: u32, removable: u64) -> Cut {
        Cut::estimate(kind, (line, line.saturating_add(1)), removable, "fix it")
    }

    /// What a survey of `root` finds with `asked`.
    fn surveyed(root: &Ctx, asked: Asked) -> Report {
        survey(root, asked, "1").unwrap()
    }

    fn rows(report: &Report) -> Vec<(&str, u64, u64)> {
        (report.rows.iter())
            .map(|it| (it.path.as_str(), it.lines, it.removable_lines))
            .collect()
    }

    #[test]
    fn rows_put_the_most_removable_lines_first_then_the_path_and_places_go_by_line() {
        let lines = BTreeMap::from([("b.rs".to_string(), 40), ("a.rs".to_string(), 30)]);
        let cuts = vec![
            ("b.rs", cut("repeat", 9, 3)),
            ("a.rs", cut("repeat", 2, 5)),
            ("b.rs", cut("forwarder", 4, 2)),
            ("t.rs", cut("repeat", 1, 9)),
            ("c.rs", cut("repeat", 1, 5)),
        ];
        let report = tally(&lines, cuts, Asked::default(), &|_| 7);
        assert_eq!(
            rows(&report),
            [
                ("t.rs", 7, 9),
                ("a.rs", 30, 5),
                ("b.rs", 40, 5),
                ("c.rs", 7, 5)
            ]
        );
        let row = report.rows.get(2).unwrap();
        let placed: Vec<u32> = row.places.iter().map(|it| it.line).collect();
        assert_eq!(placed, [4, 9]);
        assert_eq!(
            (report.files, report.lines, report.removable_lines),
            (2, 70, 24)
        );
        assert_eq!(
            report.by_kind,
            BTreeMap::from([("forwarder", 2), ("repeat", 22)])
        );
    }

    #[test]
    fn min_drops_the_rows_below_it_and_leaves_the_totals_whole() {
        let cuts = vec![("a.rs", cut("repeat", 2, 5)), ("b.rs", cut("repeat", 2, 4))];
        let asked = Asked {
            tests: false,
            min: 5,
        };
        let report = tally(&BTreeMap::new(), cuts, asked, &|_| 0);
        assert_eq!(rows(&report), [("a.rs", 0, 5)]);
        assert_eq!(report.removable_lines, 9);
        assert_eq!(report.min, 5);
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_forwarder_is_exact_and_each_copy_of_a_repeat_names_its_twin() {
        let lib = copy("a", "1") + &copy("b", "2") + "fn f(x: u8) { g(x) }\npub fn h() { f(1) }\n";
        let root = Held::tree(
            "lean-report",
            &[("src/lib.rs", &lib), ("src/b.rs", &copy("c", "3"))],
        );
        let report = survey(&root, Asked::default(), "9.9.9").unwrap();
        assert_eq!(report.chock, "9.9.9");
        assert_eq!(rows(&report), [("src/lib.rs", 21, 5), ("src/b.rs", 10, 2)]);
        assert_eq!(
            report.by_kind,
            BTreeMap::from([("forwarder", 1), ("repeat", 6)])
        );
        let [lib_row, b_row]: &[_; 2] = report.rows.as_slice().try_into().unwrap();
        let places: Vec<_> = (lib_row.places.iter())
            .map(|place| {
                (
                    place.kind,
                    place.line,
                    place.end_line,
                    place.removable_lines,
                    place.twin.as_deref(),
                    place.evidence,
                )
            })
            .collect();
        assert_eq!(
            places,
            [
                ("repeat", 2, 7, 2, Some("src/b.rs:2"), "estimate"),
                ("repeat", 11, 16, 2, Some("src/b.rs:2"), "estimate"),
                ("forwarder", 19, 19, 1, None, "exact"),
            ]
        );
        assert_eq!(
            b_row.places.first().unwrap().twin.as_deref(),
            Some("src/lib.rs:2")
        );
        assert_eq!(
            lib_row.places.get(2).unwrap().fix,
            "call `g` where `f` is called, then remove `f`"
        );
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn test_code_is_out_until_it_is_asked_for_and_a_test_file_shows_its_whole_length() {
        let tests = copy("a", "1") + &copy("b", "2") + &copy("c", "3");
        let files = [
            ("src/lib.rs", "pub fn a() {}\n"),
            ("tests/cli.rs", tests.as_str()),
        ];
        let root = Held::tree("lean-report-tests", &files);
        let without = surveyed(&root, Asked::default());
        assert!(without.rows.is_empty(), "{:?}", without.rows);
        assert!(!without.tests);
        let with = surveyed(
            &root,
            Asked {
                tests: true,
                min: 0,
            },
        );
        assert_eq!(rows(&with), [("tests/cli.rs", 28, 6)]);
        assert!(with.tests);
        assert_eq!((with.files, with.lines), (1, 2));
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_shape_that_spans_files_is_in_the_report_and_a_file_that_does_not_parse_is_named() {
        let files = [
            ("Cargo.toml", ""),
            (
                "src/lib.rs",
                "pub trait Shape {\n    fn area(&self) -> u32;\n}\n",
            ),
            (
                "src/b.rs",
                "struct Square;\nimpl crate::Shape for Square {\n}\n",
            ),
            ("src/broken.rs", "fn broken( {\n"),
        ];
        let report = surveyed(&Held::tree("lean-report-shapes", &files), Asked::default());
        assert_eq!(rows(&report), [("src/lib.rs", 4, 3)]);
        assert_eq!(
            report.rows.first().unwrap().places.first().unwrap().kind,
            "single_impl_trait"
        );
        assert!(matches!(report.unread.as_slice(), [one] if one.starts_with("src/broken.rs: ")));
        // An impl in a test module file keeps its trait out of the report.
        let files = [
            ("Cargo.toml", ""),
            ("src/lib.rs", "pub trait Probe {}\nmod s3;\n"),
            (
                "src/s3.rs",
                "struct S3;\nimpl crate::Probe for S3 {}\n#[cfg(test)]\nmod probe_tests;\n",
            ),
            (
                "src/s3/probe_tests.rs",
                "struct Fake;\nimpl crate::Probe for Fake {}\n",
            ),
        ];
        let root = Held::tree("lean-report-test-impl", &files);
        assert_eq!(rows(&surveyed(&root, Asked::default())), [("", 0, 0); 0]);
        std::fs::write(root.root.join("src/s3/probe_tests.rs"), "").unwrap();
        let alone = surveyed(&root, Asked::default());
        assert_eq!(rows(&alone), [("src/lib.rs", 3, 1)]);
    }

    #[test]
    fn the_text_shows_the_totals_each_kind_and_the_first_thirty_files() {
        let names: Vec<String> = (0..32).map(|n| format!("f{n:02}.rs")).collect();
        let cuts =
            (names.iter().zip(0..)).map(|(name, n)| (name.as_str(), cut("repeat", 1, 40 - n)));
        let mut report = tally(&BTreeMap::new(), cuts.collect(), Asked::default(), &|_| 50);
        report.unread = vec!["src/x.rs: line 1: bad".to_string()];
        let text = report.render();
        assert!(
            text.starts_with(
                "chock lean: 784 removable line(s) in 0 production file(s) of 0 line(s)\n       \
                 784  repeat\n\n removable    lines  file\n        40       50  f00.rs\n"
            ),
            "{text}"
        );
        assert!(
            text.contains("  f29.rs\n  and 2 more file(s); `--json` lists every place\n"),
            "{text}"
        );
        assert!(!text.contains("f30.rs"), "{text}");
        assert!(
            text.ends_with("  not read: src/x.rs: line 1: bad\n"),
            "{text}"
        );
    }

    #[test]
    fn the_text_of_a_tree_with_nothing_to_remove_has_no_table_and_thirty_rows_have_no_more_line() {
        let empty = tally(&BTreeMap::new(), Vec::new(), Asked::default(), &|_| 0);
        assert_eq!(
            empty.render(),
            "chock lean: 0 removable line(s) in 0 production file(s) of 0 line(s)\n"
        );
        let names: Vec<String> = (0..30).map(|n| format!("f{n:02}.rs")).collect();
        let cuts = names
            .iter()
            .map(|name| (name.as_str(), cut("repeat", 1, 1)));
        let thirty = tally(&BTreeMap::new(), cuts.collect(), Asked::default(), &|_| 1);
        assert!(!thirty.render().contains("more file(s)"));
    }

    #[test]
    fn the_json_names_each_field_and_leaves_out_a_twin_a_place_does_not_have() {
        let mut twin = cut("repeat", 3, 2);
        twin.twin = Some("b.rs:9".to_string());
        let cuts = vec![("a.rs", twin), ("a.rs", cut("forwarder", 8, 1))];
        let report = tally(&BTreeMap::new(), cuts, Asked::default(), &|_| 20);
        let json: serde_json::Value = serde_json::from_str(&report.render_json()).unwrap();
        let fields: [(&str, serde_json::Value); 3] = [
            ("/removable_lines", 3.into()),
            ("/by_kind/repeat", 2.into()),
            ("/lines_counted", COUNTED.into()),
        ];
        for (at, said) in fields {
            assert_eq!(json.pointer(at), Some(&said), "{at}");
        }
        let places = json.pointer("/rows/0/places").unwrap();
        assert_eq!(
            places[0],
            serde_json::json!({
                "line": 3, "end_line": 4, "kind": "repeat", "removable_lines": 2,
                "fix": "fix it", "twin": "b.rs:9", "evidence": "estimate"
            })
        );
        assert!(places[1].get("twin").is_none(), "{places}");
    }

    #[test]
    fn a_report_is_whole_only_when_each_file_was_read() {
        let mut report = tally(&BTreeMap::new(), Vec::new(), Asked::default(), &|_| 0);
        assert_eq!(report.whole(), Ok(0));
        report.unread = vec!["a.rs: line 1: bad".to_string(), "b.rs: gone".to_string()];
        let why = "could not read a.rs: line 1: bad, b.rs: gone".to_string();
        assert_eq!(report.whole(), Err(why));
    }
}
