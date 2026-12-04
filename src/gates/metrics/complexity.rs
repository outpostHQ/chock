//! Cognitive complexity per function, by Campbell's rules: how hard code is to follow, not how many
//! paths run through it.

use crate::gates::rules::line_number;
use crate::project;
use crate::run::baseline::Keys;
use crate::run::baseline::Series;
use crate::run::report::{Detail, Place};
use crate::run::verdicts::Reads;
use crate::run::{Ctx, Details, Gate, Group, Kind, Measurement};
use std::path::{Path, PathBuf};
use syn::spanned::Spanned;
use syn::visit::Visit;
use syn::{Attribute, Block, Expr, Signature, Stmt};

mod scorer;
use scorer::Scorer;

/// Score past which a function is hard to follow; splitting it into helpers only hides the number.
pub const HARD_TO_FOLLOW: u32 = 15;

/// Skipped beyond the tree-wide list: vendored code, fixtures, and targets that never ship.
const ALSO_SKIPPED: [&str; 5] = ["vendor", "fixtures", "tests", "examples", "benches"];

pub(crate) fn skipped(name: &str) -> bool {
    project::SKIPPED.contains(&name) || ALSO_SKIPPED.contains(&name)
}

/// The `complexity` gate: the cognitive complexity score of each function.
pub const GATE: Gate = Gate::new(
    "complexity",
    Group::Quality,
    Kind::AnnotatedRatchet {
        measure,
        keys: Keys::Items,
        unit: "cognitive",
    },
    "no function is harder to follow than the baseline records",
)
.reading(Reads::tree("complexity-v1"));

/// One function and its score. `line` is for navigation and stays out of the baseline key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Function {
    /// Where the function lives, as reports show the path.
    pub file: String,
    /// What the source calls the function.
    pub name: String,
    /// Where the function starts, counted from 1.
    pub line: u32,
    /// The cognitive complexity, which the ratchet holds.
    pub score: u32,
    /// The top-level statement that costs the most, where any costs anything.
    pub costliest: Option<Costliest>,
}

/// A top-level statement of a function and what it adds to the function's score.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Costliest {
    /// Where the statement starts, counted from 1.
    pub line: u32,
    /// Where the statement ends, counted from 1.
    pub last: u32,
    /// What the statement adds to the function's score.
    pub score: u32,
    /// What the statement is, such as `match`, in the words a fix line uses.
    pub what: &'static str,
}

/// Every function over the bar, keyed `file#name`; one that drops under it leaves the series.
fn measure(ctx: &Ctx) -> Result<Measurement, String> {
    let mut series = Series::new();
    let mut details = Details::new();
    let (paths, crates) = walked(ctx)?;
    for path in paths {
        let shown = project::relative(&ctx.root, &path);
        let source = std::fs::read_to_string(&path).map_err(|e| format!("reading {shown}: {e}"))?;
        let scored = match functions(&source, &shown) {
            Ok(found) => found,
            Err(_) if !super::prodlines::compiled_whole(&ctx.root, &shown, &crates) => continue,
            Err(why) => return Err(format!("{shown}:{why}")),
        };
        keep_over_bar(scored, &mut series, &mut details);
    }
    Ok(Measurement::detailed(series, details))
}

/// Each of one file's functions over the bar, with its detail.
fn keep_over_bar(scored: Vec<Function>, series: &mut Series, details: &mut Details) {
    for found in scored {
        if found.score <= HARD_TO_FOLLOW {
            continue;
        }
        let key = format!("{}#{}", found.file, found.name);
        // Two functions under one key: the detail goes with the number kept, the worse one.
        let worse = (series.get(&key)).is_none_or(|held| u64::from(found.score) > held);
        keep_worst(series, &key, u64::from(found.score));
        if worse {
            details.insert(key, detail(&found));
        }
    }
}

/// A statement that holds at least a quarter of its function's score is where a repair starts;
/// below that the cost is spread.
const CONCENTRATED: u32 = 4;

