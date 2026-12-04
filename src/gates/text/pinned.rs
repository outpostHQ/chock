//! Tests that a document pins by name, so a rewrite that deletes one trips a gate rather than
//! leaving the document to promise a check nobody runs.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::{Range, RangeInclusive};
use std::path::Path;
use std::rc::Rc;

use super::claims;
use crate::gates::metrics::prodlines;
use crate::gates::metrics::testlint::scan;
use crate::run::Measurement;
use crate::run::baseline::{Keys, Series};
use crate::run::report::{Detail, Place};
use crate::run::verdicts::Reads;
use crate::run::{Ctx, Gate, Group, Kind};
use crate::tokens::{Item, Lexed, Tok};

/// The `pinned` gate: tests that a document names, which must still exist.
pub const GATE: Gate = Gate::new(
    "pinned",
    Group::Quality,
    Kind::AnnotatedRatchet {
        measure,

        keys: Keys::Census,
        unit: "lost test(s)",
    },
    "a `test:<file>#<name>` pin in a document whose test or table row is gone, per pin; a \
     pin that leaves the documents trips until the record lets it go",
)
.reading(Reads::tree("pinned-v1"));

/// The word that opens a pin in a code span.
const OPENS: &str = "test:";

/// Each pin as its file and test name, with the document and line of each place that writes it.
type Pinned = BTreeMap<(String, String), Vec<(Rc<str>, usize)>>;

/// What a pin into one file may name, `Ok(Err(why))` where no pin into it can hold, or `Err` for a
/// file that is there and cannot be read.
type Names = Result<Result<BTreeSet<String>, String>, String>;

fn measure(ctx: &Ctx) -> Result<Measurement, String> {
    let files = claims::files(ctx)?;
    let mut pinned = Pinned::new();
    for doc in claims::markdown(ctx, &files) {
        let (doc, text) = doc?;
        prodlines::filed(&mut pinned, doc, pins(&text));
    }
    let place = |(doc, line): &(Rc<str>, usize)| {
        Place::at("pin", doc, u32::try_from(*line).unwrap_or(u32::MAX))
    };
    let mut measured = Measurement::of(Series::new(), Vec::new());
    let mut files: BTreeMap<&str, Names> = BTreeMap::new();
    for ((file, name), places) in &pinned {
        let key = format!("{file}#{name}");
        let read = files.entry(file.as_str()).or_insert_with(|| {
            let read = names_in(&ctx.root, file);
            measured
                .unmeasured
                .extend(read.as_ref().err().map(String::to_string));
            read
        });
        let lost: Option<std::borrow::Cow<'_, str>> = match read {
            Err(_) => continue,
            Ok(Err(why)) => Some(why.as_str().into()),
            Ok(Ok(names)) => (!names.contains(name))
                .then(|| format!("`{file}` has no test and no table row named `{name}`").into()),
        };
        measured.series.set(&key, u64::from(lost.is_some()));
        if let Some(why) = lost {
            let fix =
                format!("{why}: restore the test, or point the pin at the test's new file or name");
            let places = places.iter().map(place).collect();
            let detail = Detail {
                line: None,
                places,
                fix: Some(fix),
            };
            measured.details.insert(key, detail);
        }
    }
    measured.whole()
}

/// Each pin of a document with its line. A fenced block shows syntax, and a pin under
/// `<!-- doc-check: foreign -->` names another tree's test.
fn pins(text: &str) -> Vec<((String, String), usize)> {
    let mut out = Vec::new();
    let mut foreign = false;
    for (number, line) in claims::unfenced(text) {
        if let Some(("doc-check", side)) = claims::directive(line) {
            foreign = side == "foreign";
        }
        if !foreign {
            out.extend(claims::spans(line).filter_map(pin).map(|key| (key, number)));
        }
    }
    out
}

/// The file and the name of a code span that pins a test: `test:`, then a Rust file written from
/// the root, `#` and the name.
fn pin(span: &str) -> Option<(String, String)> {
    let (file, name) = span.strip_prefix(OPENS)?.split_once('#')?;
    let name = name.trim();
    (Path::new(file).extension().is_some_and(|ext| ext == "rs") && !name.is_empty())
        .then(|| (file.to_string(), name.to_string()))
}

