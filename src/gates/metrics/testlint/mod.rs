//! Defects in the tests themselves, which the compiler cannot see: a test that asserts nothing, an
//! assertion that cannot fail, a skip with no reason, a name that states no claim.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::gates::cargo::modcheck;
use crate::gates::metrics::prodlines;
use crate::gates::rules::line_number;
use crate::project;
use crate::run::report::{Finding, Place};
use crate::run::verdicts::Reads;
use crate::run::{Ctx, Gate, Group, Inspection, Kind};
use crate::tokens::{Lexed, Tok};

mod per_test;
pub(crate) mod scan;

use scan::{FileScan, Helper, TestItem};

/// The `testlint` gate: defects in tests that the compiler cannot see.
pub const GATE: Gate = Gate::new("testlint", Group::Quality, Kind::Debt {
        inspect,
        unit: "test defect(s)",
    }, "tests that assert nothing, cannot fail, return before they check, are skipped with no reason or are named for no claim, per file and rule").reading(Reads::tree("testlint-v1"));

const NO_ASSERTION: &str = "no-assertion";
const AMBIGUOUS: &str = "ambiguous-test-name";
const PIPEFAIL: &str = "harness-without-pipefail";
const EARLY_RETURN: &str = "early-return";
/// What a script hears whose shell knows `pipefail`, and what a plain `sh` script hears.
const NO_PIPEFAIL: &str =
    "a pipe in this script hides a failed command: it does not `set -o pipefail`";
const PLAIN_SH: &str = "a pipe in this script hides a failed command, and its `sh` may not know \
                        `pipefail`: give it a bash shebang with `set -o pipefail`, or no pipe";

/// Most tests with the same failure line that one finding lists; its message counts them all.
const TWINS_SHOWN: usize = 3;

/// The root directories whose scripts run a build or a test suite.
const HARNESS_DIRS: [&str; 2] = ["bin", "scripts"];

fn inspect(ctx: &Ctx) -> Result<Inspection, String> {
    let targets = modcheck::reach(&ctx.root)?;
    let sources = prodlines::sources(ctx)?.into_iter();
    let shown = sources.map(|path| (project::relative(&ctx.root, &path), path));
    let code = prodlines::TestCode::of(ctx)?;
    let scans = shown
        .filter(|(shown, _)| targets.compiles(shown))
        .map(|(shown, path)| scanned(&shown, &path, &code))
        .collect::<Result<Vec<_>, String>>()?;
    let mut found = per_file(&scans);
    found.extend(ambiguous_names(&scans));
    found.extend(shell_harnesses(ctx)?);
    Finding::sort_by_place(&mut found);
    Ok(Inspection::debt(found))
}

/// What the rules that judge one file at a time find in each of `scans`. A test may assert through
/// a helper in any of them.
fn per_file(scans: &[FileScan]) -> Vec<Finding> {
    let helpers = asserting_helpers(scans);
    let in_file = |scan: &FileScan| {
        let checks = assertionless(scan, &helpers).into_iter();
        checks
            .chain(early_returns(scan, &helpers))
            .chain(per_test::in_file(scan))
    };
    scans.iter().flat_map(in_file).collect()
}

/// The scan of one file the crate compiles, `shown` from the root, read from `path`.
fn scanned(shown: &str, path: &Path, code: &prodlines::TestCode) -> Result<scan::FileScan, String> {
    let raw = std::fs::read_to_string(path).map_err(|e| format!("{shown}: {e}"))?;
    let built = if code.whole(shown) {
        scan::Built::OnlyForTests
    } else {
        scan::Built::ByItsPath
    };
    Ok(scan::scan_code(shown, &raw, built))
}

pub(crate) fn finding(file: &str, at: usize, rule: &str, detail: &str) -> Finding {
    Finding::at(file, detail).item(rule).line(line_number(at))
}

fn waived(t: &TestItem, rule: &str) -> bool {
    let reasoned = |w: &scan::Waiver| w.rule == rule && !w.reason.is_empty();
    t.waivers.iter().any(reasoned)
}

/// Each test that holds nothing that can fail it, in its own body or in a helper it calls. A test
/// with generated arguments, `x in strategy`, claims that its body panics for no input.
fn assertionless(scan: &FileScan, helpers: &BTreeSet<&str>) -> Vec<Finding> {
    let generated = |t: &TestItem| (t.attrs.end..t.body.start).any(|i| scan.lexed.ident(i) == "in");
    let checks = |t: &TestItem| has_an_assertion(&scan.lexed, &t.body, helpers);
    let asserts = |t: &TestItem| generated(t) || per_test::expects_a_panic(scan, t) || checks(t);
    let silent = |t: &&TestItem| !waived(t, NO_ASSERTION) && !asserts(t);
    let said = |t: &TestItem| {
        let detail = format!("`{}` asserts nothing", t.name);
        finding(&scan.file, t.line, NO_ASSERTION, &detail)
    };
    scan.tests.iter().filter(silent).map(said).collect()
}

/// Each test that returns before it can fail, with a check after the return that then never runs.
/// A `return` inside a closure, a nested function or an `async` block leaves only that block.
fn early_returns(scan: &FileScan, helpers: &BTreeSet<&str>) -> Vec<Finding> {
    let lexed = &scan.lexed;
    let functions: Vec<Range<usize>> = lexed.functions().into_iter().map(|it| it.1).collect();
    let mut found = Vec::new();
    for test in scan.tests.iter().filter(|test| !waived(test, EARLY_RETURN)) {
        let Some(quit) = quitting_return(lexed, &test.body, &functions) else {
            continue;
        };
        if checked_only_after(lexed, &test.body, quit, helpers) {
            let detail = format!(
                "`{}` returns on line {} before it asserts anything, so it passes without a \
                 check: fail instead, or drop the return and mark the test `#[ignore = \"why\"]`",
                test.name,
                lexed.line.get(quit).copied().unwrap_or_default()
            );
            found.push(finding(&scan.file, test.line, EARLY_RETURN, &detail));
        }
    }
    found
}

