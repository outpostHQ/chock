//! Production lines: a Rust file's lines once its test code is taken out. Parsed rather than
//! matched, so a module gated from its parent's file is found.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use proc_macro2::TokenTree;
use syn::spanned::Spanned;
use syn::visit::Visit;
use syn::{AttrStyle, Attribute, ItemMod, Meta};

use crate::gates::rules::production;
use crate::project;
use crate::run::baseline::Series;

/// Whether code ships in the build or only tests build it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Code {
    /// Code the build ships.
    Production,
    /// Code that only tests build.
    Test,
}

impl Code {
    /// Test code where `attrs` build an item only for tests, else this code.
    #[must_use]
    pub fn within(self, attrs: &[Attribute]) -> Self {
        if is_test_gated(attrs) {
            Self::Test
        } else {
            self
        }
    }
}

/// Which sources a walk keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kept {
    /// Production sources only.
    Production,
    /// Every source, test files and `tests` directories too.
    Every,
}

/// Whether a file name marks a whole-file test module. The walk drops these by name, since their
/// `#[cfg(test)]` sits on the parent's `mod` line.
#[must_use]
pub fn is_test_file(name: &str) -> bool {
    name == "tests.rs" || name.ends_with("_tests.rs")
}

/// Whether a `/`-separated path relative to the root is a file only tests build: under a `tests`
/// directory, such as a crate's integration tests, a fixture or skipped directory, or a test file.
#[must_use]
pub fn is_test_path(path: &str) -> bool {
    let mut parts: Vec<&str> = path.split('/').collect();
    let name = parts.pop().unwrap_or_default();
    in_skipped_dir(&parts) || is_test_file(name)
}

/// Whether directories, from the root down, include one no gate counts, or pass through a build one.
fn in_skipped_dir(parts: &[&str]) -> bool {
    parts.iter().copied().any(skip_dir) || project::through_build_dir(parts.iter().copied())
}

/// The parsed file, or `line N: reason` for the caller to prefix with the path.
pub(crate) fn parse_rust(src: &str) -> Result<syn::File, String> {
    syn::parse_file(src).map_err(|e| format!("line {}: {e}", e.span().start().line))
}