fn names_in(root: &Path, file: &str) -> Names {
    let source = match std::fs::read_to_string(root.join(file)) {
        Ok(source) => source,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Err(format!("`{file}` is gone")));
        }
        Err(e) => return Err(format!("{file}: {e}")),
    };
    let lexed = Lexed::new(&source).map_err(|e| format!("`{file}` {e}"));
    Ok(lexed.map(|lexed| named(file, &lexed)))
}

/// The tests of a file, `proptest!` ones too, and the row labels of its test code.
fn named(file: &str, lexed: &Lexed) -> BTreeSet<String> {
    let (items, functions) = (lexed.items(), lexed.functions());
    let test = |item: &Item| {
        // `#[test]`, `#[tokio::test]`, a parameterised one, or a wrapper such as `#[repo_test]`.
        let marks = |open| {
            let name = scan::attr_name(lexed.inside(open));
            matches!(name, "test" | "rstest" | "test_case") || name.ends_with("_test")
        };
        if !lexed.attrs(item.first..item.head).any(marks) {
            return None;
        }
        let own = |f: &&(usize, Range<usize>)| lexed.pair.get(item.end) == Some(&f.1.start);
        let (name, _) = functions.iter().find(own)?;
        Some(lexed.ident(*name).to_string())
    };
    // A row label is the string that opens a row of a table in test code: `("label", …)`.
    let whole = scan::is_test_code(file);
    let gated = |item: &&Item| scan::gated_for_tests(lexed, item.first..item.head);
    let spans: Vec<RangeInclusive<usize>> = items
        .iter()
        .filter(gated)
        .map(|item| item.first..=item.end)
        .collect();
    let in_tests = |at: &usize| whole || spans.iter().any(|span| span.contains(at));
    let opens_a_row = |at: &usize| {
        let after_paren = at
            .checked_sub(1)
            .is_some_and(|before| lexed.opens(before, '('));
        after_paren && lexed.is_punct(at.saturating_add(1), ',')
    };
    let label = |(_, tok): (usize, &Tok)| match tok {
        Tok::Literal(literal) => text_of(literal).map(str::to_string),
        Tok::Ident(_) | Tok::Punct(..) | Tok::Open(_) | Tok::Close(_) => None,
    };
    let rows = lexed
        .toks
        .iter()
        .enumerate()
        .filter(|(at, _)| opens_a_row(at))
        .filter(|(at, _)| in_tests(at));
    let mut names: BTreeSet<String> = items.iter().filter_map(test).collect();
    names.extend(rows.filter_map(label));
    names
}

