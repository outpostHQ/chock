//! The lines a file could lose: functions that only pass their parameters on, and code repeated in
//! one shape, tests too. Shapes the source cannot settle are candidates; files a tool wrote are out.

mod constants;
mod repeats;
pub mod report;
mod shapes;
mod walk;

pub(crate) use repeats::{Resume, placeholders};
pub(crate) use walk::{forwarded, lone};

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{
    Attribute, Expr, ExprCall, ExprMethodCall, Ident, ItemEnum, ItemImpl, ItemStruct, Macro, Meta,
    Signature,
};

use crate::gates::metrics::prodlines::Code;
use crate::gates::metrics::{prodlines, splits};
use crate::gates::rules::line_of;
use crate::run::baseline::Keys;
use crate::run::baseline::Series;
use crate::run::report::{Detail, Finding, Place};
use crate::run::verdicts::Reads;
use crate::run::{Ctx, Gate, Group, Kind, Measurement};

/// The `lean` gate: the lines a file could lose to forwarders and repeated code.
pub const GATE: Gate = Gate::new(
    "lean",
    Group::Quality,
    Kind::AnnotatedRatchet {
        measure,
        keys: Keys::Items,
        unit: "removable line(s)",
    },
    "a file gains lines that a call past a forwarder, or one function, closure or table \
     for code repeated in one shape, in production code or in tests, would remove",
)
.reading(Reads::tree("lean-v2"));

/// A function that only passes its parameters on, and the call it makes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Forwarder {
    /// What the source calls the forwarding function.
    pub name: String,
    /// The function it hands its parameters to, as the call writes it.
    pub callee: String,
    /// Where the forwarder starts, counted from 1.
    pub line: u32,
    /// Where its closing brace stands, counted from 1.
    pub last: u32,
}

impl Forwarder {
    /// The forwarder as a place in `shown`, and the fix that removes it.
    fn shows(&self, shown: &str) -> Detail {
        let (name, callee) = (&self.name, &self.callee);
        Detail {
            line: None,
            places: vec![
                Place::at("forwards", shown, self.line)
                    .through(self.last)
                    .item(name),
            ],
            fix: Some(format!(
                "call `{callee}` where `{name}` is called, then remove `{name}`"
            )),
        }
    }
}

/// One file's forwarders, which count, and its candidates, which do not.
#[derive(Debug, Default)]
pub struct Read {
    /// The functions that only pass their parameters on.
    pub forwarders: Vec<Forwarder>,
    /// Shapes that the source alone cannot settle, shown but never counted.
    pub candidates: Vec<Finding>,
}

/// Every file read once: each production forwarder with its file, the candidates, the crate files
/// that do not parse, each production file's lines, each test file, and the corpus of all code.
#[derive(Debug, Default)]
struct Tree {
    forwarders: Vec<(Rc<str>, Forwarder)>,
    candidates: Vec<Finding>,
    unread: Vec<String>,
    lines: BTreeMap<String, u64>,
    tests: Vec<String>,
    corpus: repeats::Corpus,
    constants: constants::Constants,
}

fn read_tree(ctx: &Ctx) -> Result<Tree, String> {
    let words = splits::words_by_file(ctx)?;
    let mut tests: BTreeSet<PathBuf> = prodlines::sources(ctx)?.into_iter().collect();
    let (counted, unread) = prodlines::parsed(ctx)?;
    let mut tree = Tree {
        unread,
        ..Tree::default()
    };
    for (path, lines) in counted {
        tests.remove(&path);
        let Some((shown, src)) = source(ctx, &path)? else {
            continue;
        };
        let found = scan(&src, &shown, &splits::used_below(&words, &path));
        tree.candidates.extend(found.candidates);
        tree.corpus.add(&shown, &src, Code::Production);
        tree.constants.add(&shown, &src);
        let file: Rc<str> = Rc::from(shown.as_str());
        let here = found
            .forwarders
            .into_iter()
            .map(|it| (Rc::clone(&file), it));
        tree.forwarders.extend(here);
        tree.lines
            .insert(shown, u64::try_from(lines).unwrap_or(u64::MAX));
    }
    for path in tests {
        if let Some((shown, src)) = source(ctx, &path)? {
            tree.corpus.add(&shown, &src, Code::Test);
            tree.tests.push(shown);
        }
    }
    Ok(tree)
}