/// A visitor that collects pattern/line hits, so [`visited`] can hand its own back out.
pub(crate) trait IntoHits {
    fn into_hits(self) -> Vec<(&'static str, u32)>;
}

/// Parses `src`, visits its production items with `visitor`, and returns what it collected.
pub(crate) fn visited<V>(src: &str, mut visitor: V) -> Result<Vec<(&'static str, u32)>, String>
where
    V: for<'ast> Visit<'ast> + IntoHits,
{
    let file = parse_rust(src)?;
    for item in production(&file.items) {
        visitor.visit_item(item);
    }
    Ok(visitor.into_hits())
}

/// Each production file with its line count.
pub type Counted = Vec<(PathBuf, usize)>;

/// Every production file with its line count, or the first crate file that does not parse.
/// # Errors
/// When the tree cannot be walked, a source cannot be read, or a crate file does not parse.
pub fn measure(ctx: &crate::run::Ctx) -> Result<Counted, String> {
    let (counted, unread) = parsed(ctx)?;
    unread.into_iter().next().map_or(Ok(counted), Err)
}

/// Every production file that parses with its line count, and `path: reason` for each crate file
/// that does not. Files gated `#[cfg(test)]` from another file go once every file is scanned.
/// # Errors
/// When the tree cannot be walked or a source cannot be read.
pub fn parsed(ctx: &crate::run::Ctx) -> Result<(Counted, Vec<String>), String> {
    let root = &ctx.root;
    let (paths, crates) = walked(ctx, Kept::Production)?;
    let mut counted: Vec<(PathBuf, usize, Vec<PathBuf>)> = Vec::new();
    let mut unread = Vec::new();
    for path in paths {
        let shown = project::relative(root, &path);
        let src = fs::read_to_string(&path).map_err(|e| format!("{shown}: {e}"))?;
        let (lines, mods) = match scan(&src) {
            Ok(found) => found,
            Err(_)
                if !project::is_crate_code(&shown, &crates)
                    || project::only_included(root, &shown) =>
            {
                continue;
            }
            Err(why) => {
                unread.push(format!("{shown}: {why}"));
                continue;
            }
        };
        let gated = gated_paths(&path, &mods);
        counted.push((path, lines, gated));
    }
    let gated: Vec<PathBuf> = counted.iter().flat_map(|(_, _, g)| g.clone()).collect();
    let kept = counted
        .into_iter()
        .filter(|(path, _, _)| !gated.iter().any(|g| path.starts_with(g)))
        .map(|(path, lines, _)| (path, lines))
        .collect();
    Ok((kept, unread))
}

/// One source split into (production text, test text): `#[cfg(test)]` modules, or a whole file
/// gated test-only, go to the second.
/// # Errors
/// When `src` does not parse as Rust.
pub fn split(src: &str) -> Result<(String, String), String> {
    let file = parse_rust(src)?;
    if file.attrs.iter().any(is_test_gate) {
        return Ok((String::new(), src.to_string()));
    }
    let mut mods = Mods::default();
    mods.visit_file(&file);
    let (mut production, mut tests) = (String::new(), String::new());
    for (index, line) in src.split('\n').enumerate() {
        let at = index + 1;
        let held = mods.found.iter().any(|m| (m.from..=m.to).contains(&at));
        let into = if held { &mut tests } else { &mut production };
        into.push_str(line);
        into.push('\n');
    }
    Ok((production, tests))
}

/// The line spans only tests compile: each `#[cfg(test)]` module, or the whole file when the file
/// itself is gated.
pub(crate) fn test_spans(src: &str) -> Result<Vec<(usize, usize)>, String> {
    let file = parse_rust(src)?;
    if file.attrs.iter().any(is_test_gate) {
        return Ok(vec![(1, src.split('\n').count())]);
    }
    let mut mods = Mods::default();
    mods.visit_file(&file);
    Ok(mods.found.iter().map(|m| (m.from, m.to)).collect())
}

/// The production line count and the test modules, from one parse. Lines are `split('\n')`, so a
/// trailing newline adds one.
fn scan(src: &str) -> Result<(usize, Vec<TestMod>), String> {
    let file = parse_rust(src)?;
    let mut mods = Mods::default();
    mods.visit_file(&file);
    if file.attrs.iter().any(is_test_gate) {
        return Ok((0, mods.found));
    }
    let covered = merged(mods.found.iter().map(|m| (m.from, m.to)).collect());
    Ok((src.split('\n').count().saturating_sub(covered), mods.found))
}

/// A `#[cfg(test)]` module: the lines it occupies, and, when it is a `mod x;`, the file it names
/// and wherever `#[path]` sends that file.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TestMod {
    from: usize,
    to: usize,
    declares: Option<String>,
    redirect: Option<String>,
}

#[derive(Debug, Default)]
struct Mods {
    found: Vec<TestMod>,
}

impl<'ast> Visit<'ast> for Mods {
    fn visit_item_mod(&mut self, node: &'ast ItemMod) {
        if !node.attrs.iter().any(is_test_gate) {
            syn::visit::visit_item_mod(self, node);
            return;
        }
        self.found.push(TestMod {
            from: first_line(node),
            to: last_line(node),
            declares: node.semi.is_some().then(|| node.ident.to_string()),
            redirect: path_attribute(&node.attrs),
        });
    }
}

/// The first line the module occupies, counting its outer attributes.
fn first_line(node: &ItemMod) -> usize {
    let declared = node.mod_token.span().start().line;
    node.attrs
        .iter()
        .filter(|attr| matches!(attr.style, AttrStyle::Outer))
        .map(|attr| attr.span().start().line)
        .chain(std::iter::once(declared))
        .min()
        .unwrap_or(declared)
}

/// The last line the module occupies: its closing brace, or the `;` ending a declaration.
fn last_line(node: &ItemMod) -> usize {
    if let Some((brace, _)) = &node.content {
        return brace.span.close().end().line;
    }
    node.semi.as_ref().map_or_else(
        || node.mod_token.span().end().line,
        |semi| semi.span().end().line,
    )
}

/// Whether any of `attrs` is a `cfg` that turns its item on for tests.
#[must_use]
pub fn is_test_gated(attrs: &[Attribute]) -> bool {
    attrs.iter().any(is_test_gate)
}

/// Whether a `cfg` turns its item on for tests: `#[cfg(test)]`, or `test` inside any `all`/`any`.
pub(crate) fn is_test_gate(attr: &Attribute) -> bool {
    let Meta::List(list) = &attr.meta else {
        return false;
    };
    list.path.is_ident("cfg") && names_test(&list.tokens)
}

/// Whether `test` appears as an identifier in the predicate, skipping anything under `not`.
fn names_test(tokens: &proc_macro2::TokenStream) -> bool {
    let mut rest = tokens.clone().into_iter();
    while let Some(tree) = rest.next() {
        let named = match tree {
            TokenTree::Ident(id) if id == "not" => {
                rest.next();
                false
            }
            TokenTree::Ident(id) => id == "test",
            TokenTree::Group(group) => names_test(&group.stream()),
            TokenTree::Punct(_) | TokenTree::Literal(_) => false,
        };
        if named {
            return true;
        }
    }
    false
}

/// The path in the last non-empty `#[path = "..."]` attribute, verbatim.
fn path_attribute(attrs: &[Attribute]) -> Option<String> {
    attrs.iter().rev().find_map(|attr| {
        let Meta::NameValue(pair) = &attr.meta else {
            return None;
        };
        if !pair.path.is_ident("path") {
            return None;
        }
        match &pair.value {
            syn::Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Str(text),
                ..
            }) => {
                let value = text.value();
                (!value.is_empty()).then_some(value)
            }
            _ => None,
        }
    })
}

/// Lines the ranges cover, counting an overlap once.
fn merged(mut spans: Vec<(usize, usize)>) -> usize {
    spans.sort_unstable();
    let (mut covered, mut reach) = (0usize, 0usize);
    for (from, to) in spans {
        let start = from.max(reach + 1);
        if to >= start {
            covered += to - start + 1;
        }
        reach = reach.max(to);
    }
    covered
}