fn detail(found: &Function) -> Detail {
    let concentrated = found
        .costliest
        .as_ref()
        .filter(|cost| cost.score.saturating_mul(CONCENTRATED) >= found.score);
    let places = concentrated
        .iter()
        .map(|cost| {
            Place::at("costs most", &found.file, cost.line)
                .through(cost.last)
                .item(cost.what)
        })
        .collect();
    let fix = match concentrated {
        Some(cost) => format!(
            "flatten this {} ({} of {}) with early returns, or move it into a named function; \
             what stays scores about {}",
            cost.what,
            cost.score,
            found.score,
            found.score.saturating_sub(cost.score)
        ),
        None => format!(
            "no one statement costs a quarter of the {}; split the function where its steps change",
            found.score
        ),
    };
    Detail {
        line: Some(found.line),
        places,
        fix: Some(fix),
    }
}

/// Keeps the higher value under `key`, since two functions in one file can share a name.
pub(crate) fn keep_worst(series: &mut Series, key: &str, value: u64) {
    let worst = series.get(key).unwrap_or(0).max(value);
    series.set(key, worst);
}

/// Every Rust file under the root, sorted, and the crate directories they sit in. A directory it
/// cannot read is an error, not a partial result.
fn walked(ctx: &Ctx) -> Result<(Vec<PathBuf>, Vec<String>), String> {
    let root = &ctx.root;
    let found = project::walked(&ctx.listing, root, &|name| !skipped(name), &|name, _| {
        Path::new(name).extension().is_some_and(|ext| ext == "rs") || name == project::MANIFEST
    })?;
    let crates = found
        .iter()
        .filter_map(|path| project::crate_dir(&project::relative(root, path)))
        .collect();
    let rust = found
        .into_iter()
        .filter(|path| path.extension().is_some_and(|e| e == "rs"))
        .collect();
    Ok((rust, crates))
}

/// Every named function in `source`, scored. `file` is only a label; an `Err` reads `line: reason`
/// for the caller to prefix with the path.
/// # Errors
/// When `source` does not parse as Rust.
pub fn functions(source: &str, file: &str) -> Result<Vec<Function>, String> {
    let parsed = syn::parse_file(source)
        .map_err(|e| format!("{}: {e}", line_number(e.span().start().line)))?;
    Ok(bodies(&parsed, &|_| false)
        .into_iter()
        .map(|found| Function {
            file: file.to_string(),
            score: score(&found),
            costliest: costliest(&found),
            name: found.name,
            line: found.line,
        })
        .collect())
}

/// One function and its body. A function defined inside another is measured as part of its host.
pub(crate) struct Body<'ast> {
    /// What the source calls the function.
    pub(crate) name: String,
    /// Where the function starts, counted from 1.
    pub(crate) line: u32,
    /// The statements that the gates measure.
    pub(crate) block: &'ast Block,
    /// Declared in an `impl` or a trait, where a bare call of its own name is some other function.
    pub(crate) method: bool,
    /// The parameters and return type, as written.
    pub(crate) sig: &'ast Signature,
    /// The attributes written on the function.
    pub(crate) attrs: &'ast [Attribute],
}

/// Every function in a parsed file, outside modules whose attributes `skip` names. `nesting` and
/// `duplication` share this list, so all three gates see the same shapes.
#[must_use]
pub(crate) fn bodies<'ast>(
    file: &'ast syn::File,
    skip: &dyn Fn(&[Attribute]) -> bool,
) -> Vec<Body<'ast>> {
    let mut collector = Collector {
        found: Vec::new(),
        skip,
    };
    collector.visit_file(file);
    collector.found
}

/// Whether a body is a free function or a method, which recurse in different ways.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    /// A function outside any `impl` or trait.
    Free,
    /// A function in an `impl` or a trait.
    Method,
}

struct Collector<'ast, 'a> {
    found: Vec<Body<'ast>>,
    skip: &'a dyn Fn(&[Attribute]) -> bool,
}

impl<'ast> Collector<'ast, '_> {
    fn take(
        &mut self,
        sig: &'ast Signature,
        attrs: &'ast [Attribute],
        block: &'ast Block,
        form: Form,
    ) {
        self.found.push(Body {
            name: sig.ident.to_string(),
            line: line_number(sig.ident.span().start().line),
            block,
            method: form == Form::Method,
            sig,
            attrs,
        });
    }
}