/// Every file's removable lines: each production forwarder's lines, and its part of what merging
/// each repeated group would remove. Each place shows a forwarder or a copy; candidates are notes.
fn measure(ctx: &Ctx) -> Result<Measurement, String> {
    let mut tree = read_tree(ctx)?;
    tree.candidates.extend(tree.constants.candidates());
    let mut read = Measurement::of(Series::new(), tree.candidates);
    read.unmeasured = tree.unread;
    let mut files = BTreeMap::new();
    for (shown, it) in &tree.forwarders {
        let lines = u64::from(it.last.saturating_add(1).saturating_sub(it.line));
        charge(&mut files, shown, lines, it.shows(shown));
    }
    for repeat in tree.corpus.repeats() {
        for (shown, lines) in repeat.by_file() {
            let shows = Detail {
                line: None,
                places: repeat.places(),
                fix: Some(repeat.fix()),
            };
            charge(&mut files, shown, lines, shows);
        }
    }
    for (shown, (lines, detail)) in files {
        read.series.set(&shown, lines);
        read.details.insert(shown, detail);
    }
    Ok(read)
}

/// A file's path as shown and its text, or `None` for a file a tool wrote.
fn source(ctx: &Ctx, path: &Path) -> Result<Option<(String, String)>, String> {
    let (shown, src) = prodlines::read_shown(&ctx.root, path)?;
    Ok((!generated(&shown, &src)).then_some((shown, src)))
}

/// Adds `lines` to a file's removable lines, and the places and fix that show them. The file's
/// line is its first place in that file, and a fix not given yet joins the fixes.
fn charge(files: &mut BTreeMap<String, (u64, Detail)>, shown: &str, lines: u64, added: Detail) {
    let (total, detail) = files.entry(shown.to_string()).or_default();
    *total = total.saturating_add(lines);
    let here = added.places.iter().find(|place| place.file == shown);
    detail.line = detail.line.or(here.map(|place| place.line));
    detail.places.extend(added.places);
    detail.fix = match (detail.fix.take(), added.fix) {
        (Some(given), Some(fix)) if !given.contains(&fix) => Some(format!("{given}; {fix}")),
        (given, fix) => given.or(fix),
    };
}

/// Whether a tool wrote the file: a part of its path is `generated`, or one of its first lines
/// says so.
fn generated(shown: &str, src: &str) -> bool {
    const SAID: [&str; 4] = [
        "@generated",
        "do not edit",
        "automatically generated",
        "auto-generated",
    ];
    let named = shown
        .split(['/', '\\', '.', '_', '-'])
        .any(|part| part == "generated");
    named
        || (src.lines().take(5)).any(|line| SAID.iter().any(|it| line.to_lowercase().contains(it)))
}

/// The forwarders and candidates among one file's production items. `below` says whether a file
/// below the module names a word; a file that does not parse, or only builds for tests, has neither.
pub fn scan(src: &str, shown: &str, below: &dyn Fn(&str) -> bool) -> Read {
    let Ok(mut file) = prodlines::parse_rust(src) else {
        return Read::default();
    };
    if prodlines::is_test_gated(&file.attrs) {
        return Read::default();
    }
    let mut uses = Uses::default();
    uses.visit_file(&file);
    let mut sites = Sites::default();
    sites.visit_file(&file);
    (sites.0.into_iter()).for_each(|(called, _)| bump(&mut uses.calls, called));
    prodlines::drop_gated(&mut file.items, &|it| prodlines::is_test_gated(&it.attrs));
    let mut lean = walk::Lean {
        shown,
        widths: src.lines().map(|line| line.chars().count()).collect(),
        uses: &uses,
        below,
        read: Read::default(),
    };
    lean.visit_file(&file);
    lean.read
}