/// The first `return` in a test's body that leaves the test and says it passed: `return;`, a
/// `return` that ends a block, or `return Ok(())`.
fn quitting_return(
    lexed: &Lexed,
    body: &Range<usize>,
    functions: &[Range<usize>],
) -> Option<usize> {
    let nested = nested_blocks(lexed, body, functions);
    let unit = [Tok::Open('('), Tok::Close(')')];
    let ok = |i: usize| lexed.ident(i) == "Ok" && lexed.inside(i.saturating_add(1)) == unit;
    let ends = |i: usize| lexed.is_punct(i, ';') || lexed.toks.get(i) == Some(&Tok::Close('}'));
    let outside = |i: &usize| !nested.iter().any(|block| block.contains(i));
    let quits = |i: usize| ends(i) || ok(i);
    let returns = |&i: &usize| lexed.ident(i) == "return" && quits(i.saturating_add(1));
    body.clone().filter(outside).find(returns)
}

/// Whether the tokens of `body` before `at` check nothing, and those from `at` on check something.
// mutest: the `return` at `at` checks nothing, so either range may hold it and decide the same; no
// test can tell those two mutations from this code.
#[cfg_attr(mutest, mutest::skip)]
fn checked_only_after(
    lexed: &Lexed,
    body: &Range<usize>,
    at: usize,
    helpers: &BTreeSet<&str>,
) -> bool {
    let checked_first = has_an_assertion(lexed, &(body.start..at), helpers);
    !checked_first && has_an_assertion(lexed, &(at..body.end), helpers)
}

/// The token ranges in a test's body that a `return` leaves without leaving the test: a nested
/// function, and the block of a closure or of an `async` block.
fn nested_blocks(lexed: &Lexed, body: &Range<usize>, fns: &[Range<usize>]) -> Vec<Range<usize>> {
    let inner = body.start.saturating_add(1)..body.end;
    let within = |block: &&Range<usize>| inner.contains(&block.start);
    let after = |i: usize| lexed.is_punct(i, '|') || matches!(lexed.ident(i), "async" | "move");
    let opens = |i: &usize| lexed.opens(*i, '{') && i.checked_sub(1).is_some_and(after);
    let blocks =
        (inner.clone().filter(opens)).filter_map(|i| Some(i..lexed.pair.get(i)?.saturating_add(1)));
    fns.iter().filter(within).cloned().chain(blocks).collect()
}

/// Each helper of the tree with the file that holds it.
fn helpers(scans: &[FileScan]) -> impl Iterator<Item = (&FileScan, &Helper)> {
    scans
        .iter()
        .flat_map(|s| s.helpers.iter().map(move |h| (s, h)))
}

/// Whether the tokens hold what fails a helper: an assert or a panic macro, or the name of a
/// helper in `known`.
fn fails(lexed: &Lexed, body: &Range<usize>, known: &BTreeSet<&str>) -> bool {
    fails_by_macro(lexed, body.clone()) || names_one(lexed, body.clone(), known)
}

/// The names of the helpers a test asserts through: a function of the test code that holds an
/// assert or a panic, or names a helper that does.
fn asserting_helpers(scans: &[FileScan]) -> BTreeSet<&str> {
    let (mut names, mut grew) = (BTreeSet::new(), true);
    while grew {
        let failing = helpers(scans).filter(|(s, h)| fails(&s.lexed, &h.body, &names));
        let all: BTreeSet<&str> = failing.map(|(_, h)| h.name.as_str()).collect();
        grew = all.len() > names.len();
        names = all;
    }
    names
}

/// The macros that stop a test with no condition.
const PANICS: [&str; 4] = ["panic", "unreachable", "todo", "unimplemented"];

/// Whether the tokens hold a macro that fails a test: an assert of any family, or a panic.
fn fails_by_macro(lexed: &Lexed, body: Range<usize>) -> bool {
    body.into_iter().any(|i| {
        let name = lexed.ident(i);
        invoked(lexed, i) && (name.contains("assert") || PANICS.contains(&name))
    })
}

/// Whether the tokens name one of `helpers`: a call, or the name alone as one argument, which
/// hands the helper to a runner. A turbofish after the name changes neither: `f::<T>(x)` calls `f`.
fn names_one(lexed: &Lexed, body: Range<usize>, helpers: &BTreeSet<&str>) -> bool {
    let comma = |i: usize| lexed.is_punct(i, ',');
    let alone = |i: usize, next: usize| {
        let before = i.checked_sub(1);
        let starts = before.is_some_and(|at| lexed.opens(at, '(') || comma(at));
        let ends = lexed.toks.get(next) == Some(&Tok::Close(')')) || comma(next);
        starts && ends
    };
    let named = |i: usize| {
        let next = past_turbofish(lexed, i.saturating_add(1));
        lexed.opens(next, '(') || alone(i, next)
    };
    body.into_iter()
        .any(|i| helpers.contains(lexed.ident(i)) && named(i))
}

