//! Private functions nothing in the tree names, counted across every crate at once.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use proc_macro2::TokenTree;
use syn::visit::Visit;

use crate::gates::metrics::prodlines;

use crate::run::report::Finding;
use crate::run::verdicts::Reads;
use crate::run::{Ctx, Gate, Group, Kind, Outcome};

mod fns;
use fns::Fns;

/// The `dead` gate: private functions that nothing in the tree names.
pub const GATE: Gate = Gate::new(
    "dead",
    Group::OptIn,
    Kind::Binary(check),
    "a function defined in this crate that nothing in it names",
)
.reading(Reads::tree("dead-v1"));

fn check(ctx: &Ctx) -> Result<Outcome, String> {
    let (defined, named) = read_tree(ctx)?;
    if defined.is_empty() {
        return Err("no function was found, so nothing was measured".to_string());
    }
    let findings = unreached(&defined, &named);
    Ok(Outcome::of(findings))
}

/// A definition is unreached when the tree names it no more often than it is defined, since each
/// definition names itself once.
fn unreached(defined: &Defined, named: &BTreeMap<String, u64>) -> Vec<Finding> {
    let mut found: Vec<Finding> = defined
        .iter()
        .filter(|(name, sites)| {
            named.get(name.as_str()).copied().unwrap_or_default()
                <= u64::try_from(sites.len()).unwrap_or(u64::MAX)
        })
        .flat_map(|(name, sites)| {
            sites.iter().map(move |(file, line)| {
                Finding::at(file, "nothing in this crate names this function")
                    .line(*line)
                    .item(name)
            })
        })
        .collect();
    Finding::sort_by_place(&mut found);
    found
}

/// Every identifier the tree mentions and how often, read from tokens so a comment is not a use.
/// The `wrappers` gate uses it to settle that a wrapper's one call is the only use of its name.
/// # Errors
/// When a source cannot be read, or one that a crate compiles does not parse.
pub fn names_in_tree(ctx: &Ctx) -> Result<BTreeMap<String, u64>, String> {
    read_tree(ctx).map(|(_, named)| named)
}

/// Each private function the tree defines, and every name it mentions. Names in `*_tests.rs` files
/// count too, since `for_each_source` leaves those files out.
fn read_tree(ctx: &Ctx) -> Result<(Defined, BTreeMap<String, u64>), String> {
    let mut defined = Defined::new();
    let mut named = BTreeMap::new();
    for (shown, found) in crate::gates::metrics::prodlines::for_each_source(ctx, &read)? {
        crate::gates::metrics::prodlines::filed(&mut defined, &shown, found.defined);
        tally(&mut named, found.named);
    }
    tally(&mut named, names_in_test_files(&ctx.root)?);
    Ok((defined, named))
}

/// Where each name is defined: the file and the line of every site.
type Defined = BTreeMap<String, Vec<(Rc<str>, u32)>>;

fn tally(into: &mut BTreeMap<String, u64>, from: BTreeMap<String, u64>) {
    for (name, count) in from {
        let total = into.entry(name).or_default();
        *total = total.saturating_add(count);
    }
}

/// Identifiers in the test files `for_each_source` sets aside; their definitions are not judged.
fn names_in_test_files(root: &std::path::Path) -> Result<BTreeMap<String, u64>, String> {
    let mut named: BTreeMap<String, u64> = BTreeMap::new();
    let files = crate::project::walk(
        root,
        &|name| !crate::project::SKIPPED.contains(&name),
        &|name, path| {
            crate::gates::metrics::prodlines::is_test_file(name)
                && !crate::project::is_compile_fail_fixture(path)
        },
    )?;
    for path in files {
        let Ok(src) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(found) = read(&src) else { continue };
        tally(&mut named, found.named);
    }
    Ok(named)
}

/// What one file defines, and how often each identifier appears in it. Counted from tokens rather
/// than call expressions, so a call inside a macro still counts.
#[derive(Debug, Default, PartialEq, Eq)]
struct Read {
    defined: Vec<(String, u32)>,
    named: BTreeMap<String, u64>,
}