/// How the file names each word: at all, as the callee of a call, and as a function it defines;
/// the types that implement each trait, and the structs and enums it defines.
#[derive(Debug, Default)]
struct Uses {
    words: HashMap<String, usize>,
    calls: HashMap<String, usize>,
    defs: HashMap<String, usize>,
    impls: HashMap<String, Vec<String>>,
    types: BTreeSet<String>,
}

fn bump(map: &mut HashMap<String, usize>, word: String) {
    let count = map.entry(word).or_default();
    *count = count.saturating_add(1);
}

impl<'ast> Visit<'ast> for Uses {
    fn visit_ident(&mut self, node: &'ast Ident) {
        bump(&mut self.words, node.to_string());
    }

    fn visit_signature(&mut self, node: &'ast Signature) {
        bump(&mut self.defs, node.ident.to_string());
        visit::visit_signature(self, node);
    }

    fn visit_item_impl(&mut self, node: &'ast ItemImpl) {
        if let Some((path, _)) = &node.trait_
            && let Some(last) = path.segments.last()
        {
            let ty = node.self_ty.span().source_text().unwrap_or_default();
            self.impls
                .entry(last.ident.to_string())
                .or_default()
                .push(ty);
        }
        visit::visit_item_impl(self, node);
    }

    fn visit_item_struct(&mut self, node: &'ast ItemStruct) {
        self.types.insert(node.ident.to_string());
        visit::visit_item_struct(self, node);
    }

    fn visit_item_enum(&mut self, node: &'ast ItemEnum) {
        self.types.insert(node.ident.to_string());
        visit::visit_item_enum(self, node);
    }

    fn visit_macro(&mut self, node: &'ast Macro) {
        let words = &mut self.words;
        splits::token_words(node.tokens.clone(), &mut |word| bump(words, word));
        visit::visit_macro(self, node);
    }

    fn visit_attribute(&mut self, node: &'ast Attribute) {
        if let Meta::List(list) = &node.meta {
            let words = &mut self.words;
            splits::token_words(list.tokens.clone(), &mut |word| bump(words, word));
        }
    }
}

/// The name and line of each call a file makes: a call through a path, or a method call.
#[derive(Default)]
pub(crate) struct Sites(pub(crate) Vec<(String, u32)>);

impl<'ast> Visit<'ast> for Sites {
    fn visit_expr_call(&mut self, node: &'ast ExprCall) {
        if let Expr::Path(path) = &*node.func
            && let Some(last) = path.path.segments.last()
        {
            self.0
                .push((last.ident.to_string(), line_of(last.ident.span())));
        }
        visit::visit_expr_call(self, node);
    }