/// The token after the turbofish `::<…>` that starts at `i`, or `i` when none starts there.
fn past_turbofish(lexed: &Lexed, i: usize) -> usize {
    let ahead = |by: usize| i.saturating_add(by);
    let starts =
        lexed.is_punct(i, ':') && lexed.is_punct(ahead(1), ':') && lexed.is_punct(ahead(2), '<');
    let (mut cursor, mut depth) = (ahead(2), 0_usize);
    while let Some(tok) = lexed.toks.get(cursor).filter(|_| starts) {
        // The `>` of an `->` closes no angle bracket.
        let before = cursor.checked_sub(1).and_then(|at| lexed.toks.get(at));
        let arrow = matches!(before, Some(Tok::Punct('-', true)));
        match tok {
            Tok::Punct('<', _) => depth = depth.saturating_add(1),
            Tok::Punct('>', _) if !arrow => depth = depth.saturating_sub(1),
            Tok::Open(_) => cursor = lexed.pair.get(cursor).copied().unwrap_or(cursor),
            Tok::Close(_) => return i,
            Tok::Punct(..) | Tok::Ident(_) | Tok::Literal(_) => {}
        }
        cursor = cursor.saturating_add(1);
        if depth == 0 {
            return cursor;
        }
    }
    i
}

/// Whether the identifier at `i` is a macro call: a `!` with nothing between.
fn invoked(lexed: &Lexed, i: usize) -> bool {
    let next = i.saturating_add(1);
    let end = lexed.at.get(i).map(|it| it.end);
    lexed.is_punct(next, '!') && end == lexed.at.get(next).map(|it| it.start)
}

/// Whether the tokens hold a shape that can fail a test: an assert or panic macro, an `unwrap`,
/// a call to a function named for checking, or the name of a helper that asserts.
fn has_an_assertion(lexed: &Lexed, body: &Range<usize>, helpers: &BTreeSet<&str>) -> bool {
    const CHECKS: [&str; 4] = ["require", "expect", "verify", "must_"];
    let named_for_checking = |i: usize| {
        let name = lexed.ident(i);
        let checks = name.contains("assert")
            || matches!(name, "unwrap" | "unwrap_err")
            || CHECKS.iter().any(|prefix| name.starts_with(prefix));
        checks && (lexed.opens(i.saturating_add(1), '(') || invoked(lexed, i))
    };
    fails(lexed, body, helpers) || body.clone().any(named_for_checking)
}

/// Each test whose failure line a test of another file has too: the same name at the same module
/// path, so `test s3::round_trips ... FAILED` names neither and no name filter runs one alone.
fn ambiguous_names(scans: &[FileScan]) -> Vec<Finding> {
    const ROOTS: [&str; 4] = ["src", "tests", "benches", "examples"];
    // The modules cargo prints for a file: below `src`, or below the file of another target.
    let below = |file: &str| -> String {
        let parts: Vec<&str> = file.trim_end_matches(".rs").split('/').collect();
        let root = parts.iter().position(|part| ROOTS.contains(part));
        let step = |at: usize| if parts.get(at) == Some(&"src") { 1 } else { 2 };
        let cut = root.map_or(0, |at| at.saturating_add(step(at)));
        let mut modules: Vec<&str> = parts.into_iter().skip(cut).collect();
        modules.pop_if(|last| matches!(*last, "lib" | "main" | "mod"));
        modules.iter().fold(String::new(), |mut out, part| {
            let _ = write!(out, "{part}::");
            out
        })
    };
    let mut by_path: BTreeMap<String, Vec<(&str, &TestItem)>> = BTreeMap::new();
    for scan in scans {
        let (lexed, file) = (&scan.lexed, below(&scan.file));
        let inline = |(_, at): &(usize, &[Tok])| match at {
            [Tok::Ident(word), Tok::Ident(_), Tok::Open('{')] => word == "mod",
            _ => false,
        };
        let found = lexed.toks.windows(3).enumerate().filter(inline);
        let mods: Vec<usize> = found.map(|(i, _)| i).collect();
        let within = |i: usize| i..=lexed.pair.get(i.saturating_add(2)).copied().unwrap_or(i);
        for test in &scan.tests {
            let ends = [test.attrs.start, test.body.end];
            let holds = |i: &&usize| ends.iter().all(|at| within(**i).contains(at));
            let after = |i: &usize| lexed.ident(i.saturating_add(1));
            let around = mods.iter().filter(holds).map(after);
            let inner = around.fold(String::new(), |mut out, name| {
                let _ = write!(out, "{name}::");
                out
            });
            let named = by_path.entry(format!("{file}{inner}{}", test.name));
            named.or_default().push((scan.file.as_str(), test));
        }
    }
    let mut found = Vec::new();
    for (path, tests) in &by_path {
        let count = tests.len();
        for (file, item) in tests.iter().filter(|(_, t)| !waived(t, AMBIGUOUS)) {
            let others = tests.iter().filter(|(at, _)| at != file);
            let place = |(at, other): &(&str, &TestItem)| {
                Place::at("same name", at, line_number(other.line))
            };
            let detail = format!("`{path}` is the failure line of {count} tests in this tree");
            let mut twin = finding(file, item.line, AMBIGUOUS, &detail);
            twin.places = others.take(TWINS_SHOWN).map(place).collect();
            found.extend((!twin.places.is_empty()).then_some(twin));
        }
    }
    found
}

/// Whether `shown` is a file directly in a harness directory at the root.
fn is_harness(shown: &str) -> bool {
    let direct = |(dir, file): (&str, &str)| HARNESS_DIRS.contains(&dir) && !file.contains('/');
    shown.split_once('/').is_some_and(direct)
}