/// Where each `#[cfg(test)] mod x;` puts its code: its `#[path]` target, or both `x.rs` and `x/`.
fn gated_paths(file: &Path, mods: &[TestMod]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for gated in mods {
        let Some(name) = &gated.declares else {
            continue;
        };
        // `#[path]` is relative to the directory holding the file the attribute is written in.
        if let Some(rel) = &gated.redirect {
            out.extend(file.parent().map(|dir| dir.join(rel)));
            continue;
        }
        let Some(dir) = module_dir(file) else {
            continue;
        };
        out.push(dir.join(format!("{name}.rs")));
        out.push(dir.join(name));
    }
    out
}

/// Where `file`'s submodules live: the crate's `src/` for a root, the directory beside a `foo.rs`,
/// the parent of a `mod.rs`. A `foo.rs` with no `foo/` beside it owns nothing on disk.
pub(crate) fn module_dir(file: &Path) -> Option<PathBuf> {
    let stem = file.file_stem()?.to_str()?;
    let parent = file.parent()?;
    if stem == "mod" {
        return Some(parent.to_path_buf());
    }
    if stem == "lib" || stem == "main" {
        // A crate with both roots declares its modules in `lib.rs`; `main.rs` then reaches them
        // through the library rather than owning them.
        let root = stem == "lib" || !parent.join("lib.rs").is_file();
        let in_src = parent.file_name().is_some_and(|name| name == "src");
        return (root && in_src).then(|| parent.to_path_buf());
    }
    let beside = file.with_extension("");
    crate::project::descends_into(&beside).then_some(beside)
}

/// Directories holding no production Rust: the tree-wide skip and fixture lists, `tests`, and every
/// dot-directory.
pub(crate) fn skip_dir(name: &str) -> bool {
    project::SKIPPED.contains(&name)
        || project::FIXTURE_DIRS.contains(&name)
        || name == "tests"
        || name.starts_with('.')
}

/// Each thing `found` in `file`, under its key, beside the one name of the file that they share.
pub(crate) fn filed<K: Ord, T>(
    map: &mut BTreeMap<K, Vec<(Rc<str>, T)>>,
    file: &str,
    found: impl IntoIterator<Item = (K, T)>,
) {
    let file: Rc<str> = file.into();
    for (key, at) in found {
        map.entry(key).or_default().push((Rc::clone(&file), at));
    }
}

/// Runs `of` over every source the walk keeps, including files gated test-only from a parent. An
/// error is fatal only for a file some crate compiles.
/// # Errors
/// When the tree cannot be walked, a source cannot be read, or `of` fails on a compiled file.
pub fn for_each_source<T>(
    ctx: &crate::run::Ctx,
    of: &dyn Fn(&str) -> Result<T, String>,
) -> Result<Vec<(String, T)>, String> {
    let root = &ctx.root;
    let (paths, crates) = walked(ctx, Kept::Production)?;
    let mut out = Vec::new();
    for path in &paths {
        let shown = project::relative(root, path);
        let src = std::fs::read_to_string(path).map_err(|e| format!("{shown}: {e}"))?;
        match of(&src) {
            Ok(found) => out.push((shown, found)),
            Err(why)
                if project::is_crate_code(&shown, &crates)
                    && !project::only_included(root, &shown) =>
            {
                return Err(format!("{shown}: {why}"));
            }
            Err(_) => {}
        }
    }
    Ok(out)
}

/// Like [`for_each_source`], but leaves out each file that [`TestCode`] calls test code as a whole.
/// # Errors
/// As [`for_each_source`] and [`TestCode::of`].
pub fn for_each_shipped<T>(
    ctx: &crate::run::Ctx,
    of: &dyn Fn(&str) -> Result<T, String>,
) -> Result<Vec<(String, T)>, String> {
    let code = TestCode::of(ctx)?;
    let mut read = for_each_source(ctx, of)?;
    read.retain(|(shown, _)| !code.whole(shown));
    Ok(read)
}

/// Where a tree's test code is: a whole file by its path, a parent's `#[cfg(test)] mod x;` or its
/// own `#![cfg(test)]`, and each `#[cfg(test)]` module of the other files.
#[derive(Debug, Default)]
pub struct TestCode {
    root: PathBuf,
    /// The files and directories that a test-only module puts its code in.
    gated: Vec<PathBuf>,
    /// The line spans of the test modules in each production file, by root-relative path.
    spans: std::collections::BTreeMap<String, Vec<(usize, usize)>>,
}