impl<'ast> Visit<'ast> for Collector<'ast, '_> {
    fn visit_item_mod(&mut self, node: &'ast syn::ItemMod) {
        let skip = self.skip;
        super::prodlines::visit_mod_unless(self, node, skip);
    }

    crate::gates::rules::visit_each!(
        [
            visit_item_fn(ItemFn) as form = Form::Free,
            visit_impl_item_fn(ImplItemFn) as form = Form::Method,
        ],
        |me, node, _| me.take(&node.sig, &node.attrs, &node.block, form)
    );

    fn visit_trait_item_fn(&mut self, node: &'ast syn::TraitItemFn) {
        if let Some(body) = &node.default {
            self.take(&node.sig, &node.attrs, body, Form::Method);
        }
    }
}

fn score(found: &Body<'_>) -> u32 {
    let mut scorer = Scorer::of(found);
    scorer.visit_block(found.block);
    scorer.score.saturating_add(u32::from(scorer.recursive))
}

/// The top-level statement that adds the most, the first of equals; `None` where none adds any.
fn costliest(found: &Body<'_>) -> Option<Costliest> {
    let mut best: Option<Costliest> = None;
    for stmt in &found.block.stmts {
        let mut scorer = Scorer::of(found);
        scorer.visit_stmt(stmt);
        if scorer.score > best.as_ref().map_or(0, |held| held.score) {
            let span = stmt.span();
            best = Some(Costliest {
                line: line_number(span.start().line),
                last: line_number(span.end().line),
                score: scorer.score,
                what: what(stmt),
            });
        }
    }
    best
}