fn read(src: &str) -> Result<Read, String> {
    let mut file = prodlines::parse_rust(src)?;
    // A test module ships nothing, and what a `pub` module holds may be called from outside.
    let unjudged = |module: &syn::ItemMod| {
        prodlines::is_test_gated(&module.attrs) || !matches!(module.vis, syn::Visibility::Inherited)
    };
    prodlines::drop_gated(&mut file.items, &unjudged);
    let mut found = Read::default();
    let mut walk = Fns::default();
    walk.visit_file(&file);
    found.defined = walk.defined;
    let stream: proc_macro2::TokenStream = src
        .parse()
        .map_err(|e| format!("cannot read the token stream: {e}"))?;
    idents(stream, &mut found.named);
    Ok(found)
}

/// Counts every identifier in the stream, definitions included.
fn idents(stream: proc_macro2::TokenStream, into: &mut BTreeMap<String, u64>) {
    for tree in stream {
        if let TokenTree::Group(group) = tree {
            idents(group.stream(), into);
        } else if let Some(name) = named(&tree) {
            let total = into.entry(name).or_default();
            *total = total.saturating_add(1);
        }
    }
}

/// The name one token writes, if any. A string literal counts, since attributes such as
/// `#[serde(default = "f")]` name a function in a string.
fn named(tree: &TokenTree) -> Option<String> {
    match tree {
        TokenTree::Ident(ident) => Some(ident.to_string()),
        TokenTree::Literal(literal) => quoted_name(&literal.to_string()),
        TokenTree::Group(_) | TokenTree::Punct(_) => None,
    }
}

/// The last segment of a string literal that spells a path; any other string is prose.
fn quoted_name(literal: &str) -> Option<String> {
    let inner = literal.strip_prefix('"')?.strip_suffix('"')?;
    let last = inner.rsplit("::").next()?;
    let mut chars = last.chars();
    let first = chars.next()?;
    if !(first.is_ascii_alphabetic() || first == '_') {
        return None;
    }
    chars
        .all(|c| c.is_ascii_alphanumeric() || c == '_')
        .then(|| last.to_string())
}

/// Whether this source hands `name` to something outside the crate: `main`, a harness or binding
/// attribute, or a trait impl. A call graph cannot see those callers.
/// # Errors
/// When `src` does not parse as Rust.
pub fn is_entry_point(src: &str, name: &str) -> Result<bool, String> {
    entry(src, name).map(|look| look.found)
}

/// Every name the bodies of the functions called `name` in `src` write: the functions they may
/// call, read as the `dead` gate reads a crate, by name.
/// # Errors
/// When `src` does not parse as Rust.
pub fn named_by(src: &str, name: &str) -> Result<BTreeSet<String>, String> {
    let mut names = BTreeMap::new();
    for body in entry(src, name)?.bodies {
        idents(body, &mut names);
    }
    Ok(names.into_keys().collect())
}