/// What a shell script that pipes and never sets `pipefail` is told: a failed build piped into
/// `tail` reads as a pass. A plain `sh` can refuse `pipefail`, so its advice names bash.
fn hidden_pipe(text: &str) -> Option<&'static str> {
    const SHELLS: [&str; 5] = ["sh", "bash", "dash", "ksh", "zsh"];
    let mut lines = text.lines();
    let first = lines.next().unwrap_or_default();
    let named = first.split([' ', '/']).find(|word| SHELLS.contains(word));
    let shell = named.filter(|_| first.starts_with("#!"))?;
    let mut code = lines.filter(|line| !line.trim_start().starts_with('#'));
    // A `case` pattern such as `x86_64 | amd64)` separates its alternatives with a bar: no pipe.
    let bare = |part: &str| !part.trim().contains([' ', '(']);
    let piped = |run: &str| run.contains(" | ") || run.trim_end().ends_with(" |");
    let any_pipe = code.any(|line| match line.split_once(')') {
        Some((pattern, run)) if pattern.split(" | ").all(bare) => piped(run),
        _ => piped(line),
    });
    let plain = matches!(shell, "sh" | "dash");
    let advice = if plain { PLAIN_SH } else { NO_PIPEFAIL };
    (any_pipe && !text.contains("pipefail")).then_some(advice)
}