/// A statement named the way a fix line says it.
fn what(stmt: &Stmt) -> &'static str {
    match stmt {
        Stmt::Expr(Expr::Match(_), _) => "`match`",
        Stmt::Expr(Expr::If(_), _) => "`if`",
        Stmt::Expr(Expr::ForLoop(_), _) => "`for` loop",
        Stmt::Expr(Expr::While(_), _) => "`while` loop",
        Stmt::Expr(Expr::Loop(_), _) => "`loop`",
        Stmt::Local(_) => "`let`",
        Stmt::Expr(..) | Stmt::Item(_) | Stmt::Macro(_) => "statement",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::baseline::Keys;
    use crate::testdir::tree;

    fn scored(source: &str) -> u32 {
        functions(source, "t.rs").unwrap().first().unwrap().score
    }

    #[test]
    fn a_key_keeps_its_worst_function_and_its_detail_and_one_at_the_bar_is_left_out() {
        let function = |name: &str, line: u32, score: u32| Function {
            file: "t.rs".to_string(),
            name: name.to_string(),
            line,
            score,
            costliest: None,
        };
        let scored = vec![
            function("f", 1, 20),
            function("f", 9, 30),
            function("f", 20, 18),
            function("g", 40, 15),
        ];
        let (mut series, mut details) = (Series::new(), Details::new());
        keep_over_bar(scored, &mut series, &mut details);
        assert_eq!(
            (series.get("t.rs#f"), series.get("t.rs#g")),
            (Some(30), None)
        );
        assert_eq!(details.get("t.rs#f").unwrap().line, Some(9));
    }

    fn names(source: &str) -> Vec<String> {
        functions(source, "t.rs")
            .unwrap()
            .into_iter()
            .map(|f| f.name)
            .collect()
    }

    /// A function of `count` flat `if`s, which scores exactly `count`.
    fn with_ifs(name: &str, count: usize) -> String {
        let body = "if a { g(); } ".repeat(count);
        format!("fn {name}(a: bool) {{ {body} }}")
    }

    #[test]
    fn straight_line_code_scores_nothing_however_long_it_runs() {
        let source = "fn f() { let a = 1; let b = a + 2; let c = b * 3; println!(\"{c}\"); }";
        assert_eq!(scored(source), 0);
    }

    #[test]
    fn the_question_mark_and_an_early_return_cost_nothing() {
        let source = "fn f(a: Option<u8>) -> Option<u8> { let b = a?; return Some(b); }";
        assert_eq!(scored(source), 0);
    }

    #[test]
    fn a_single_if_costs_one_and_the_helper_scores_what_it_claims() {
        assert_eq!(scored(&with_ifs("f", 1)), 1);
        assert_eq!(scored(&with_ifs("f", 16)), 16);
    }

    #[test]
    fn a_nested_if_scores_higher_than_the_same_if_at_the_top_level() {
        let flat = "fn f(a: bool, b: bool) { if a { g(); } if b { h(); } }";
        let nested = "fn f(a: bool, b: bool) { if a { if b { h(); } } }";
        assert_eq!(scored(flat), 2);
        assert_eq!(scored(nested), 3);
    }

    #[test]
    fn each_level_of_nesting_costs_one_more_than_the_level_above_it() {
        let source = "fn f(a: bool) { for i in a { while a { if a { g(); } } } }";
        assert_eq!(scored(source), 6);
    }

    #[test]
    fn an_else_if_chain_costs_one_each_and_takes_no_nesting_increment() {
        let source = "fn f(a: bool, b: bool) { if a { g(); } else if b { h(); } else { i(); } }";
        assert_eq!(scored(source), 3);
    }

    #[test]
    fn an_else_inside_a_loop_still_costs_only_one_while_its_if_pays_the_level() {
        let source = "fn f(a: bool) { for i in a { if a { g(); } else { h(); } } }";
        assert_eq!(scored(source), 4);
    }

    #[test]
    fn a_run_of_the_same_operator_counts_once_however_long_it_is() {
        let source = "fn f(a: bool) { if a && a && a && a { g(); } }";
        assert_eq!(scored(source), 2);
    }

    #[test]
    fn a_change_of_operator_starts_a_new_run() {
        let source = "fn f(a: bool, b: bool) { if a && b || a || b && a { g(); } }";
        assert_eq!(scored(source), 4);
    }

    #[test]
    fn a_parenthesised_group_is_a_run_of_its_own() {
        let source = "fn f(a: bool, b: bool) { if a && (b || a) && b { g(); } }";
        assert_eq!(scored(source), 3);
    }

    #[test]
    fn a_boolean_run_takes_no_nesting_increment_of_its_own() {
        let source = "fn f(a: bool) { if a { if a && a { g(); } } }";
        assert_eq!(scored(source), 4);
    }

    #[test]
    fn a_match_costs_one_however_many_arms_it_has() {
        let source = "fn f(n: u8) -> u8 { match n { 0 => 1, 1 => 2, 2 => 3, _ => 0 } }";
        assert_eq!(scored(source), 1);
    }

    #[test]
    fn a_match_inside_a_loop_pays_for_the_level_it_sits_at() {
        let source = "fn f(a: bool) { for n in a { match n { 0 => g(), _ => h() } } }";
        assert_eq!(scored(source), 3);
    }

    #[test]
    fn every_loop_form_costs_the_same() {
        assert_eq!(scored("fn f(a: bool) { for i in a { g(); } }"), 1);
        assert_eq!(scored("fn f(a: bool) { while a { g(); } }"), 1);
        assert_eq!(scored("fn f() { loop { g(); } }"), 1);
        assert_eq!(
            scored("fn f(a: Option<u8>) { while let Some(b) = a { g(b); } }"),
            1
        );
    }

    #[test]
    fn if_let_is_an_if_like_any_other() {
        let source = "fn f(a: Option<u8>) { if let Some(b) = a { g(b); } else { h(); } }";
        assert_eq!(scored(source), 2);
    }

    #[test]
    fn a_closure_deepens_the_nesting_for_what_is_inside_it() {
        let outside = "fn f(a: bool) { if a { g(); } }";
        let inside = "fn f(a: bool) { let c = |x: bool| { if x { g(); } }; c(a); }";
        assert_eq!(scored(outside), 1);
        assert_eq!(scored(inside), 2);
    }

    #[test]
    fn a_function_or_an_impl_method_defined_inside_another_is_scored_into_its_host() {
        for source in [
            "fn f() { struct S; impl S { fn m(&self, b: bool) { if b { h(); } } } }",
            "fn f(a: bool) { fn g(b: bool) { if b { h(); } } g(a); }",
        ] {
            assert_eq!(names(source), ["f"], "{source}");
            assert_eq!(scored(source), 2, "{source}");
        }
    }

    #[test]
    fn a_method_is_found_by_its_own_name_and_a_trait_method_needs_a_body() {
        let source = "struct S; impl S { fn m(&self, a: bool) { if a { g(); } } }";
        assert_eq!(names(source), vec!["m".to_string()]);
        assert_eq!(scored(source), 1);
        let tr = "trait T { fn bare(&self); fn full(&self, a: bool) { if a { g(); } } }";
        assert_eq!(names(tr), vec!["full".to_string()]);
    }

    #[test]
    fn a_function_records_the_line_its_name_is_on() {
        let source = "\n\n// a comment\nfn f() {}\n";
        assert_eq!(functions(source, "t.rs").unwrap().first().unwrap().line, 4);
    }

    #[test]
    fn a_tangled_function_scores_what_its_parts_add_up_to() {
        let source = "
fn f(a: bool, b: Option<u8>) {
    for x in a {
        if a && b {
            match x {
                0 => g(),
                _ => {
                    while a {
                        h();
                    }
                }
            }
        } else {
            i();
        }
    }
}";
        assert_eq!(scored(source), 12);
    }

    #[test]
    fn a_jump_to_a_label_costs_one_and_an_unlabelled_one_costs_nothing() {
        assert_eq!(scored("fn f() { loop { break; } }"), 1);
        assert_eq!(scored("fn f() { 'outer: loop { break 'outer; } }"), 2);
        assert_eq!(
            scored("fn f(v: &[u8]) { 'outer: for x in v { if *x == 0 { continue 'outer; } } }"),
            4
        );
    }

    #[test]
    fn recursion_costs_one_however_many_times_the_function_calls_itself() {
        assert_eq!(
            scored("fn f(n: u32) -> u32 { if n == 0 { 0 } else { f(n - 1) + f(n - 1) } }"),
            3
        );
        assert_eq!(scored("fn g(n: u32) -> u32 { h(n) }"), 0);
    }

    #[test]
    fn a_method_recurses_through_self_and_a_bare_call_of_its_name_is_another_function() {
        assert_eq!(scored("impl S { fn walk(&self) { self.walk() } }"), 1);
        assert_eq!(scored("impl S { fn build() { Self::build() } }"), 1);
        assert_eq!(scored("trait T { fn walk(&self) { self.walk() } }"), 1);
        assert_eq!(scored("impl S { fn parse(&self) { parse(1) } }"), 0);
        assert_eq!(
            scored("impl S { fn walk(&self, o: &S) { o.walk_other() } }"),
            0
        );
    }

    #[test]
    fn a_longer_path_or_a_call_through_a_value_is_not_recursion() {
        assert_eq!(scored("fn f() { crate::m::f() }"), 0);
        assert_eq!(scored("fn f(g: fn()) { (g)() }"), 0);
        assert_eq!(
            scored("impl S { fn walk(&self) { crate::S::walk(self) } }"),
            0
        );
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn only_a_function_over_the_bar_reaches_the_series_and_a_broken_file_stops_it() {
        let two = |first: (&str, usize), then: (&str, usize)| {
            format!(
                "{}\n{}",
                with_ifs(first.0, first.1),
                with_ifs(then.0, then.1)
            )
        };
        let over = with_ifs("over", 20);
        let hidden: Vec<String> = (project::SKIPPED.iter())
            .chain(ALSO_SKIPPED.iter())
            .chain([project::BUILD_DIR].iter())
            .map(|dir| format!("{dir}/hidden.rs"))
            .collect();
        let listed = (hidden.iter().map(String::as_str)).chain(["main.rs", "lib.rs", "b.rs"]);
        let cases: [crate::gates::metrics::TreeCase<'_>; 7] = [
            (
                "complexity-bar",
                vec![("src/a.rs", two(("over", 16), ("under", 15)))],
                &[("src/a.rs#over", 16)],
            ),
            // A function under the bar leaves the ones after it to be measured.
            (
                "complexity-after-quiet",
                vec![("src/a.rs", two(("quiet", 15), ("loud", 17)))],
                &[("src/a.rs#loud", 17)],
            ),
            // Two functions of the same name in one file keep the worst complexity.
            (
                "complexity-duplicate",
                vec![("src/a.rs", two(("parse", 18), ("parse", 25)))],
                &[("src/a.rs#parse", 25)],
            ),
            (
                "complexity-skipped",
                vec![
                    ("src/a.rs", over.clone()),
                    ("target/debug/build/a.rs", over.clone()),
                    ("tests/fixtures/a.rs", over),
                ],
                &[("src/a.rs#over", 20)],
            ),
            // A directory lists in no fixed order, so a skipped name can come before files to walk.
            (
                "complexity-skip-order",
                listed.map(|path| (path, with_ifs("loud", 17))).collect(),
                &[("b.rs#loud", 17), ("lib.rs#loud", 17), ("main.rs#loud", 17)],
            ),
            // A file cargo never compiles is passed over, even where the parser rejects it, and the
            // files after it are still read.
            (
                "complexity-corpus",
                vec![
                    ("Cargo.toml", String::new()),
                    ("src/lib.rs", with_ifs("deep", 20)),
                    ("assets/c_macros.rs", "%%HEADER%%\nfn f() {}\n".to_string()),
                ],
                &[("src/lib.rs#deep", 20)],
            ),
            (
                "complexity-clean",
                vec![("src/a.rs", "fn f() {}".to_string())],
                &[],
            ),
        ];
        crate::gates::metrics::each_tree_measures(measure, &cases, "src/lib.rs:1:");
    }

    #[test]
    fn the_statement_that_holds_most_of_the_score_is_the_place_to_start() {
        let source = "fn f(a: u32, b: bool) {
            let y = if b { 1 } else { 2 };
            for _ in 0..a {
                if a > y {
                    if b {
                        g();
                    }
                }
            }
        }";
        let found = functions(source, "t.rs").unwrap().remove(0);
        assert_eq!(found.score, 8);
        let told = detail(&found);
        assert_eq!(told.line, Some(1));
        let place = Place::at("costs most", "t.rs", 3)
            .through(9)
            .item("`for` loop");
        assert_eq!(told.places, [place]);
        assert_eq!(
            told.fix.as_deref(),
            Some(
                "flatten this `for` loop (6 of 8) with early returns, or move it into a named \
                 function; what stays scores about 2"
            )
        );
    }

    #[test]
    fn a_score_spread_thin_over_many_statements_names_no_one_of_them() {
        let found = functions(&with_ifs("flat", 20), "t.rs").unwrap().remove(0);
        let told = detail(&found);
        assert_eq!(told.places, []);
        assert_eq!(
            told.fix.as_deref(),
            Some(
                "no one statement costs a quarter of the 20; split the function where its steps change"
            )
        );
    }

    #[test]
    fn each_kind_of_statement_is_named_the_way_a_fix_line_says_it() {
        let item: syn::ItemFn = syn::parse_str(
            "fn f() { match a {} if a {} for x in y {} while a {} loop {} let a = 1; g(); }",
        )
        .unwrap();
        let named: Vec<&str> = item.block.stmts.iter().map(what).collect();
        assert_eq!(
            named,
            [
                "`match`",
                "`if`",
                "`for` loop",
                "`while` loop",
                "`loop`",
                "`let`",
                "statement"
            ]
        );
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn two_functions_under_one_key_keep_the_detail_of_the_worse() {
        let source = format!(
            "struct A; impl A {{ {} }} struct B; impl B {{ {} }} struct C; impl C {{ {} }}",
            with_ifs("deep", 18),
            with_ifs("deep", 20),
            with_ifs("deep", 16)
        );
        // A file before it that no crate compiles may fail to parse; the walk goes on past it.
        let dir = tree(
            "complexity-detail",
            &[("a.rs", "fn ("), ("src/a.rs", source.as_str())],
        );
        let read = measure(&Ctx::at(&dir)).unwrap();
        let told = crate::gates::testing::detail(&read, "src/a.rs#deep", 20);
        assert!(told.fix.unwrap().contains("of the 20;"));
    }

    #[test]
    fn the_gate_is_a_ratchet_over_items_counted_in_cognitive_points() {
        assert_eq!(GATE.name, "complexity");
        assert_eq!(crate::run::rerun(GATE.name), "chock run complexity");
        assert_eq!(GATE.kind.ratcheted(), Some((Keys::Items, "cognitive")));
    }
}