impl TestCode {
    /// Parses each production source once. A file that cannot be read or parsed holds no known
    /// test code; the gate that reads it says why.
    /// # Errors
    /// When the tree cannot be walked.
    pub fn of(ctx: &crate::run::Ctx) -> Result<Self, String> {
        let root = &ctx.root;
        let mut code = Self {
            root: root.clone(),
            ..Self::default()
        };
        for path in walked(ctx, Kept::Production)?.0 {
            let shown = project::relative(root, &path);
            let Some(file) = fs::read_to_string(&path)
                .ok()
                .and_then(|s| parse_rust(&s).ok())
            else {
                continue;
            };
            let mut mods = Mods::default();
            mods.visit_file(&file);
            code.gated.extend(gated_paths(&path, &mods.found));
            if file.attrs.iter().any(is_test_gate) {
                code.gated.extend(module_dir(&path));
                code.gated.push(path);
            }
            code.spans
                .insert(shown, mods.found.iter().map(|m| (m.from, m.to)).collect());
        }
        Ok(code)
    }

    /// Whether only tests build the whole file, given by its root-relative path.
    #[must_use]
    pub fn whole(&self, file: &str) -> bool {
        let at = self.root.join(file);
        is_test_path(file) || self.gated.iter().any(|gated| at.starts_with(gated))
    }

    /// Whether only tests build line `line` of a file, given by its root-relative path.
    #[must_use]
    pub fn holds(&self, file: &str, line: usize) -> bool {
        let inside = |&(from, to): &(usize, usize)| (from..=to).contains(&line);
        self.whole(file)
            || self
                .spans
                .get(file)
                .is_some_and(|spans| spans.iter().any(inside))
    }
}

/// One row per `file#key` from what `for_each_source` read. Never keyed by line, which moves with
/// every edit above it.
pub(crate) fn keyed<I, K>(read: Vec<(String, I)>) -> Series
where
    I: IntoIterator<Item = (K, u64)>,
    K: std::fmt::Display,
{
    let mut series = Series::new();
    for (shown, found) in read {
        for (key, count) in found {
            series.set(&format!("{shown}#{key}"), count);
        }
    }
    series
}

/// Like [`keyed`], but keeps where a hit was made: the first under a key stands for its `line`;
/// every further one becomes a `role` place, which `chock explain` lists in full.
pub(crate) fn tallied<K>(
    read: Vec<(String, Vec<(K, u32)>)>,
    role: &str,
) -> (Series, crate::run::Details)
where
    K: std::fmt::Display,
{
    use crate::run::Details;
    use crate::run::report::{Detail, Place};
    let mut series = Series::new();
    let mut details = Details::new();
    for (shown, hits) in read {
        for (sub, line) in hits {
            let key = format!("{shown}#{sub}");
            series.add_one(&key);
            let detail: &mut Detail = details.entry(key).or_default();
            if detail.line.is_none() {
                detail.line = Some(line);
            } else {
                detail.places.push(Place::at(role, &shown, line));
            }
        }
    }
    (series, details)
}

/// Every Rust source, test files and `tests` directories too; fixture crates are left out.
/// # Errors
/// When the tree cannot be walked.
pub fn sources(ctx: &crate::run::Ctx) -> Result<Vec<PathBuf>, String> {
    Ok(walked(ctx, Kept::Every)?.0)
}