/// Each harness script whose pipe hides a failure. One that is not text is a compiled tool,
/// which holds no pipe to judge.
fn shell_harnesses(ctx: &Ctx) -> Result<Vec<Finding>, String> {
    let shown = |path: &Path| project::relative(&ctx.root, path);
    let enter = |dir: &str| HARNESS_DIRS.contains(&dir);
    let harness = |_: &str, path: &Path| is_harness(&shown(path));
    let files = project::walked(&ctx.listing, &ctx.root, &enter, &harness)?;
    let advice = |path: &Path| hidden_pipe(&std::fs::read_to_string(path).unwrap_or_default());
    let named = |path: &PathBuf| Some(finding(&shown(path), 1, PIPEFAIL, advice(path)?));
    Ok(files.iter().filter_map(named).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the tests of one file break.
    fn found(src: &str) -> Vec<String> {
        found_in(&[("src/thing.rs", src)])
    }

    /// What the tests of these files break, the rules that need every file included.
    fn found_in(files: &[(&str, &str)]) -> Vec<String> {
        let scan = |(file, src): &(&str, &str)| scan::scan_source(file, src);
        let scans: Vec<FileScan> = files.iter().map(scan).collect();
        Finding::rendered(&per_file(&scans))
    }

    /// What the `early-return` rule finds in one file.
    fn early(src: &str) -> Vec<String> {
        let scans = [scan::scan_source("src/thing.rs", src)];
        let [scan] = &scans;
        Finding::rendered(&early_returns(scan, &asserting_helpers(&scans)))
    }

    #[test]
    fn a_test_that_returns_before_its_check_passes_unchecked() {
        let said = |test: u32, line: u32| {
            format!(
                "src/thing.rs:{test}: early-return: `reads_a_file` returns on line {line} before it \
                 asserts anything, so it passes without a check: fail instead, or drop the return and \
                 mark the test `#[ignore = \"why\"]`"
            )
        };
        let skips = "#[test]\nfn reads_a_file() {\n    if !ready() {\n        return;\n    }\n    \
                     assert!(read());\n}\n";
        assert_eq!(early(skips), [said(1, 4)]);
        // The rule reads on past a test that has no return.
        let second = format!("#[test]\nfn plain() {{ assert!(r()); }}\n{skips}");
        assert_eq!(early(&second), [said(3, 6)]);
        let quits = "#[test]\nfn reads_a_file() -> R {\n    let Some(x) = ready() else { return \
                     Ok(()) };\n    assert!(x);\n    Ok(())\n}\n";
        assert_eq!(early(quits), [said(1, 3)]);
        let ends = "#[test]\nfn reads_a_file() {\n    let x = match ready() {\n        Some(x) => \
                    x,\n        None => return\n    };\n    assert!(x);\n}\n";
        assert_eq!(early(ends), [said(1, 5)]);
    }

    #[test]
    fn a_return_after_a_check_or_outside_the_test_is_no_early_return() {
        let src = "#[test] fn a() { assert!(r()); if d() { return; } assert!(r()); }\n\
                   #[test] fn b() { let f = || { return; }; fn s() { return; } assert!(r()); }\n\
                   #[test] fn c() { block_on(async move { return; }); assert!(r()); }\n\
                   #[test] fn e() { if d() { return; } r(); }\n\
                   #[test] fn f() { if d() { return Err(e); } assert!(r()); }\n\
                   #[test] fn g() { // test-lint: allow(early-return) optional\n\
                   if d() { return; } assert!(r()); }\n\
                   #[test] fn h() { r().unwrap(); if d() { return; } assert!(r()); }\n";
        assert_eq!(early(src), [""; 0]);
    }

    /// What a test named `reads_a_file` with this attribute block and body breaks.
    fn broken(attrs: &str, body: &str) -> Vec<String> {
        found(&format!("{attrs}\nfn reads_a_file() {{ {body} }}\n"))
    }

    #[test]
    fn a_test_that_only_checks_that_nothing_failed_asserts_nothing() {
        let src = "#[tokio::test]\nasync fn pushes_and_pulls() -> R { push().await?; Ok(()) }\n";
        let expected = "src/thing.rs:1: no-assertion: `pushes_and_pulls` asserts nothing";
        assert_eq!(found(src), [expected]);
    }

    #[test]
    fn a_should_panic_that_names_its_panic_is_the_test_s_assertion() {
        let test = "fn join_needs_the_input_length() { join(&[]); }\n";
        let named = format!("#[test]\n#[should_panic(expected = \"the input length\")]\n{test}");
        assert_eq!(found(&named), [""; 0]);
        let bare = found(&format!("#[test]\n#[should_panic]\n{test}"));
        let silent = "src/thing.rs:1: no-assertion: `join_needs_the_input_length` asserts nothing";
        assert!(bare.iter().any(|line| line == silent), "{bare:?}");
    }

    #[test]
    fn a_test_with_generated_arguments_claims_that_no_input_panics() {
        let property = "proptest! {\n#[test]\nfn decode_never_panics(bytes in any::<Vec<u8>>()) \
                        {\n    let _ = decode(&bytes);\n}\n}\n";
        assert_eq!(found(property), [""; 0]);
        let case = "#[rstest]\n#[case(1)]\nfn decode_takes_a_case(#[case] within: u8) {\n    \
                    for it in 0..within { decode(it); }\n}\n";
        let expected = "src/thing.rs:1: no-assertion: `decode_takes_a_case` asserts nothing";
        assert_eq!(found(case), [expected]);
    }

    /// Each shape that can fail a test is an assertion, and an assertion the code under test can
    /// change is no tautology: no body here breaks a rule.
    #[test]
    fn every_shape_that_can_fail_a_test_is_an_assertion_and_none_that_can_change_is_a_tautology() {
        let fails = "assert!(seen); assert_eq!(a, b); prop_assert!(seen); panic!(\"no\"); \
            unreachable!(); todo!(); unimplemented!(); verify!(seen); read().unwrap(); \
            read().unwrap_err(); read().expect(\"a file\"); command().debug_assert(); \
            started.assert(); require_some_interleaving(&S, \"x\", f); verify(seen); \
            must_fail(seen);";
        let changes = "assert_ne!(default_seed(), default_seed());|assert_eq!(v![1], v![1]);|\
            assert_eq!(key(&m(\"a\")), key(&m(\"b\")));|assert_eq!(a, b);|assert_eq!(a, );|\
            assert!(truth);|assert_eq!(true);|assert!(a, a);|check!(true); assert!(seen);|\
            let assert_eq = !(a, a); assert!(seen);|debug_assert_eq!(a, a);";
        for body in fails.split_inclusive(';').chain(changes.split('|')) {
            assert_eq!(broken("#[test]", body), [""; 0], "{body}");
        }
    }

    #[test]
    fn a_test_asserts_through_a_helper_of_the_test_code() {
        let says = "fn says(out: &str) { assert!(out.contains(\"x\")); }\n";
        let test = "#[test]\nfn reads_a_file() { says(&read()); }\n";
        let gated = format!("#[cfg(test)]\nmod tests {{\n{says}{test}}}\n");
        assert_eq!(found(&gated), [""; 0]);
        assert_eq!(
            found_in(&[("tests/it.rs", &format!("{says}{test}"))]),
            [""; 0]
        );
        asserts_apart(says, test);
    }

    /// Checks that a test in `tests/it.rs` asserts through `helper` in `tests/common/mod.rs`,
    /// whichever file comes first.
    fn asserts_apart(helper: &str, test: &str) {
        let (common, it) = (("tests/common/mod.rs", helper), ("tests/it.rs", test));
        assert_eq!(found_in(&[common, it]), [""; 0]);
        assert_eq!(found_in(&[it, common]), [""; 0]);
    }

    /// A helper asserts for the test that calls it or hands it whole to a runner; `f::<T>(x)` and
    /// `f(x)` are one call. Mutant: drop the turbofish case in `names_one`.
    #[test]
    fn a_helper_asserts_when_called_or_handed_on_whole_and_not_inside_a_larger_argument() {
        let says = "fn says(out: &str) { assert!(out.contains(\"x\")); }\n";
        let twin = "fn twin<M: Default + PartialEq>(x: M) { assert!(x == M::default()); }\n";
        let read = |helper: &str, body: &str| {
            let src = format!("{helper}#[test]\nfn reads_a_file() {{ {body} }}\n");
            found_in(&[("tests/it.rs", &src)])
        };
        let asserting = [
            (says, "run(says).await"),
            (says, "run(1, says, 2)"),
            (says, "run(says, 2)"),
            (twin, "twin(0_u8);"),
            (twin, "twin::<u8>(0);"),
            (twin, "twin::<Vec<Vec<u8>>>(Vec::new());"),
            (twin, "twin::<fn() -> u8>(f);"),
            (twin, "run(twin::<u8>);"),
            (twin, "run(1, twin::<u8>, 2);"),
        ];
        for (helper, body) in asserting {
            assert_eq!(read(helper, body), [""; 0], "{body}");
        }
        let expected = "tests/it.rs:2: no-assertion: `reads_a_file` asserts nothing";
        let silent = [
            (says, "run(&says)"),
            (says, "run(says.len())"),
            (says, "run(1, says.len(), 2)"),
            (says, "let says = 1;"),
            (twin, "twin::<u8>;"),
            (twin, "run(twin::<u8>.x);"),
            (twin, "twin::<(u8);"),
        ];
        for (helper, body) in silent {
            assert_eq!(read(helper, body), [expected], "{body}");
        }
    }

    #[test]
    fn a_helper_that_calls_a_helper_that_asserts_is_followed_to_the_end() {
        let chain = "pub fn outer() { inner() }\npub fn inner() { middle() }\npub fn middle() { unreachable!(\"no\") }\n";
        let test = "#[test]\nfn reads_a_file() { outer(); }\n";
        asserts_apart(chain, test);
    }

    #[test]
    fn a_function_that_is_no_asserting_helper_of_the_test_code_asserts_nothing() {
        let test = "#[test]\nfn reads_a_file() { says(&read()); }\n";
        for helper in [
            "fn says(out: &str) { out.parse::<u8>().unwrap(); }\n",
            "fn says(out: &str) { expect_text(out); }\n",
            "fn says(out: &str) { other(out) }\n",
            "fn says(out: &str) { let assert = out; drop(assert); }\n",
            "fn other(out: &str) { assert!(out.is_empty()); }\n",
            "fn other() { let says = 1; assert_eq!(says, 1); }\n",
        ] {
            let expected = "tests/it.rs:2: no-assertion: `reads_a_file` asserts nothing";
            let src = format!("{helper}{test}");
            assert_eq!(found_in(&[("tests/it.rs", &src)]), [expected], "{helper}");
        }
        let says = "fn says(out: &str) { assert!(out.contains(\"x\")); }\n";
        let production = format!("{says}{test}");
        let expected = "src/thing.rs:2: no-assertion: `reads_a_file` asserts nothing";
        assert_eq!(found(&production), [expected]);
    }

    #[test]
    fn a_word_that_only_looks_like_an_assertion_is_not_one() {
        let bodies = "let s = \"assert!(seen)\"; drop(s);|read()?;|read().unwrap_or(1);|\
            let unwrap = 1; let expect = unwrap;|panic(seen);|let assert = [1]; run(assert);|\
            let todo = 1; if todo != 2 { run(); }";
        for body in bodies.split('|') {
            let expected = "src/thing.rs:1: no-assertion: `reads_a_file` asserts nothing";
            assert_eq!(broken("#[test]", body), [expected], "{body}");
        }
    }

    #[test]
    fn an_assertion_that_cannot_fail_is_reported_with_its_text() {
        let shape = |body: &str| {
            let said = broken("#[test]", body).join("\n");
            let shape = said
                .strip_prefix("src/thing.rs:1: tautological-assertion: `reads_a_file` contains ");
            shape.map(str::to_string).unwrap_or(said)
        };
        assert_eq!(shape("assert!(true);"), "`assert!(true)`");
        assert_eq!(shape("assert!( !false );"), "`assert!(!false)`");
        assert_eq!(shape("assert_eq!(seen, seen);"), "`assert_eq!(seen, seen)`");
        assert_eq!(
            shape("assert_ne![a.b, a.b, \"why\"];"),
            "`assert_ne!(a.b, a.b, \"why\")`"
        );
        assert_eq!(
            shape("assert!(seen); assert_eq!(a, a);"),
            "`assert_eq!(a, a)`"
        );
    }

    #[test]
    fn a_skip_must_say_why() {
        let skip = |attr: &str| broken(&format!("#[test]\n{attr}"), "assert!(seen);").join("\n");
        let bare =
            "src/thing.rs:1: ignore-without-reason: `reads_a_file` is #[ignore] with no reason";
        let empty = "src/thing.rs:1: ignore-without-reason: `reads_a_file` is #[ignore] with an empty reason";
        assert_eq!(skip("#[ignore]"), bare);
        assert_eq!(skip("#[ignore = \"\"]"), empty);
        assert_eq!(skip("#[ignore = \"  \"]"), empty);
        assert_eq!(skip("#[ignore = \"needs a bucket\"]\n#[ignore]"), bare);
        assert_eq!(skip("#[ignore = \"needs a bucket\"]"), "");
        assert_eq!(skip("#[ignored]"), "");
        assert_eq!(skip("/// #[ignore]"), "");
    }

    #[test]
    fn a_should_panic_must_name_the_panic_it_expects() {
        let panics = |attr: &str| broken(&format!("{attr}\n#[test]"), "run().unwrap();").join("\n");
        let any = "src/thing.rs:1: should-panic-without-expected: `reads_a_file` accepts any panic, including its own setup's";
        assert_eq!(panics("#[should_panic]"), any);
        assert_eq!(panics("#[should_panic(expected = \"\")]"), any);
        assert_eq!(panics("#[should_panic(expected = \"out of range\")]"), "");
        assert_eq!(panics("#[should_panic = \"out of range\"]"), "");
    }

    #[test]
    fn a_name_that_states_no_claim_is_a_placeholder_or_one_word() {
        let named = |name: &str| {
            let said = found(&format!("#[test]\nfn {name}() {{ assert!(seen); }}\n")).join("\n");
            said.replace("src/thing.rs:1: ", "")
        };
        assert_eq!(
            named("it_works"),
            "placeholder-test-name: `it_works` names no behaviour"
        );
        assert_eq!(
            named("test_1"),
            "placeholder-test-name: `test_1` names no behaviour"
        );
        assert_eq!(
            named("test_basic"),
            "placeholder-test-name: `test_basic` names no behaviour"
        );
        assert_eq!(
            named("smoke_test"),
            "placeholder-test-name: `smoke_test` names no behaviour"
        );
        let one = "one-word-test-name: `test_read` is one word — state what it proves";
        assert_eq!(named("test_read"), one);
        let bare = "one-word-test-name: `__roundtrip_` is one word — state what it proves";
        assert_eq!(named("__roundtrip_"), bare);
        assert_eq!(named("reads_file"), "");
        assert_eq!(named("test_reads_a_file_test"), "");
    }

    #[test]
    fn a_call_that_leaves_the_run_directory_is_named() {
        const SAID: &str = "src/thing.rs:1: escapes-the-run-dir: `reads_a_file` calls ";
        let said = |body: &str| broken("#[test]", &format!("{body} assert!(seen);")).join("\n");
        let calls = |body: &str| said(body).replace(SAID, "");
        assert_eq!(calls("let d = std::env::temp_dir();"), "`env::temp_dir()`");
        let moved = "std::env::set_current_dir(&d).unwrap();";
        assert_eq!(calls(moved), "`set_current_dir()`");
        let first = "dirs::home_dir(); env::temp_dir();";
        assert_eq!(calls(first), "`env::temp_dir()`");
        assert_eq!(calls("dirs::data_dir();"), "`dirs::data_dir()`");
        assert_eq!(calls("dirs::config_dir();"), "`dirs::config_dir()`");
        let owned = "let d = scratch.temp_dir();|let d = mine::temp_dir();|\
            let d = env::temp_dir;|let home_dir = dirs::home_dir;|let s = \"env::temp_dir()\";";
        for body in owned.split('|') {
            assert_eq!(calls(body), "", "{body}");
        }
    }

    #[test]
    fn a_waiver_with_a_reason_silences_its_rule_and_no_other() {
        let waived = "#[test]\n// test-lint: allow(no-assertion) — compiling is the claim\nfn it_works() { run(); }\n";
        let expected = "src/thing.rs:1: placeholder-test-name: `it_works` names no behaviour";
        assert_eq!(found(waived), [expected]);
    }

    #[test]
    fn a_waiver_with_no_reason_silences_nothing_and_is_a_finding() {
        let src = "#[test]\nfn reads_a_file() {\n    run(); // test-lint: allow(no-assertion)\n}\n";
        let expected = [
            "src/thing.rs:1: no-assertion: `reads_a_file` asserts nothing",
            "src/thing.rs:3: waiver-without-reason: `test-lint: allow(no-assertion)` states no reason",
        ];
        assert_eq!(found(src), expected);
    }

    #[test]
    fn two_tests_with_one_name_each_name_the_other() {
        let scan = |file: &str, src: &str| scan::scan_source(file, src);
        let scans = [
            scan(
                "tests/a.rs",
                "#[test]\nfn round_trips() {}\n#[test]\nfn alone() {}\n",
            ),
            scan(
                "tests/b.rs",
                "\n#[test]\nfn round_trips() {}\nmod m {\n#[test]\nfn round_trips() {}\n}\n",
            ),
            scan(
                "tests/c.rs",
                "#[test]\n// test-lint: allow(ambiguous-test-name) — one per backend\nfn round_trips() {}\n",
            ),
            scan("tests/d.rs", "#[test]\nfn round_trips() {}\n"),
            scan("tests/e.rs", "#[test]\nfn round_trips() {}\n"),
        ];
        let twins = ambiguous_names(&scans);
        let lines: Vec<String> = twins.iter().flat_map(Finding::lines).collect();
        let message =
            "ambiguous-test-name: `round_trips` is the failure line of 5 tests in this tree";
        let expected = [
            format!("tests/a.rs:1: {message}"),
            "  same name: tests/b.rs:2".to_string(),
            "  same name: tests/c.rs:1".to_string(),
            "  same name: tests/d.rs:1".to_string(),
            format!("tests/b.rs:2: {message}"),
            "  same name: tests/a.rs:1".to_string(),
            "  same name: tests/c.rs:1".to_string(),
            "  same name: tests/d.rs:1".to_string(),
            format!("tests/d.rs:1: {message}"),
            "  same name: tests/a.rs:1".to_string(),
            "  same name: tests/b.rs:2".to_string(),
            "  same name: tests/c.rs:1".to_string(),
            format!("tests/e.rs:1: {message}"),
            "  same name: tests/a.rs:1".to_string(),
            "  same name: tests/b.rs:2".to_string(),
            "  same name: tests/c.rs:1".to_string(),
        ];
        assert_eq!(lines, expected);
    }

    #[test]
    fn a_failure_line_is_shared_only_at_one_module_path_in_two_files() {
        const T: &str = "#[test]\nfn t() {}\n";
        type Src<'a> = (&'a str, &'a str);
        let scan = |(file, src): Src<'_>| scan::scan_source(file, src);
        let shared = |a: Src<'_>, b: Src<'_>| !ambiguous_names(&[scan(a), scan(b)]).is_empty();
        let files = |a: &str, b: &str| shared((a, T), (b, T));
        assert!(files("a/src/s3.rs", "b/src/s3.rs"));
        assert!(files("a/src/s3/mod.rs", "b/src/s3.rs"));
        assert!(files("a/src/lib.rs", "b/src/main.rs"));
        assert!(files("tests/a.rs", "tests/b/main.rs"));
        assert!(files("tests/a/help.rs", "benches/b/help.rs"));
        assert!(!files("src/s3.rs", "src/gcs.rs"));
        assert!(!files("x/a.rs", "y/a.rs"));
        assert!(!files("a/src/s3.rs", "b/src/s3/v2.rs"));
        let inner = "mod m {\n#[test]\nfn t() {}\n}\nstruct S {}\n";
        assert!(shared(("src/m.rs", T), ("tests/a.rs", inner)));
        assert!(!shared(("src/lib.rs", T), ("tests/a.rs", inner)));
        let both = "#[test]\nfn t() {}\nmod m {\n#[test]\nfn t() {}\n}\n";
        assert!(shared(("src/lib.rs", T), ("tests/a.rs", both)));
        assert!(shared(("src/m.rs", T), ("tests/a.rs", both)));
        let twice = "#[cfg(unix)]\n#[test]\nfn t() {}\n#[cfg(windows)]\n#[test]\nfn t() {}\n";
        assert!(!shared(("src/lib.rs", twice), ("src/other.rs", "")));
    }

    #[test]
    fn a_harness_is_a_file_directly_in_a_script_directory_at_the_root() {
        for (shown, harness) in [
            ("bin/test", true),
            ("scripts/ci.sh", true),
            ("bin/lib/common.sh", false),
            ("src/bin/tool.rs", false),
            ("check.sh", false),
            ("tools/bin", false),
        ] {
            assert_eq!(is_harness(shown), harness, "{shown}");
        }
    }

    #[test]
    fn a_shell_script_that_pipes_without_pipefail_hides_a_failure() {
        for (script, advice) in [
            (
                "#!/usr/bin/env bash\ncargo test | tail -5\n",
                Some(NO_PIPEFAIL),
            ),
            ("#!/bin/zsh\ncargo test | tail -5\n", Some(NO_PIPEFAIL)),
            ("#!/bin/sh\ncargo build 2>&1 |\n  tail -5\n", Some(PLAIN_SH)),
            (
                "#!/usr/bin/env dash\ncargo test | tail -5\n",
                Some(PLAIN_SH),
            ),
            ("#!/bin/sh\nset -o pipefail\ncargo test | tail\n", None),
            ("#!/bin/bash\ncargo test\n", None),
            ("#!/bin/sh\n # a | b\ncargo test || exit 1\n", None),
            (
                "#!/bin/sh\ncase $1 in\n  x86_64 | amd64) a=1 ;;\nesac\n",
                None,
            ),
            (
                "#!/bin/sh\ncase $1 in\n  a | b) make | tail ;;\nesac\n",
                Some(PLAIN_SH),
            ),
            ("#!/bin/sh\nout=$(make | tail)\n", Some(PLAIN_SH)),
            ("#!/usr/bin/env python3\nprint(a | b)\n", None),
            ("cargo test | tail -5\n", None),
            ("bash\ncargo test | tail -5\n", None),
            ("", None),
        ] {
            assert_eq!(hidden_pipe(script), advice, "{script:?}");
        }
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_tree_is_judged_file_by_file_then_across_files_then_its_harnesses() {
        let piped = "#!/bin/bash\ncargo test | tail -5\n";
        let found = debt_in(
            "testlint-inspect",
            &[
                ("Cargo.toml", ""),
                ("src/lib.rs", "\n#[test]\nfn reads_a_file() { run(); }\n"),
                (
                    "tests/it.rs",
                    "#[test]\nfn reads_a_file() { assert!(seen); }\n#[test]\nfn it_works() { assert!(true); }\n",
                ),
                ("src/notes.rs", "fn broken( {\n"),
                ("tests/ui/pass.rs", "#[test]\nfn test() {}\n"),
                ("scripts/ci", piped),
                ("bin/check", piped),
                (
                    "bin/safe",
                    "#!/bin/bash\nset -o pipefail\ncargo test | tail -5\n",
                ),
                ("bin/deep/check", piped),
                ("check", piped),
                ("bin/plain", "#!/bin/sh\ncargo test | tail -5\n"),
                (
                    "scripts/dashed",
                    "#!/usr/bin/env dash\ncargo test | tail -5\n",
                ),
            ],
        );
        let pipe = "harness-without-pipefail: a pipe in this script hides a failed command: it does not `set -o pipefail`";
        let plain = "harness-without-pipefail: a pipe in this script hides a failed command, and its `sh` may not know `pipefail`: give it a bash shebang with `set -o pipefail`, or no pipe";
        let twin =
            "ambiguous-test-name: `reads_a_file` is the failure line of 2 tests in this tree";
        let expected = [
            format!("bin/check:1: {pipe}"),
            format!("bin/plain:1: {plain}"),
            format!("scripts/ci:1: {pipe}"),
            format!("scripts/dashed:1: {plain}"),
            format!("src/lib.rs:2: {twin}"),
            "src/lib.rs:2: no-assertion: `reads_a_file` asserts nothing".to_string(),
            format!("tests/it.rs:1: {twin}"),
            "tests/it.rs:3: placeholder-test-name: `it_works` names no behaviour".to_string(),
            "tests/it.rs:3: tautological-assertion: `it_works` contains `assert!(true)`"
                .to_string(),
        ];
        assert_eq!(found, expected);
    }

    /// The debt the gate finds in a tree of `files`, each finding rendered.
    fn debt_in(name: &str, files: &[(&str, &str)]) -> Vec<String> {
        Finding::rendered(&crate::gates::testing::inspected(name, inspect, files).debt)
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_helper_in_a_file_only_tests_build_asserts_for_the_tests_that_call_it() {
        let files = [
            ("Cargo.toml", ""),
            (
                "src/lib.rs",
                "#[cfg(all(test, feature = \"test\"))]\nmod contract;\nmod own;\n\
                 #[cfg(test)]\nmod tests;\n",
            ),
            (
                "src/contract/mod.rs",
                "pub fn paints_in(seen: bool) {\n    assert!(seen);\n}\n",
            ),
            (
                "src/own.rs",
                "#![cfg(test)]\npub fn says(seen: bool) {\n    assert!(seen);\n}\n",
            ),
            (
                "src/tests.rs",
                "#[test]\nfn the_title_is_large() { crate::contract::paints_in(large()); }\n\
                 #[test]\nfn the_lead_is_muted() { crate::own::says(muted()); }\n",
            ),
        ];
        assert_eq!(debt_in("testlint-gated-helper", &files), [""; 0]);
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_source_that_cannot_be_read_stops_the_gate_and_is_named() {
        let files = [("Cargo.toml", ""), ("src/lib.rs", "")];
        let ctx = crate::testdir::Held::tree("testlint-unread", &files);
        let err = crate::gates::testing::unreadable(&ctx, "src/lib.rs", inspect);
        assert!(err.starts_with("src/lib.rs: "), "{err}");
    }
}