    fn visit_expr_method_call(&mut self, node: &'ast ExprMethodCall) {
        self.0
            .push((node.method.to_string(), line_of(node.method.span())));
        visit::visit_expr_method_call(self, node);
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use super::*;
    use crate::gates::testing::detail;
    use crate::run::report::Grade;
    use crate::testdir::Held;

    fn read(src: &str) -> Read {
        scan(src, "src/a.rs", &|_| false)
    }

    fn forwarders(src: &str) -> Vec<String> {
        let line = |it: &Forwarder| format!("{} {} {}-{}", it.name, it.callee, it.line, it.last);
        read(src).forwarders.iter().map(line).collect()
    }

    fn candidates(src: &str) -> Vec<String> {
        said(&read(src))
    }

    /// Each candidate as `line: message`.
    fn said(read: &Read) -> Vec<String> {
        let line = |it: &Finding| format!("{}: {}", it.line.unwrap(), it.message);
        read.candidates.iter().map(line).collect()
    }

    /// The detail for `file`, once its count is checked to be `count` and its line to be `line`.
    fn told(read: &Measurement, file: &str, count: u64, line: u32) -> Detail {
        let told = detail(read, file, count);
        assert_eq!(told.line, Some(line), "{file}");
        told
    }

    /// A caller for each name, so a forwarder's only use is a call.
    fn called_once(names: &[&str]) -> String {
        let mut calls = String::new();
        for name in names {
            let _ = write!(calls, "{name}(1); ");
        }
        format!("pub fn entry() {{ {calls} }}\n")
    }

    #[test]
    fn a_function_that_passes_its_parameters_on_unchanged_is_a_forwarder() {
        let src = format!(
            "fn a(x: u8, y: u8) -> u8 {{\n    b(x, y)\n}}\nfn c(mut x: u8) {{ m::d(x) }}\n{}",
            "pub fn entry() { a(1, 2); c(3); }\n"
        );
        assert_eq!(forwarders(&src), ["a b 1-3", "c m::d 4-4"]);
    }

    #[test]
    fn a_method_that_passes_self_and_its_parameters_on_is_a_forwarder() {
        let src = "struct T;\nimpl T {\n    fn a(&self, x: u8) { self.b(x) }\n    \
                   fn c(&self) { Self::d(self) }\n    pub fn e(&self) { self.a(1); self.c(); }\n}\n";
        assert_eq!(forwarders(src), ["a self.b 3-3", "c Self::d 4-4"]);
    }

    /// A call that changes, reorders, adds or drops a parameter, and a method that calls on
    /// anything but `self` or calls itself, forwards nothing.
    #[test]
    fn a_call_that_changes_its_parameters_or_a_method_on_anything_but_self_forwards_nothing() {
        let free = [
            "fn a(x: u8, y: u8) { b(x + 1, y) }",
            "fn a(x: u8, y: u8) { b(y, x) }",
            "fn a(x: u8, y: u8) { b(x, y, 1) }",
            "fn a(x: u8, y: u8) { b(x) }",
            "fn a(x: u8, y: u8) { b::<u8>(x, y) }",
            "fn a(x: u8, y: u8) { <T>::b(x, y) }",
            "fn a(x: u8, y: u8) { a(x, y) }",
            "fn a(x: u8, y: u8) { (b)(x, y) }",
            "fn a(x: u8, y: u8) { b(x, y); }",
            "fn a(x: u8, y: u8) { let z = 1; b(x, y) }",
            "fn a() { b() }",
            "fn a((x, y): (u8, u8)) { b(x, y) }",
            "fn a(ref x: u8) { b(x) }",
            "fn a(x @ 1: u8) { b(x) }",
            "async fn a(x: u8) { b(x) }",
        ]
        .map(|body| format!("{body}\n{}", called_once(&["a"])));
        let methods = [
            "fn a(&self, x: u8) { other.b(x) }",
            "fn a(&self, x: u8) { self.a(x) }",
            "fn a(&self, x: u8) { Self::a(self, x) }",
            "fn a(&self, x: u8) { self.b::<u8>(x) }",
            "fn a(&self, x: u8) { x.b(self) }",
        ]
        .map(|body| format!("struct T;\nimpl T {{ {body} pub fn e(&self) {{ self.a(1); }} }}\n"));
        for src in free.iter().chain(&methods) {
            assert_eq!(forwarders(src), Vec::<String>::new(), "{src}");
        }
    }

    #[test]
    fn a_function_another_module_names_forwards_from_a_different_self() {
        let src = "struct T;\nimpl T { fn a(&self, x: u8) { m::T::a(self, x) } pub fn e(&self) { \
                   self.a(1); } }\n";
        assert_eq!(forwarders(src), ["a m::T::a 2-2"]);
    }

    #[test]
    fn trait_methods_and_test_code_are_never_forwarders() {
        let src = "trait R { fn a(&self, x: u8) { self.b(x) } fn b(&self, x: u8); }\n\
                   impl R for u8 { fn b(&self, x: u8) { self.c(x) } }\n\
                   impl R for u16 { fn b(&self, x: u8) { self.c(x) } }\n\
                   #[cfg(test)]\nfn t(x: u8) { u(x) }\n\
                   #[cfg(test)]\nmod tests { fn v(x: u8) { w(x) } }\n\
                   #[cfg(test)]\nimpl Q { fn s(&self, x: u8) { self.c(x) } }\n\
                   struct Q;\nimpl Q { #[cfg(test)]\n fn r(&self, x: u8) { self.c(x) } }\n";
        assert_eq!(forwarders(src), Vec::<String>::new());
        assert_eq!(candidates(src), Vec::<String>::new());
    }

    #[test]
    fn a_match_in_an_associated_constant_is_read_too() {
        let src = "struct Q;\nimpl Q {\n    const C: u8 = match 1 {\n        1 => 2,\n        2 => 2,\n        \
                   _ => 0,\n    };\n}\n";
        assert_eq!(
            candidates(src),
            ["5: this arm's body is the same as the arm's at line 4"]
        );
    }

    #[test]
    fn a_forwarder_the_source_cannot_settle_is_a_candidate_that_says_why() {
        let src = "pub fn a(x: u8) { b(x) }\n#[inline]\nfn c(x: u8) { b(x) }\n\
                   fn d<T>(x: T) { b(x) }\nfn e(x: u8) { b(x) }\nconst F: fn(u8) = e;\n\
                   fn g(x: u8) { b(x) }\nfn h(x: u8) { b(x) }\n\
                   #[serde(default = \"h\")]\nstruct S;\n\
                   /// Said once.\nfn i(x: u8) { b(x) }\n\
                   pub fn entry() { c(1); d(1); println!(\"{}\", g(1)); i(1); }\n";
        assert_eq!(
            candidates(src),
            [
                "3: `c` only passes its parameters to `b`, but it carries an attribute",
                "4: `d` only passes its parameters to `b`, but it is generic",
                "5: `e` only passes its parameters to `b`, but its name is used other than in a call",
                "7: `g` only passes its parameters to `b`, but its name is used other than in a call",
                "8: `h` only passes its parameters to `b`, but its name is used other than in a call",
            ]
        );
        assert_eq!(forwarders(src), ["i b 12-12"]);
        let told = read(src).candidates.remove(0);
        assert_eq!(told.grade, Grade::Candidate);
        assert_eq!(
            told.fix.as_deref(),
            Some("call `b` where `c` is called if the types agree")
        );
    }

    #[test]
    fn same_arms_are_a_candidate_only_where_one_arm_with_both_patterns_takes_fewer_lines() {
        let kinds = [
            "\"a_long_kind_of_node\"",
            "\"another_long_kind\"",
            "\"one_more_kind\"",
        ];
        let one = kinds.join(" | ");
        let two = one.replace("kind", "sort");
        let (c, d) = (one.replace("\" | \"", "_"), two.replace("\" | \"", "_"));
        let block = "{\n            g();\n            1\n        }";
        let src = format!(
            "pub fn f(x: &str) -> u8 {{\n    match x {{\n        \"1\" => {block}\n        \
             \"2\" => {block}\n        \"\" => 0,\n        {one} => {block}\n        \
             {two} => {block}\n        {c} =>\n            2,\n        {d} =>\n            2,\n        \
             _ => 0,\n    }}\n}}\n"
        );
        // Long patterns take a line for each alternative, and the two long arms after them each
        // take 2 lines, the same as one arm would.
        assert_eq!(
            candidates(&src),
            ["7: this arm's body is the same as the arm's at line 3"]
        );
    }

    #[test]
    fn a_forwarder_a_file_below_its_module_names_is_a_candidate() {
        let src = format!("fn a(x: u8) {{ b(x) }}\n{}", called_once(&["a"]));
        let read = scan(&src, "src/a.rs", &|name| name == "a");
        assert_eq!(read.forwarders, []);
        assert!(
            (read.candidates.first().unwrap())
                .message
                .ends_with("used other than in a call")
        );
    }

    #[test]
    fn a_short_function_of_one_statement_and_one_caller_is_a_candidate() {
        // `edge` spans five lines, the most a one-caller function may; `long` spans six.
        let src = format!(
            "fn a(x: u8) -> u8 {{\n    x + 1\n}}\n\
             fn edge(x: u8) -> u8 {{\n    x\n        + 1\n        + 2\n}}\n\
             fn long(x: u8) -> u8 {{\n    x\n        + 1\n        + 2\n        + 3\n}}\n\
             fn two(x: u8) -> u8 {{ let y = x; y }}\nfn twice(x: u8) -> u8 {{ x }}\n\
             pub fn p(x: u8) -> u8 {{ x }}\n#[inline]\nfn q(x: u8) -> u8 {{ x }}\n\
             fn named(x: u8) -> u8 {{ x }}\nconst N: fn(u8) -> u8 = named;\n{}\
             pub fn more() {{ twice(1); }}\n",
            called_once(&["a", "edge", "long", "two", "twice", "p", "q", "named"])
        );
        assert_eq!(
            candidates(&src),
            [
                "1: `a` has one statement and one caller",
                "4: `edge` has one statement and one caller"
            ]
        );
        let told = read(&src).candidates.remove(0);
        assert_eq!(
            told.fix.as_deref(),
            Some("move the statement of `a` into its caller, then remove it")
        );
    }

    #[test]
    fn two_functions_of_one_name_are_no_one_caller_candidate() {
        let src = "struct A;\nimpl A { fn new() -> u8 { 1 } }\nstruct B;\nimpl B { fn new() -> u8 \
                   { 2 } pub fn e() { A::new(); } }\n";
        assert_eq!(candidates(src), Vec::<String>::new());
    }

    #[test]
    fn an_arm_that_repeats_the_body_just_above_is_a_candidate() {
        let src = "pub fn f(x: u8, y: Option<u8>) -> u8 {\n    let a = match x {\n        \
                   1 => g( 2 ),\n        2 => g(2),\n        4 => g(3),\n        5 => g(2),\n        \
                   3 if x > 0 => g(2),\n        6 => g(2),\n        _ => g(2),\n    };\n    \
                   let b = match y {\n        Some(c) => 0,\n        None => 0,\n    };\n    a + b\n}\n";
        let read = read(src);
        assert_eq!(
            said(&read),
            ["4: this arm's body is the same as the arm's at line 3"]
        );
        let told = read.candidates.first().unwrap();
        assert_eq!(told.places, [Place::at("same body", "src/a.rs", 3)]);
        assert_eq!(
            told.fix.as_deref(),
            Some("join the two patterns with `|` into one arm")
        );
    }

    #[test]
    fn a_private_trait_with_one_impl_in_the_file_is_a_candidate() {
        let src = "struct V;\nenum E { A }\ntrait R { fn r(&self); }\nimpl R for V { fn r(&self) {} }\n\
                   trait Two {}\nimpl Two for V {}\nimpl Two for E {}\ntrait Foreign {}\n\
                   impl Foreign for Vec<u8> {}\npub trait Open {}\nimpl Open for V {}\n\
                   trait Below {}\nimpl Below for E {}\ntrait Unused {}\n\
                   #[cfg(test)]\ntrait T {}\nimpl T for V {}\n";
        let read = scan(src, "src/a.rs", &|name| name == "Below");
        assert_eq!(said(&read), ["3: only `V` implements `R`"]);
        assert_eq!(
            read.candidates.first().unwrap().fix.as_deref(),
            Some("move the methods of `R` into an inherent `impl V`")
        );
    }

    #[test]
    fn a_source_the_parser_rejects_or_only_tests_build_has_nothing_to_report() {
        let gated = format!(
            "#![cfg(test)]\nfn a(x: u8) {{ b(x) }}\n{}",
            called_once(&["a"])
        );
        for src in ["fn (", gated.as_str()] {
            let read = read(src);
            assert!(
                read.forwarders.is_empty() && read.candidates.is_empty(),
                "{src}"
            );
        }
        assert_eq!(
            forwarders(&gated.replace("#![cfg(test)]\n", "")),
            ["a b 1-1"]
        );
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn the_gate_counts_forwarders_by_file_and_carries_candidates_as_notes() {
        let src = "fn a(x: u8) { b(x) }\nfn c(x: u8) { b(x) }\npub fn b(_x: u8) {}\n\
                   pub fn entry() { a(1); c(2); }\nfn d(x: u8) { b(x) }\n";
        let read = measure(&Held::tree(
            "lean-gate",
            &[
                ("src/lib.rs", src),
                ("src/lib/below.rs", "fn e() { d(1) }\n"),
            ],
        ))
        .unwrap();
        let told = told(&read, "src/lib.rs", 2, 1);
        assert_eq!(
            told.places,
            [
                Place::at("forwards", "src/lib.rs", 1).through(1).item("a"),
                Place::at("forwards", "src/lib.rs", 2).through(2).item("c"),
            ]
        );
        assert_eq!(
            told.fix.as_deref(),
            Some(
                "call `b` where `a` is called, then remove `a`; call `b` where `c` is called, then \
                 remove `c`"
            )
        );
        let notes: Vec<&str> = read.findings.iter().map(|it| it.message.as_str()).collect();
        assert_eq!(
            notes,
            ["`d` only passes its parameters to `b`, but its name is used other than in a call"]
        );
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_file_with_no_forwarder_stays_out_of_the_series() {
        let read = measure(&Held::tree(
            "lean-none",
            &[("src/lib.rs", "pub fn a() {}\n")],
        ))
        .unwrap();
        assert_eq!(read.series, Series::new());
        assert!(read.details.is_empty());
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_file_the_parser_rejects_is_named_while_the_gate_still_shows_every_other_file() {
        let src = "fn a(x: u8) { b(x) }\npub fn b(_x: u8) {}\npub fn entry() { a(1); }\n";
        let files = [
            ("Cargo.toml", ""),
            ("src/lib.rs", src),
            ("src/broken.rs", "fn broken( {\n"),
        ];
        let root = Held::tree("lean-partial", &files);
        let read = measure(&root).unwrap();
        assert_eq!(read.series.get("src/lib.rs"), Some(1));
        let named = matches!(read.unmeasured.as_slice(),
            [one] if one.starts_with("src/broken.rs: line 1:"));
        assert!(named, "{:?}", read.unmeasured);
        let report = crate::run::run_one(&GATE, &root);
        assert_eq!(report.exit_code, 2);
        let reason = report.cannot_run_reason.unwrap_or_default();
        assert!(reason.contains(": src/broken.rs: line 1:"), "{reason}");
        let shown = report.findings.iter().find(|it| it.measured == Some(1));
        assert_eq!(shown.map(|it| it.file.as_str()), Some("src/lib.rs"));
    }

    /// A function holding a six-line run that differs from its copies only in `value`.
    pub(super) fn copy(name: &str, value: &str) -> String {
        format!(
            "pub fn {name}() {{\n    let total = items\n        .iter()\n        .map(|item| item.size * 2 + \
             offset)\n        .sum::<u64>();\n    let mean = total / count;\n    log({value}, total, \
             mean);\n    {name}!();\n}}\n"
        )
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn tests_are_charged_for_their_own_copies_and_never_merge_with_production_code() {
        let tests = copy("a", "1") + &copy("b", "2") + &copy("c", "3");
        let read = measure(&Held::tree(
            "lean-tests",
            &[
                ("src/lib.rs", copy("d", "4").as_str()),
                (
                    "src/tests.rs",
                    &(copy("e", "5") + &copy("f", "6") + &copy("g", "7")),
                ),
                ("tests/cli.rs", tests.as_str()),
            ],
        ))
        .unwrap();
        let charged = ["src/lib.rs", "src/tests.rs", "tests/cli.rs"].map(|it| read.series.get(it));
        assert_eq!(
            charged,
            [None, Some(6), Some(6)],
            "unit tests and `tests` stay apart"
        );
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn each_file_is_charged_its_copies_share_of_the_lines_a_merge_removes() {
        let lib = copy("a", "1") + &copy("b", "2");
        let read = measure(&Held::tree(
            "lean-repeats",
            &[
                ("src/lib.rs", lib.as_str()),
                ("src/b.rs", &copy("c", "3")),
                ("src/generated/d.rs", &copy("d", "4")),
                ("tests/generated/e.rs", &copy("e", "5")),
            ],
        ))
        .unwrap();
        assert_eq!(read.series.get("src/b.rs"), Some(2));
        assert_eq!(
            told(&read, "src/lib.rs", 4, 2).places,
            [
                Place::at("copy 1 of 3", "src/b.rs", 2).through(7),
                Place::at("copy 2 of 3", "src/lib.rs", 2).through(7),
                Place::at("copy 3 of 3", "src/lib.rs", 11).through(16),
            ]
        );
    }

    #[test]
    fn a_file_charged_again_keeps_its_first_line_and_names_each_fix_once() {
        let mut files = BTreeMap::new();
        for (line, fix) in [(9, "merge x"), (4, "merge x"), (2, "merge y")] {
            let shows = Detail {
                line: None,
                places: vec![
                    Place::at("copy", "src/b.rs", 1),
                    Place::at("copy", "src/a.rs", line),
                ],
                fix: Some(fix.to_string()),
            };
            charge(&mut files, "src/a.rs", 3, shows);
        }
        let (total, detail) = files.get("src/a.rs").unwrap();
        assert_eq!((*total, detail.line), (9, Some(9)));
        assert_eq!(detail.fix.as_deref(), Some("merge x; merge y"));
        let lines: Vec<u32> = detail.places.iter().map(|place| place.line).collect();
        assert_eq!(lines, [1, 9, 1, 4, 1, 2]);
    }

    #[test]
    fn a_file_a_tool_wrote_is_known_by_its_path_or_its_first_lines() {
        for (shown, src, wrote) in [
            ("src/generated/pb.rs", "", true),
            ("src/pb_generated.rs", "", true),
            ("src/api.generated.rs", "", true),
            ("src/degenerated.rs", "", false),
            ("src/pb.rs", "// @generated by prost-build\n", true),
            ("src/pb.rs", "\n\n\n// Code generated. DO NOT EDIT.\n", true),
            ("src/pb.rs", "\n\n\n\n\n// @generated\n", false),
            (
                "src/pb.rs",
                "/// Parses what a generated file holds.\n",
                false,
            ),
        ] {
            assert_eq!(generated(shown, src), wrote, "{shown} {src:?}");
        }
    }

    #[test]
    fn the_gate_is_a_ratchet_over_removable_lines_by_item() {
        let annotated = matches!(GATE.kind, Kind::AnnotatedRatchet { .. });
        let by_item = crate::gates::holds_each_file(GATE.name);
        assert!(
            annotated && by_item,
            "lean keeps a number per file, with notes beside it"
        );
        assert_eq!(GATE.counts_in(), Some("removable line(s)"));
        // Lean reads the source, so it runs without a compiler.
        let (name, group, builds) = (GATE.name, GATE.group, GATE.builds);
        assert_eq!((name, group, builds), ("lean", Group::Quality, false));
    }
}