/// The text of a string literal as written, `r"…"` and `r#"…"#` too; `None` for any other literal.
fn text_of(literal: &str) -> Option<&str> {
    let unraw = literal.strip_prefix('r').map(|rest| rest.trim_matches('#'));
    unraw
        .unwrap_or(literal)
        .strip_prefix('"')?
        .strip_suffix('"')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::Held;

    #[test]
    fn a_pin_is_a_code_span_outside_a_fence_and_outside_a_foreign_part() {
        let text = "- Q157: `test:crates/a/src/b.rs#holds`\n\
                    ```\n`test:src/shown.rs#syntax`\n```\n\
                    Prose test:src/bare.rs#no and `test:Cargo.toml#no` and `test:src/a.rs#`.\n\
                    <!-- doc-check: foreign -->\n`test:src/theirs.rs#t`\n\
                    <!-- doc-check: ours -->\n`test:src/a.rs#a label` `test:tests/it.rs#t`\n";
        let pin = |file: &str, name: &str, line| ((file.to_string(), name.to_string()), line);
        assert_eq!(
            pins(text),
            [
                pin("crates/a/src/b.rs", "holds", 1),
                pin("src/a.rs", "a label", 9),
                pin("tests/it.rs", "t", 9),
            ]
        );
    }

    #[test]
    fn a_test_fn_under_any_test_attribute_and_one_in_proptest_are_named() {
        let source = "#[test]\nfn plain() {}\n\
                      #[tokio::test(flavor = \"multi_thread\", worker_threads = 2)]\n\
                      async fn awaited() {}\n\
                      #[repo_test(\"x\")]\nfn wrapped() {}\n\
                      proptest! {\n    #![proptest_config(Config::with_cases(8))]\n\
                      /// A doc line.\n    #[test]\n    fn generated(n in 0u32..3) {}\n}\n\
                      fn helper() {}\n#[inline]\nfn inlined() {}\n";
        let named = named("src/lib.rs", &Lexed::new(source).unwrap());
        assert_eq!(
            named.into_iter().collect::<Vec<_>>(),
            ["awaited", "generated", "plain", "wrapped"]
        );
    }

    #[test]
    fn a_row_label_counts_only_where_it_opens_a_row_of_test_code() {
        let table = "const SCANS: &[(&str, &[&str])] = &[\n    (\n        \"one_label\",\n\
                     &[\"a\"],\n    ),\n    (r#\"raw_label\"#, &[]),\n    (LABEL, &[]),\n];\n\
                     fn f() { assert!(x.contains(\"called\")); g(\"last\") }\n";
        assert!(named("src/lib.rs", &Lexed::new(table).unwrap()).is_empty());
        let gated = format!("#[cfg(test)]\nmod tests {{\n{table}}}\n");
        for (file, source) in [
            ("src/taint/tests/cross_file.rs", table),
            ("src/lib.rs", &gated),
        ] {
            let labels: Vec<String> = named(file, &Lexed::new(source).unwrap())
                .into_iter()
                .collect();
            assert_eq!(labels, ["one_label", "raw_label"], "{file}");
        }
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn each_pin_measures_zero_while_its_test_is_there_and_one_once_it_is_lost_and_none_is_nothing()
    {
        let plan = "# Open findings\n\n## Pinned\n\n\
                    - Q150: `test:tests/scan.rs#a_row`\n\
                    - C5: `test:src/docs.rs#reads_a_note`\n\
                    - C6: `test:src/docs.rs#was_deleted`\n\
                    - C7: `test:src/gone.rs#anything`\n\
                    - C8: `test:src/torn.rs#t`\n";
        let docs = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn reads_a_note() {}\n}\n";
        let ctx = Held::tree(
            "gate-pinned",
            &[
                ("plans/open.md", plan),
                ("README.md", "Also `test:src/docs.rs#reads_a_note`.\n"),
                ("src/docs.rs", docs),
                ("src/torn.rs", "fn f() {\n"),
                (
                    "tests/scan.rs",
                    "const ROWS: &[(&str, u8)] = &[(\"a_row\", 1)];\n",
                ),
            ],
        );
        let measured = measure(&ctx).unwrap();
        let rows = crate::testdir::rows(&measured.series);
        assert_eq!(
            rows,
            [
                ("src/docs.rs#reads_a_note", 0),
                ("src/docs.rs#was_deleted", 1),
                ("src/gone.rs#anything", 1),
                ("src/torn.rs#t", 1),
                ("tests/scan.rs#a_row", 0),
            ]
        );
        let lost = measured.details.get("src/docs.rs#was_deleted").unwrap();
        assert_eq!(lost.places, [Place::at("pin", "plans/open.md", 7)]);
        let fix = lost.fix.as_deref().unwrap_or_default();
        assert!(
            fix.starts_with("`src/docs.rs` has no test and no table row named `was_deleted`: "),
            "{fix}"
        );
        let gone = measured.details.get("src/gone.rs#anything").unwrap();
        assert!(
            gone.fix
                .as_deref()
                .unwrap_or_default()
                .starts_with("`src/gone.rs` is gone: ")
        );
        let torn = measured.details.get("src/torn.rs#t").unwrap();
        let torn = torn.fix.as_deref();
        assert!(
            torn.unwrap_or_default()
                .starts_with("`src/torn.rs` does not lex: "),
            "{torn:?}"
        );
        assert!(!measured.details.contains_key("src/docs.rs#reads_a_note"));
        let bare = Held::tree("gate-pinned-none", &[("README.md", "`test:` alone\n")]);
        assert_eq!(measure(&bare).unwrap().series, Series::new());
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn each_pinned_file_that_cannot_be_read_is_named_and_nothing_is_measured() {
        let plan = "`test:src/a.rs#t` `test:src/b.rs#lost` `test:src/c.rs#t`\n";
        let files = [
            ("plan.md", plan),
            ("src/a.rs", ""),
            ("src/b.rs", "fn f() {}\n"),
            ("src/c.rs", ""),
        ];
        let ctx = Held::tree("gate-pinned-unread", &files);
        for file in ["src/a.rs", "src/c.rs"] {
            std::fs::write(ctx.root.join(file), [0xff, 0xfe]).unwrap();
        }
        let err = measure(&ctx).unwrap_err();
        assert!(err.starts_with("2 file(s) could not be read"), "{err}");
        assert!(
            err.contains("src/a.rs: ") && err.contains("src/c.rs: "),
            "{err}"
        );
    }
}