fn entry<'a>(src: &str, name: &'a str) -> Result<Fns<'a>, String> {
    let mut look = Fns {
        name: Some(name),
        ..Fns::default()
    };
    look.visit_file(&prodlines::parse_rust(src)?);
    Ok(look)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::Held;

    /// Asserts that the names `src` defines are `expected`, and names `case` when they are not.
    fn assert_defined(src: &str, expected: &[&str], case: &str) {
        let found = read(src).unwrap();
        let names: Vec<&str> = found
            .defined
            .iter()
            .map(|(name, _)| name.as_str())
            .collect();
        assert_eq!(names, expected, "{case}");
    }

    /// The laws of a proofhouse design are called by the checker alone, so none is dead; a
    /// helper beside the design that nothing names still is.
    #[test]
    fn each_method_of_a_proofhouse_design_is_run_by_the_checker() {
        let src = "#[cfg(proofhouse)]\nmod proofs {\n    #[design]\n    impl Meter {\n        \
                   #[action]\n        fn delete_or_restore(&mut self) {}\n        #[invariant]\n        \
                   fn booked_once(&self) -> bool { true }\n    }\n    fn unused() {}\n}\n";
        assert_defined(src, &["unused"], "a helper beside a design");
    }

    #[test]
    fn a_method_bound_to_another_language_is_called_from_outside_this_crate() {
        for block in fns::BY_BLOCK {
            let src = format!(
                "#[{block}]\nimpl Thing {{\n    fn to_arrow(&self) {{}}\n    fn schema(&self) {{}}\n}}\n"
            );
            assert_defined(&src, &[], block);
        }
        // The control: an ordinary block is still judged.
        assert_defined(
            "impl Thing {\n    fn to_arrow(&self) {}\n}\n",
            &["to_arrow"],
            "ordinary",
        );
    }

    #[test]
    fn a_function_another_language_or_the_runtime_calls_is_not_dead() {
        let runtime = ["panic_handler", "alloc_error_handler"];
        for named in ["pyfunction", "pymodule", "wasm_bindgen", "napi"]
            .into_iter()
            .chain(runtime)
        {
            let src = format!("#[{named}]\nfn build(x: u8) -> u8 {{ x }}\n");
            assert_defined(&src, &[], named);
        }
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_name_is_counted_once_for_each_mention_in_a_source_or_a_test_file() {
        type Reads = fn(&Ctx) -> Result<BTreeMap<String, u64>, String>;
        type Case<'a> = (
            &'a str,
            Reads,
            Vec<(&'a str, &'a str)>,
            &'a [(&'a str, u64)],
        );
        let tests: Reads = |ctx| names_in_test_files(&ctx.root);
        let manifest = ("Cargo.toml", "[package]\nname = \"p\"\n");
        let cases: [Case<'_>; 5] = [
            (
                "dead-names-summed",
                names_in_tree,
                vec![
                    manifest,
                    ("src/lib.rs", "fn helper() {}\n"),
                    ("src/lib_tests.rs", "fn t() { helper(); }\n"),
                ],
                &[("helper", 2), ("t", 1)],
            ),
            (
                "dead-names-source-only",
                names_in_tree,
                vec![
                    manifest,
                    ("src/lib.rs", "fn helper() {}\nfn caller() { helper(); }\n"),
                ],
                &[("caller", 1), ("helper", 2)],
            ),
            ("dead-names-empty", names_in_tree, vec![manifest], &[]),
            // A test file that does not parse is stepped over rather than ending the read.
            (
                "dead-unparsable-tests",
                tests,
                vec![
                    manifest,
                    ("src/a_tests.rs", "fn broken( {\n"),
                    ("src/z_tests.rs", "fn t() { used(); }\n"),
                ],
                &[("t", 1), ("used", 1)],
            ),
            // A helper called only from a sibling test file is reached.
            (
                "dead-sibling-tests",
                tests,
                vec![
                    manifest,
                    ("src/lib.rs", "fn helper() {}\nfn used() { helper(); }\n"),
                    ("src/lib_tests.rs", "fn t() { used(); }\n"),
                ],
                &[("t", 1), ("used", 1)],
            ),
        ];
        for (name, reads, files, expected) in cases {
            let mut named = reads(&Held::tree(name, &files)).unwrap();
            named.remove("fn");
            let expected = crate::testdir::keyed(expected);
            assert_eq!(
                named, expected,
                "every name but the keyword `fn`, in {name}"
            );
        }
    }

    #[test]
    fn a_method_a_trait_impl_names_is_treated_as_reached() {
        let src = "struct S;\ntrait T { fn go(&self); }\nimpl T for S { fn go(&self) {} }\n";
        assert!(is_entry_point(src, "go").unwrap());
    }

    #[test]
    fn a_method_on_an_inherent_impl_is_not_vetoed_by_the_trait_rule() {
        let src = "struct S;\nimpl S { fn go(&self) {} }\n";
        assert!(!is_entry_point(src, "go").unwrap());
    }

    #[test]
    fn a_trait_impl_that_does_not_name_the_method_vetoes_nothing() {
        let src = "struct S;\ntrait T { fn other(&self); }\nimpl T for S { fn other(&self) {} }\n";
        assert!(!is_entry_point(src, "go").unwrap());
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn the_gate_reports_each_function_nothing_names_and_passes_every_other() {
        type Case<'a> = (&'a str, Vec<(&'a str, &'a str)>, &'a [&'a str]);
        let cases: [Case<'_>; 3] = [
            (
                "dead-gate-sibling",
                vec![
                    ("src/lib.rs", "fn helper() {}\nfn main() {}\n"),
                    ("src/lib_tests.rs", "fn t() { helper(); }\n"),
                ],
                &[],
            ),
            (
                "dead-gate",
                vec![(
                    "src/lib.rs",
                    "fn helper() {}\nfn used() {}\nfn caller() { used(); }\nfn main() { caller(); }\n",
                )],
                &["src/lib.rs:1: helper: nothing in this crate names this function"],
            ),
            (
                "dead-gate-clean",
                vec![("src/lib.rs", "fn used() {}\nfn main() { used(); }\n")],
                &[],
            ),
        ];
        for (name, mut files, dead) in cases {
            files.push(("Cargo.toml", "[package]\nname = \"p\"\n"));
            let outcome = check(&Held::tree(name, &files)).unwrap();
            let rendered: Vec<String> = outcome.findings.iter().map(Finding::render).collect();
            assert_eq!(rendered, dead, "{name}");
            let verdict = match dead {
                [] => Outcome::passed(),
                [..] => Outcome::failed(outcome.findings.clone()),
            };
            assert_eq!(outcome, verdict, "{name}");
        }
    }

    /// An empty tree measured nothing, which is not the same as nothing being dead.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_tree_with_no_function_in_it_could_not_run() {
        let ctx = Held::tree(
            "dead-gate-empty",
            &[
                ("Cargo.toml", "[package]\nname = \"p\"\n"),
                ("src/lib.rs", ""),
            ],
        );
        assert_eq!(
            check(&ctx).map(|outcome| outcome.passed),
            Err("no function was found, so nothing was measured".to_string())
        );
    }

    fn sites(of: &[(&str, &str, u32)]) -> Defined {
        let mut defined = Defined::new();
        for (name, file, line) in of {
            defined
                .entry((*name).to_string())
                .or_default()
                .push(((*file).into(), *line));
        }
        defined
    }

    /// A name used no more often than it is defined is unreached, and one defined twice is
    /// reported at both sites.
    #[test]
    fn a_name_used_no_more_often_than_it_is_defined_is_unreached_at_each_site() {
        let cases = [
            (
                vec![("helper", "src/a.rs", 4), ("used", "src/a.rs", 9)],
                vec![("helper", 1), ("used", 2)],
                vec!["src/a.rs:4: helper: nothing in this crate names this function"],
            ),
            (
                vec![("parse", "src/b.rs", 7), ("parse", "src/a.rs", 3)],
                vec![("parse", 2)],
                vec![
                    "src/a.rs:3: parse: nothing in this crate names this function",
                    "src/b.rs:7: parse: nothing in this crate names this function",
                ],
            ),
        ];
        for (defined, named, expected) in cases {
            let named = crate::run::baseline::Series::of(&named).0;
            let found: Vec<String> = (unreached(&sites(&defined), &named).iter())
                .map(Finding::render)
                .collect();
            assert_eq!(found, expected, "{defined:?}");
        }
    }

    /// A crate `p` with an empty `src/`, in its own scratch directory.
    #[cfg(unix)]
    fn crate_p(name: &str) -> crate::testdir::Scratch {
        let dir = crate::testdir::make(name);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("Cargo.toml"), "[package]\nname = \"p\"\n").unwrap();
        dir
    }

    #[cfg(unix)]
    #[test]
    fn a_test_file_that_cannot_be_opened_is_stepped_over_rather_than_ending_the_read() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate_p("dead-unreadable-tests");
        let locked = dir.join("src/a_tests.rs");
        std::fs::write(&locked, "fn t() { hidden(); }\n").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        std::fs::write(dir.join("src/z_tests.rs"), "fn t() { used(); }\n").unwrap();
        let refused = std::fs::read_to_string(&locked).is_err();
        let named = names_in_test_files(&dir);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(refused, "this proves nothing while the file still opens");
        let named = named.unwrap();
        assert_eq!(named.get("used"), Some(&1));
        assert_eq!(named.get("hidden"), None);
    }

    #[test]
    fn only_a_private_function_nothing_outside_the_crate_reaches_is_judged() {
        let cases: [(&str, &[&str]); 17] = [
            ("fn f() {}\n", &["f"]),
            // A public function is somebody else's to call.
            ("pub fn f() {}\n", &[]),
            ("pub(crate) fn f() {}\n", &[]),
            ("pub mod m {\n    fn f() {}\n}\n", &[]),
            // A private module hides nothing, and its end restores the outer scope.
            ("mod m {\n    fn f() {}\n}\nfn g() {}\n", &["f", "g"]),
            ("pub mod m {\n    fn f() {}\n}\nfn g() {}\n", &["g"]),
            // A trait method is reached through the trait; an inherent method is judged.
            (
                "struct S;\nimpl Iterator for S {\n    fn next(&mut self) {}\n}\n",
                &[],
            ),
            ("struct S;\nimpl S {\n    fn f(&self) {}\n}\n", &["f"]),
            ("#[cfg(test)]\nmod tests {\n    fn helper() {}\n}\n", &[]),
            // Something outside the crate calls each of these.
            ("fn main() {}\n", &[]),
            ("#[no_mangle]\nfn hook() {}\n", &[]),
            ("#[tokio::test]\nfn t() {}\n", &[]),
            ("#[kani::proof]\nfn p() {}\n", &[]),
            ("#[proc_macro_derive(D)]\nfn d() {}\n", &[]),
            // The author told rustc the function is uncalled.
            ("#[expect(dead_code)]\nfn probe() {}\n", &[]),
            ("#[allow(dead_code, unused)]\nfn probe() {}\n", &[]),
            ("#[allow(unused_mut)]\nfn probe() {}\n", &["probe"]),
        ];
        for (src, expected) in cases {
            assert_defined(src, expected, src);
        }
        // Edition 2024 wraps an exported symbol's attribute in `unsafe(..)`.
        for exported in ["no_mangle", "export_name = \"hook\""] {
            let src = format!("#[unsafe({exported})]\nunsafe extern \"system\" fn hook() {{}}\n");
            assert_defined(&src, &[], exported);
        }
    }

    #[test]
    fn a_harness_is_an_entry_point_and_an_ordinary_function_is_not() {
        assert!(is_entry_point("#[kani::proof]\nfn p() {}\n", "p").unwrap());
        assert!(is_entry_point("#[test]\nfn t() {}\n", "t").unwrap());
        assert!(is_entry_point("fn main() {}\n", "main").unwrap());
        assert!(!is_entry_point("fn plain() {}\n", "plain").unwrap());
    }

    #[test]
    fn a_bounded_proof_harness_is_an_entry_point() {
        assert!(is_entry_point("#[laws::bounded]\nfn b() {}\n", "b").unwrap());
    }

    /// A body's names are the callees of an export; a byte order mark and a `#!` line shift none.
    #[test]
    fn the_names_a_body_writes_are_read_from_that_body_alone() {
        let src = "\u{feff}#!/usr/bin/env run\nfn go() { read(1); S::mount(); }\nfn other() { lonely(); }\n\
                   struct S;\nimpl S { fn go(&self) { self.free() } }\n";
        let names = named_by(src, "go").unwrap();
        for name in ["read", "S", "mount", "free"] {
            assert!(names.contains(name), "{name}");
        }
        assert!(!names.contains("lonely"));
        assert!(!names.contains("go"));
        assert_eq!(named_by(src, "absent").unwrap(), BTreeSet::new());
    }

    /// The shape of a JNI export: another language calls it by its symbol, never this crate.
    #[test]
    fn a_symbol_exported_in_the_edition_2024_form_is_an_entry_point() {
        let jni = "#[unsafe(no_mangle)]\nunsafe extern \"system\" fn Java_a_B_c() {}\n";
        assert!(is_entry_point(jni, "Java_a_B_c").unwrap());
        let named = "#[unsafe(export_name = \"c\")]\nextern \"C\" fn c() {}\n";
        assert!(is_entry_point(named, "c").unwrap());
        // The control: `unsafe(..)` around an attribute that exports nothing excuses nothing.
        let placed = "#[unsafe(link_section = \".x\")]\nfn placed() {}\n";
        assert!(!is_entry_point(placed, "placed").unwrap());
        let benched = "#[unsafe(bench)]\nfn benched() {}\n";
        assert!(!is_entry_point(benched, "benched").unwrap());
    }

    #[test]
    fn a_marked_function_does_not_excuse_the_one_beside_it() {
        let src = "#[kani::proof]\nfn proved() {}\nfn plain() {}\n";
        assert!(is_entry_point(src, "proved").unwrap());
        assert!(!is_entry_point(src, "plain").unwrap());
    }

    #[test]
    fn a_method_carrying_the_attribute_is_found_as_well_as_a_free_function() {
        let src = "impl S {\n    #[test]\n    fn m() {}\n    fn plain() {}\n}\n";
        assert!(is_entry_point(src, "m").unwrap());
        assert!(!is_entry_point(src, "plain").unwrap());
        assert!(!is_entry_point(src, "absent").unwrap());
    }

    /// Answering "no" for a file that cannot be parsed would record the entity as debt.
    #[test]
    fn a_source_that_does_not_parse_is_an_error_rather_than_an_answer() {
        assert!(is_entry_point("fn f( {\n", "f").is_err());
    }

    #[test]
    fn a_name_is_counted_everywhere_it_appears_including_inside_a_macro() {
        let found = read("fn f() {}\nfn g() { println!(\"{}\", f()); }\n").unwrap();
        assert_eq!(found.named.get("f"), Some(&2));
        assert_eq!(found.named.get("g"), Some(&1));
    }

    #[test]
    fn a_function_an_attribute_names_in_a_string_counts_as_called() {
        let src = "#[derive(Deserialize)]\nstruct S {\n    \
                   #[serde(default = \"default_true\")]\n    a: bool,\n}\n\
                   fn default_true() -> bool { true }\n";
        let found = read(src).unwrap();
        assert_eq!(found.named.get("default_true"), Some(&2));
    }

    #[test]
    fn a_path_in_a_string_names_its_last_segment() {
        assert_eq!(quoted_name("\"a::b::helper\""), Some("helper".to_string()));
        assert_eq!(quoted_name("\"helper\""), Some("helper".to_string()));
        assert_eq!(quoted_name("\"not a name\""), None);
        assert_eq!(quoted_name("\"9lives\""), None);
        assert_eq!(quoted_name("42"), None);
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_file_the_parser_rejects_stops_the_dead_gate() {
        assert!(read("fn f( {\n").is_err());
        // The parser drops a shebang line, which the token stream still reads.
        let err = read("#!/bin/sh \"\nfn f() {}\n").unwrap_err();
        assert!(err.starts_with("cannot read the token stream"), "{err}");
        let missing = crate::testdir::make("dead-missing").join("missing");
        assert!(names_in_test_files(&missing).is_err());
    }
}