/// The sources `kept` names, and every crate directory, from one walk; fixture crates are left
/// out.
fn walked(ctx: &crate::run::Ctx, kept: Kept) -> Result<(Vec<PathBuf>, Vec<String>), String> {
    let tests = kept == Kept::Every;
    let root = &ctx.root;
    let found = project::walked(
        &ctx.listing,
        root,
        &|name| !skip_dir(name) || (tests && name == "tests"),
        &|name, path| {
            name == "Cargo.toml"
                || (Path::new(name).extension().is_some_and(|ext| ext == "rs")
                    && (tests || !is_test_file(name))
                    && !project::is_compile_fail_fixture(path))
        },
    )?;
    let shown: Vec<String> = found
        .iter()
        .map(|path| project::relative(root, path))
        .collect();
    let dirs: Vec<String> = shown
        .iter()
        .filter_map(|path| project::crate_dir(path))
        .collect();
    let fixtures = project::fixture_crates(&dirs);
    let outside = |path: &str| {
        !fixtures
            .iter()
            .any(|dir| project::under(path, dir).is_some())
    };
    let sources = found
        .into_iter()
        .zip(&shown)
        .filter(|(_, shown)| {
            Path::new(shown).extension().is_some_and(|ext| ext == "rs") && outside(shown)
        })
        .map(|(path, _)| path)
        .collect();
    let crates = dirs.into_iter().filter(|dir| outside(dir)).collect();
    Ok((sources, crates))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::report::Place;
    use crate::testdir::tree;

    #[test]
    fn what_a_file_holds_is_filed_under_each_key_with_the_name_of_its_file() {
        let mut map = BTreeMap::new();
        filed(&mut map, "a.rs", [("f", 1), ("g", 2)]);
        filed(&mut map, "b.rs", [("f", 7)]);
        let said = |key| -> Vec<(&str, u32)> {
            map[key]
                .iter()
                .map(|(file, at): &(Rc<str>, u32)| (&**file, *at))
                .collect()
        };
        assert_eq!(said("f"), [("a.rs", 1), ("b.rs", 7)]);
        assert_eq!(said("g"), [("a.rs", 2)]);
    }

    fn count(src: &str) -> Result<usize, String> {
        Ok(scan(src)?.0)
    }

    fn lines(src: &str) -> usize {
        count(src).unwrap_or_else(|e| panic!("{src:?} did not parse: {e}"))
    }

    #[test]
    fn tallied_keeps_the_first_hit_as_the_line_and_the_rest_as_places() {
        let read = vec![("a.rs".to_string(), vec![("x", 1u32), ("x", 2u32)])];
        let (series, details) = tallied(read, "hit");
        assert_eq!(series.get("a.rs#x"), Some(2));
        let detail = details.get("a.rs#x").unwrap();
        assert_eq!(detail.line, Some(1));
        assert_eq!(detail.places, vec![Place::at("hit", "a.rs", 2)]);
    }

    #[test]
    fn tallied_keeps_every_hit_past_the_first_as_a_place_however_many() {
        let places = 21_u32;
        let count = places + 1;
        let hits: Vec<(&str, u32)> = (0..count).map(|line| ("x", line)).collect();
        let read = vec![("a.rs".to_string(), hits)];
        let (_, details) = tallied(read, "hit");
        let detail = details.get("a.rs#x").unwrap();
        let expected: Vec<Place> = (1..=places)
            .map(|line| Place::at("hit", "a.rs", line))
            .collect();
        assert_eq!(detail.places, expected);
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn the_line_count_passes_over_a_file_cargo_never_compiles_that_the_parser_rejects() {
        let root = tree(
            "prodlines-corpus",
            &[
                ("Cargo.toml", ""),
                ("src/lib.rs", "pub fn f() {}\n"),
                ("examples/weird.rs", "fn f() { let _ = |&: |_| {}; }\n"),
            ],
        );
        assert_eq!(kept(&root), vec!["src/lib.rs".to_string()]);
    }

    #[test]
    fn a_directory_either_list_names_is_skipped() {
        assert_eq!(
            [".git", "fixtures", "tests", ".cache", "src"].map(skip_dir),
            [true, true, true, true, false]
        );
    }

    /// `mod target;` puts a module's files in a directory cargo's own output also takes the name of.
    #[test]
    fn a_module_directory_named_target_is_shipped_and_cargo_output_is_not() {
        assert!(!is_test_path("crates/a/src/route/target/mod.rs"));
        assert!(is_test_path("target/debug/build/a/out/gen.rs"));
        assert!(is_test_path("crates/a/target/debug/gen.rs"));
    }

    /// A file outside every crate, or one only an `include!` reads, is not Rust a crate compiles.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_rejected_file_stops_the_walk_only_where_a_crate_compiles_it_whole() {
        let root = tree(
            "prodlines-each-source",
            &[
                ("Cargo.toml", ""),
                (
                    "src/lib.rs",
                    "pub const T: [u8; 2] = include!(\"table.rs\");\n",
                ),
                ("src/table.rs", "[1, 2]\n"),
                ("examples/weird.rs", "fn f( {\n"),
            ],
        );
        let parse = |src: &str| syn::parse_file(src).map(|_| ()).map_err(|e| e.to_string());
        let read = for_each_source(&crate::run::Ctx::at(&root), &parse).unwrap();
        assert_eq!(read, [("src/lib.rs".to_string(), ())]);
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn every_source_holds_test_files_and_tests_but_no_fixture_crate() {
        let root = tree(
            "prodlines-sources",
            &[
                ("Cargo.toml", ""),
                ("src/lib.rs", "#[cfg(test)]\nmod tests;\n"),
                ("src/tests.rs", "fn t() {}\n"),
                ("tests/cli.rs", "fn c() {}\n"),
                ("tests/sample/Cargo.toml", ""),
                ("tests/sample/src/lib.rs", "fn s() {}\n"),
            ],
        );
        let mut shown: Vec<String> = (sources(&crate::run::Ctx::at(&root)).unwrap().iter())
            .map(|path| project::relative(&root, path))
            .collect();
        shown.sort();
        assert_eq!(shown, ["src/lib.rs", "src/tests.rs", "tests/cli.rs"]);
        assert_eq!(kept(&root), ["src/lib.rs"]);
    }

    fn kept(root: &Path) -> Vec<String> {
        measure(&crate::run::Ctx::at(root))
            .unwrap()
            .into_iter()
            .map(|(path, _)| project::relative(root, &path))
            .collect()
    }

    fn gated(declares: Option<&str>, redirect: Option<&str>) -> TestMod {
        TestMod {
            from: 0,
            to: 0,
            declares: declares.map(str::to_string),
            redirect: redirect.map(str::to_string),
        }
    }

    fn looked_for(file: &str, mods: &[TestMod]) -> Vec<String> {
        gated_paths(Path::new(file), mods)
            .iter()
            .map(|path| path.to_string_lossy().replace('\\', "/"))
            .collect()
    }

    #[test]
    fn a_gated_module_naming_no_file_of_its_own_does_not_hide_the_one_behind_it() {
        let cases = [
            (
                "src/lib.rs",
                vec![gated(None, None), gated(Some("helpers"), None)],
                vec!["src/helpers.rs", "src/helpers"],
            ),
            (
                "src/lib.rs",
                vec![
                    gated(Some("drills"), Some("elsewhere/drills.rs")),
                    gated(Some("helpers"), None),
                ],
                vec!["src/elsewhere/drills.rs", "src/helpers.rs", "src/helpers"],
            ),
            (
                "/nowhere-chock-prodlines/thing.rs",
                vec![
                    gated(Some("helpers"), None),
                    gated(Some("drills"), Some("elsewhere/drills.rs")),
                ],
                vec!["/nowhere-chock-prodlines/elsewhere/drills.rs"],
            ),
        ];
        for (file, mods, expected) in cases {
            assert_eq!(looked_for(file, &mods), expected, "{file}");
        }
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_module_gated_in_its_parent_is_test_code_wherever_its_file_lives() {
        let root = tree(
            "prodlines-gated-parent",
            &[
                (
                    "src/lib.rs",
                    "#[cfg(any(test, feature = \"x\"))]\npub mod fixtures;\npub mod real;\n",
                ),
                ("src/real.rs", "pub fn a() {}\n"),
                ("src/fixtures.rs", "pub fn f() {}\n"),
                ("src/fixtures/deep.rs", "pub fn g() {}\n"),
            ],
        );
        assert_eq!(kept(&root), vec!["src/lib.rs", "src/real.rs"]);
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn an_ungated_module_is_production_wherever_its_file_lives() {
        let root = tree(
            "prodlines-ungated-parent",
            &[
                ("src/lib.rs", "pub mod fixtures;\n"),
                ("src/fixtures.rs", "pub fn f() {}\n"),
            ],
        );
        assert_eq!(kept(&root), vec!["src/fixtures.rs", "src/lib.rs"]);
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_redirected_gated_module_is_found_by_its_path_not_its_name() {
        let root = tree(
            "prodlines-redirected",
            &[
                (
                    "src/lib.rs",
                    "#[cfg(test)]\n#[path = \"elsewhere/drills.rs\"]\nmod named_otherwise;\n",
                ),
                ("src/elsewhere/drills.rs", "pub fn d() {}\n"),
            ],
        );
        assert_eq!(kept(&root), vec!["src/lib.rs"]);
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn the_last_path_attribute_is_the_one_that_redirects() {
        let root = tree(
            "prodlines-two-paths",
            &[
                (
                    "src/lib.rs",
                    "#[cfg(test)]\n#[path = \"first/drills.rs\"]\n#[path = \"second/drills.rs\"]\nmod named_otherwise;\n",
                ),
                ("src/first/drills.rs", "pub fn d() {}\n"),
                ("src/second/drills.rs", "pub fn d() {}\n"),
            ],
        );
        assert_eq!(kept(&root), vec!["src/first/drills.rs", "src/lib.rs"]);
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn an_integration_test_directory_is_not_production() {
        let root = tree(
            "prodlines-integration",
            &[
                ("src/lib.rs", "pub fn a() {}\n"),
                ("tests/end_to_end.rs", "pub fn t() {}\n"),
            ],
        );
        assert_eq!(kept(&root), vec!["src/lib.rs"]);
    }

    #[test]
    fn a_whole_file_test_module_is_skipped_by_name() {
        assert!(is_test_file("tests.rs"));
        assert!(is_test_file("local_tests.rs"));
        assert!(!is_test_file("local.rs"));
    }

    #[test]
    fn a_source_splits_at_its_test_module_line_for_line() {
        let src = "fn a() {}\n#[cfg(test)]\nmod tests {\n    use x;\n}\nfn b() {}";
        let (production, tests) = split(src).unwrap();
        assert_eq!(production, "fn a() {}\nfn b() {}\n");
        assert_eq!(tests, "#[cfg(test)]\nmod tests {\n    use x;\n}\n");
        let gated = "#![cfg(test)]\nfn t() {}\n";
        assert_eq!(split(gated).unwrap(), (String::new(), gated.to_string()));
        assert!(split("fn (").is_err());
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_test_file_and_the_build_directory_are_left_out_of_the_walk() {
        let root = tree(
            "prodlines-walk",
            &[
                ("src/lib.rs", "pub fn a() {}\n"),
                ("src/tests.rs", "pub fn t() {}\n"),
                ("src/local_tests.rs", "pub fn t() {}\n"),
                ("target/debug/generated.rs", "pub fn g() {}\n"),
                (".hidden/tool.rs", "pub fn h() {}\n"),
            ],
        );
        assert_eq!(kept(&root), vec!["src/lib.rs"]);
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_mod_rs_gates_the_modules_of_its_own_directory() {
        let root = tree(
            "prodlines-modrs",
            &[
                ("src/lib.rs", "pub mod thing;\n"),
                ("src/thing/mod.rs", "#[cfg(test)]\nmod helpers;\n"),
                ("src/thing/helpers.rs", "pub fn h() {}\n"),
            ],
        );
        assert_eq!(kept(&root), vec!["src/lib.rs", "src/thing/mod.rs"]);
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn main_owns_the_source_directory_only_when_it_is_the_one_crate_root() {
        let alone = tree(
            "prodlines-main-alone",
            &[
                ("src/main.rs", "#[cfg(test)]\nmod fixtures;\n"),
                ("src/fixtures.rs", "pub fn f() {}\n"),
            ],
        );
        assert_eq!(kept(&alone), vec!["src/main.rs"]);

        let beside_lib = tree(
            "prodlines-main-beside-lib",
            &[
                ("src/lib.rs", "pub mod fixtures;\n"),
                ("src/main.rs", "#[cfg(test)]\nmod fixtures;\n"),
                ("src/fixtures.rs", "pub fn f() {}\n"),
            ],
        );
        assert_eq!(
            kept(&beside_lib),
            vec!["src/fixtures.rs", "src/lib.rs", "src/main.rs"]
        );
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_file_the_parser_rejects_names_itself_rather_than_measuring_zero() {
        let root = tree("prodlines-unparsable", &crate::testdir::UNPARSABLE);
        let err = measure(&crate::run::Ctx::at(&root)).unwrap_err();
        assert!(err.starts_with("src/lib.rs: line 1:"), "{err}");
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_root_that_is_not_there_is_a_failure_and_not_an_empty_tree() {
        let root = crate::testdir::make("prodlines-missing").join("gone");
        let err = measure(&crate::run::Ctx::at(&root)).unwrap_err();
        assert!(err.starts_with("cannot read "), "{err}");
        assert!(err.contains("gone"), "{err}");
    }

    #[test]
    fn a_whole_file_gated_by_an_inner_attribute_is_all_test_code() {
        for gate in [
            "#![cfg(test)]",
            "#![cfg(any(test, feature = \"test-utils\"))]",
            "#![cfg(all(test, unix))]",
        ] {
            let src = format!("//! doc\n\n{gate}\n\nfn helper() {{}}\nfn other() {{}}\n");
            assert_eq!(lines(&src), 0, "{gate} should make the file all test code");
        }
    }

    #[test]
    fn an_inner_attribute_below_real_code_is_not_rust_and_is_reported_as_such() {
        let err = count("fn a() {}\n\n#![cfg(test)]\n").unwrap_err();
        assert!(err.starts_with("line 3:"), "{err}");
    }

    #[test]
    fn a_file_with_no_test_module_counts_every_line() {
        assert_eq!(lines("fn a() {}\nfn b() {}\n"), 3);
    }

    #[test]
    fn a_file_that_does_not_end_in_a_newline_counts_what_is_there() {
        assert_eq!(lines("fn a() {}"), 1);
        assert_eq!(lines("fn a() {}\n#[cfg(test)]\nmod tests {}"), 1);
    }

    #[test]
    fn a_gate_paired_with_a_feature_still_excludes_its_module() {
        let src = "fn a() {}\n#[cfg(all(test, unix))]\nmod t {\n    fn b() {}\n}\n";
        assert_eq!(lines(src), 2);
    }

    #[test]
    fn a_gate_naming_test_after_a_feature_is_still_a_gate() {
        let src = "fn a() {}\n#[cfg(any(feature = \"x\", test))]\nmod tests {\nfn t() {}\n}\n";
        assert_eq!(lines(src), 2);
    }

    #[test]
    fn a_gate_written_with_spaces_inside_the_parentheses_is_still_a_gate() {
        let src = "fn a() {}\n#[cfg( test )]\nmod tests {\nfn t() {}\n}\n";
        assert_eq!(lines(src), 2);
    }

    #[test]
    fn a_cfg_that_does_not_switch_on_test_is_not_a_gate() {
        for attr in [
            "#[cfg(not(test))]",
            "#[cfg(all(unix, not(test)))]",
            "#[cfg(feature = \"test\")]",
            "#[cfg_attr(test, derive(Debug))]",
        ] {
            let src = format!("fn a() {{}}\n{attr}\nmod real {{\nfn r() {{}}\n}}\n");
            assert_eq!(lines(&src), 6, "{attr} gates no test module");
        }
    }

    #[test]
    fn a_gated_helper_before_the_test_module_is_still_production() {
        let src = "fn a() {}\n\
                   #[cfg(test)]\n\
                   fn helper() {}\n\
                   fn b() {}\n\
                   #[cfg(test)]\n\
                   mod tests {\n\
                   fn t() {}\n\
                   }\n";
        assert_eq!(lines(src), 5);
    }

    #[test]
    fn a_gated_item_that_is_not_a_module_stays_production() {
        assert_eq!(lines("fn a() {}\n#[cfg(test)]\nuse std::fmt::Debug;\n"), 4);
    }

    #[test]
    fn both_test_modules_are_excluded_when_a_file_has_two() {
        let src = "fn a() {}\n\
                   #[cfg(test)]\n\
                   mod tests {\n\
                   fn t() {}\n\
                   }\n\
                   fn b() {}\n\
                   #[cfg(test)]\n\
                   mod head_branch_tests {\n\
                   fn u() {}\n\
                   }\n";
        assert_eq!(lines(src), 3);
    }

    #[test]
    fn a_test_module_not_named_tests_is_still_excluded() {
        let src = "fn a() {}\n#[cfg(test)]\nmod status_code_tests {\nfn t() {}\n}\n";
        assert_eq!(lines(src), 2);
    }

    #[test]
    fn an_indented_test_module_is_still_excluded() {
        let src = "pub mod g {\n    pub fn f() {}\n\n    #[cfg(test)]\n    mod tests {\n        #[test]\n        fn t() {}\n    }\n}\n";
        assert_eq!(lines(src), 5);
    }

    #[test]
    fn a_test_module_declared_in_another_file_swallows_nothing() {
        let src = "//! doc\n\npub use apply::apply;\nmod apply;\n#[cfg(test)]\nmod tests;\nmod types;\n\npub use types::{\n    A,\n    B,\n};\n";
        assert_eq!(lines(src), 11);
    }

    #[test]
    fn every_visibility_and_indentation_of_a_test_module_is_excluded() {
        for form in [
            "mod tests",
            "pub mod tests",
            "pub(crate) mod tests",
            "pub(super) mod tests",
            "    mod tests",
        ] {
            let src = format!("fn a() {{}}\n#[cfg(test)]\n{form} {{\nfn t() {{}}\n}}\n");
            assert_eq!(lines(&src), 2, "{form} opens a test module");
        }
    }

    #[test]
    fn attributes_stacked_around_the_gate_belong_to_the_module() {
        let after = "fn a() {}\n#[cfg(test)]\n#[allow(\n    clippy::unwrap_used,\n)]\nmod tests {\nfn t() {}\n}\n";
        let before = "fn a() {}\n#[allow(\n    clippy::unwrap_used,\n)]\n#[cfg(test)]\nmod tests {\nfn t() {}\n}\n";
        assert_eq!(lines(after), 2);
        assert_eq!(lines(before), 2);
    }

    #[test]
    fn a_doc_comment_on_a_test_module_is_test_code_too() {
        let src =
            "fn a() {}\n/// What this module proves.\n#[cfg(test)]\nmod tests {\nfn t() {}\n}\n";
        assert_eq!(lines(src), 2);
    }

    #[test]
    fn a_brace_inside_a_multi_line_string_does_not_close_the_module() {
        let src = "fn a() {}\n\
                   #[cfg(test)]\n\
                   mod tests {\n\
                   fn t() { let s = \"open\n\
                   } still inside\n\
                   \"; }\n\
                   }\n";
        assert_eq!(lines(src), 2);
    }

    #[test]
    fn a_raw_string_holding_a_brace_does_not_close_the_module() {
        for literal in [
            "r#\"a } brace\"#",
            "r##\"a \"# } brace\"##",
            "b\"a } brace\"",
        ] {
            let src = format!(
                "fn a() {{}}\n#[cfg(test)]\nmod tests {{\nfn t() {{ let s = {literal}; }}\n}}\n"
            );
            assert_eq!(lines(&src), 2, "{literal} holds no block delimiter");
        }
    }

    #[test]
    fn a_lifetime_is_not_a_char_literal() {
        let src = "fn a() {}\n\
                   #[cfg(test)]\n\
                   mod tests {\n\
                   fn f(c: &Ctx<'_>) -> &'static str { \"x\" }\n\
                   }\n";
        assert_eq!(lines(src), 2);
    }

    #[test]
    fn a_brace_in_a_line_comment_is_not_a_brace() {
        let src = "fn a() {}\n#[cfg(test)]\nmod tests {\n// } not a brace\n}\n";
        assert_eq!(lines(src), 2);
    }

    #[test]
    fn a_block_comment_is_not_read_as_code() {
        for comment in ["/* } */", "/* \" */", "/* /* } */ } */"] {
            let src = format!(
                "fn a() {{}}\n#[cfg(test)]\nmod tests {{\n{comment}\nfn t() {{}}\n}}\nfn b() {{}}\n"
            );
            assert_eq!(lines(&src), 3, "{comment} is a comment, not code");
        }
    }

    #[test]
    fn a_test_module_written_on_one_line_takes_out_that_line_only() {
        let src = "fn a() {}\n#[cfg(test)] mod tests { fn t() {} }\nfn b() {}\n";
        assert_eq!(lines(src), 3);
    }

    #[test]
    fn two_test_modules_sharing_a_line_take_that_line_out_once() {
        let src = "#[cfg(test)] mod a { fn x() {} } #[cfg(test)] mod b { fn y() {} }\nfn c() {}\n";
        assert_eq!(lines(src), 2);
    }

    #[test]
    fn overlapping_excluded_ranges_are_counted_once() {
        assert_eq!(merged(vec![]), 0);
        assert_eq!(merged(vec![(1, 4), (2, 3)]), 4);
        assert_eq!(merged(vec![(3, 5), (1, 2)]), 5);
        assert_eq!(merged(vec![(1, 2), (4, 5)]), 4);
        assert_eq!(merged(vec![(1, 3), (2, 6)]), 6);
    }

    #[test]
    fn a_source_the_parser_rejects_is_a_failure_and_never_a_zero() {
        let err = count("fn broken( {\n").unwrap_err();
        assert!(err.starts_with("line 1:"), "{err}");
    }
}
