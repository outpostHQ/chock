//! The `modcheck` gate: every `mod x;` names a file, since a missing one aborts `cargo fmt --all`,
//! and every module file is declared, since rustc never compiles one that is not.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::gates::source::targets::TARGET_DIRS;
use crate::project;
use crate::run::report::Finding;
use crate::run::verdicts::Reads;
use crate::run::{Ctx, Gate, Group, Inspection, Kind};

mod expand;
mod walk;
mod walked;
use walked::walked;

/// Counts each `mod` declaration with no file, and each module file that no `mod` declares.
pub const GATE: Gate = Gate::new(
    "modcheck",
    Group::Gates,
    Kind::Debt {
        inspect,
        unit: "orphan module file(s)",
    },
    "every `mod` declaration names a file, and every module file is declared",
)
.reading(Reads::tree("modcheck-v1"));

/// Marks a file whose modules come from `include!`, codegen or a macro; the directory it owns is
/// exempt in both directions.
const WAIVER: &str = "chock:modcheck-exempt";

fn inspect(ctx: &Ctx) -> Result<Inspection, String> {
    inspected(&Tree(read(&ctx.root)?))
}

/// Every file the check reads, keyed by its root-relative path with forward slashes.
#[derive(Debug, Default, Clone)]
struct Tree(BTreeMap<String, Option<String>>);

impl Tree {
    /// The file's text, or `None` when it is absent or not UTF-8; `has` still counts the latter.
    fn get(&self, path: &str) -> Option<&str> {
        self.0.get(path)?.as_deref()
    }

    fn has(&self, path: &str) -> bool {
        self.0.contains_key(path)
    }

    fn paths(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }

    /// Crate directories, deepest first so a nested crate claims its own files. Fixture crates are
    /// left out, as cargo builds nothing there.
    fn crates(&self) -> Vec<String> {
        let mut dirs: Vec<String> = self.paths().filter_map(project::crate_dir).collect();
        let fixtures = project::fixture_crates(&dirs);
        dirs.retain(|dir| !fixtures.contains(dir));
        dirs.sort_by_key(|dir| std::cmp::Reverse(dir.len()));
        dirs
    }
}

/// Every `.rs` file and manifest under the root, `None` for one that is not UTF-8. Shared with
/// `features` so both gates judge the same tree.
pub(super) fn read(root: &Path) -> Result<BTreeMap<String, Option<String>>, String> {
    project::walk(
        root,
        &|name| !project::SKIPPED.contains(&name) && !project::FIXTURE_DIRS.contains(&name),
        &|name, path| project::is_manifest_or_rust(name) && !project::is_compile_fail_fixture(path),
    )
    .and_then(|paths| project::read_tree(root, paths))
}

/// One `mod` that names a file of its own, and where that file is looked for.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Decl {
    /// The module name without any `r#`, so `mod r#async;` is looked for in `async.rs`.
    name: String,
    /// The directory holding `<name>.rs` or `<name>/mod.rs`.
    dir: String,
    /// The files a `#[path]` names, replacing both candidates. Several when a `cfg_attr` sets one
    /// per target, since chock builds for none of them.
    redirects: Vec<String>,
    line: u32,
}

#[cfg(test)]
fn faults(tree: &Tree) -> Result<Vec<Finding>, String> {
    let found = inspected(tree)?;
    let mut findings: Vec<Finding> = found.blockers.into_iter().chain(found.debt).collect();
    findings.sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
    Ok(findings)
}

/// What the walk from every target root found.
#[derive(Default)]
pub(crate) struct Reach {
    /// Each file a root reaches by `mod`, `#[path]` or `include!`.
    reached: BTreeSet<String>,
    /// The directory of each file marked exempt.
    waived: Vec<String>,
    /// Each `mod` that names no file.
    absent: Vec<Finding>,
}

impl Reach {
    fn waives(&self, path: &str) -> bool {
        let holds = |dir: &String| project::under(path, dir).is_some();
        self.waived.iter().any(holds)
    }

    /// Whether a cargo target compiles `path`, as far as the tree says.
    pub(crate) fn compiles(&self, path: &str) -> bool {
        self.reached.contains(path) || self.waives(path)
    }
}

/// What the targets under `root` compile. A tree with no manifest compiles nothing.
pub(crate) fn reach(root: &Path) -> Result<Reach, String> {
    let tree = Tree(read(root)?);
    walked(&tree, &tree.crates())
}

fn inspected(tree: &Tree) -> Result<Inspection, String> {
    let crates = tree.crates();
    if crates.is_empty() {
        return Err("no Cargo.toml under the project root".to_string());
    }
    let reach = walked(tree, &crates)?;
    let debt = tree
        .paths()
        .filter(|path| Path::new(path).extension().is_some_and(|ext| ext == "rs"))
        .filter(|path| !reach.reached.contains(*path))
        .filter(|path| compiled(&crates, path))
        .filter(|path| project::is_crate_code(path, &crates))
        .filter(|path| !reach.waives(path))
        .map(undeclared)
        .collect();
    Ok(Inspection {
        debt,
        blockers: reach.absent,
    })
}

/// A file nothing declares is never compiled, so its errors surface only once someone declares it.
const ORPHAN: &str = "no `mod` declaration reaches this file — rustc never compiles it";

fn undeclared(path: &str) -> Finding {
    Finding::at(path, ORPHAN)
}

/// Whether cargo compiles this file at all. `crates` is deepest first, so a file inside a nested
/// crate is judged against that crate's layout and not the workspace's.
fn compiled(crates: &[String], path: &str) -> bool {
    let rest = crates.iter().find_map(|dir| project::under(path, dir));
    rest.is_some_and(|rest| {
        rest == "build.rs"
            || TARGET_DIRS
                .iter()
                .any(|dir| project::under(rest, dir).is_some())
    })
}

/// `.` and `..` resolved, so a `#[path]` reaching out of its own directory still matches a key.
fn normalise(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

/// A file to walk, and the directory its `mod` declarations look in.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Site {
    path: String,
    base: String,
}

/// The text of a string literal; `None` for any other expression.
pub(crate) fn literal(value: &syn::Expr) -> Option<String> {
    let syn::Expr::Lit(syn::ExprLit {
        lit: syn::Lit::Str(text),
        ..
    }) = value
    else {
        return None;
    };
    Some(text.value())
}

/// Matches `shape` against every window of `width` tokens, then recurses into each group with
/// `deeper`.
fn scanned(
    tokens: &proc_macro2::TokenStream,
    width: usize,
    shape: &dyn Fn(&[proc_macro2::TokenTree]) -> Option<String>,
    deeper: &dyn Fn(&proc_macro2::TokenStream) -> Vec<String>,
) -> Vec<String> {
    let trees: Vec<proc_macro2::TokenTree> = tokens.clone().into_iter().collect();
    let mut found: Vec<String> = trees.windows(width).filter_map(shape).collect();
    for tree in &trees {
        if let proc_macro2::TokenTree::Group(group) = tree {
            found.extend(deeper(&group.stream()));
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::walk::reaches;
    use super::walked::{Role, base_dir};
    use super::*;

    fn names(found: &[Decl]) -> Vec<&str> {
        found.iter().map(|decl| decl.name.as_str()).collect()
    }

    fn decls(src: &str) -> Vec<Decl> {
        reaches(src, "src", "src").unwrap().decls
    }

    fn spliced(src: &str) -> Vec<Site> {
        reaches(src, "src", "src/generated").unwrap().spliced
    }

    fn tree(files: &[(&str, &str)]) -> Tree {
        Tree(crate::gates::testing::keyed_texts(files, |src| {
            Some(src.to_string())
        }))
    }

    /// `modcheck` finds nothing in `files`: every file there is reached.
    fn reached(files: &[(&str, &str)]) {
        assert_eq!(rendered(files), Vec::<String>::new(), "{files:?}");
    }

    /// What `modcheck` reports in `files`, under an empty `Cargo.toml` where they hold none.
    fn rendered(files: &[(&str, &str)]) -> Vec<String> {
        let manifest = files.iter().any(|(path, _)| *path == "Cargo.toml");
        let empty: &[(&str, &str)] = if manifest { &[] } else { &[("Cargo.toml", "")] };
        Finding::rendered(&faults(&tree(&[empty, files].concat())).unwrap())
    }

    /// Each `mod x;` is found, plain, qualified, under a cfg, or beside a comment or inline module;
    /// an inline module, a word starting with `mod`, or a `mod` in a string or comment is not.
    #[test]
    fn each_file_declaration_is_found_and_nothing_else() {
        let none: &[&str] = &[];
        for (src, declared) in [
            (
                "mod a;\npub mod b;\npub(crate) mod c;\n    pub(super) mod d;\n",
                &["a", "b", "c", "d"][..],
            ),
            ("mod inline {\n    fn f() {}\n}\n", none),
            ("mod inline {\n    fn f() {}\n}\nmod later;\n", &["later"]),
            (
                "#[cfg(feature = \"tabular\")]\nmod df_json;\n",
                &["df_json"],
            ),
            ("struct Model;\nfn modify(x: u8) -> u8 { x }\n", none),
            (
                "// mod commented;\nconst S: &str = \"mod quoted;\";\nmod real;\n",
                &["real"],
            ),
            ("mod parser; // the one that matters\n", &["parser"]),
        ] {
            assert_eq!(names(&decls(src)), declared, "{src}");
        }
    }

    #[test]
    fn a_path_attribute_declares_the_file_it_points_at() {
        let src = "#[path = \"loom/cas_gc_race.rs\"]\nmod cas_gc_race;\nmod ordinary;\n";
        let found = decls(src);
        let redirects = &found.first().unwrap().redirects;
        assert_eq!(redirects, &["src/loom/cas_gc_race.rs"]);
        assert_eq!(found.get(1).unwrap().redirects, Vec::<String>::new());
        assert_eq!(names(&found), ["cas_gc_race", "ordinary"]);
    }

    #[test]
    fn a_redirected_module_is_credited_to_its_file_not_its_name() {
        let found = decls("#[path = \"elsewhere/on_disk.rs\"]\nmod other_name;\n");
        let redirects = &found.first().unwrap().redirects;
        assert_eq!(redirects, &["src/elsewhere/on_disk.rs"]);
        reached(&[
            (
                "src/lib.rs",
                "#[path = \"elsewhere/on_disk.rs\"]\nmod other_name;\n",
            ),
            ("src/elsewhere/on_disk.rs", ""),
        ]);
    }

    /// A path attribute applies only to the next declaration, past an attribute between the two.
    #[test]
    fn a_path_attribute_applies_only_to_the_next_declaration() {
        let between = decls("#[path = \"a/one.rs\"]\n#[cfg(test)]\n\nmod first;\n");
        assert_eq!(between.first().unwrap().redirects, ["src/a/one.rs"]);
        let found = decls("#[path = \"a/one.rs\"]\nmod first;\nmod second;\n");
        assert_eq!(found.first().unwrap().redirects, ["src/a/one.rs"]);
        assert_eq!(found.get(1).unwrap().redirects, Vec::<String>::new());
        assert_eq!(found.get(1).unwrap().dir, "src");
    }

    #[test]
    fn a_path_set_per_target_by_cfg_attr_reaches_every_file_it_could_name() {
        let src = "#[cfg_attr(target_arch = \"wasm32\", path = \"decode/wasm.rs\")]\n\
                   #[cfg_attr(not(target_arch = \"wasm32\"), path = \"decode/native.rs\")]\n\
                   mod wrapper;\n";
        let found = decls(src);
        assert_eq!(
            found.first().unwrap().redirects,
            ["src/decode/wasm.rs", "src/decode/native.rs"]
        );
        reached(&[
            ("src/lib.rs", src),
            ("src/decode/wasm.rs", ""),
            ("src/decode/native.rs", ""),
        ]);
    }

    #[test]
    fn an_inline_module_given_a_path_looks_for_its_children_there() {
        let src = "#[path = \"elsewhere\"]\nmod named { mod child; }\n";
        let found = decls(src);
        assert_eq!(found.first().unwrap().name, "child");
        assert_eq!(found.first().unwrap().dir, "src/elsewhere");
    }

    /// A tree passes with a module a macro declares or names, a child of an inline or keyword
    /// module, a file cargo never compiles, a directory of no Rust, or a waived file both ways.
    #[test]
    fn each_tree_whose_declarations_and_files_agree_passes() {
        let cfg_if = "cfg_if! { if #[cfg(feature = \"s3\")] { mod s3; } else { mod fs; } }\n";
        let trees: [&[(&str, &str)]; 7] = [
            &[("src/lib.rs", cfg_if), ("src/s3.rs", ""), ("src/fs.rs", "")],
            &[("src/lib.rs", "build_me! { mod never_written; }\n")],
            &[
                ("src/lib.rs", "mod r#if {\n    mod inner;\n}\n"),
                ("src/if/inner.rs", ""),
            ],
            &[
                ("src/lib.rs", "mod wrap {\n    mod leaf;\n}\n"),
                ("src/wrap/leaf.rs", ""),
            ],
            &[("src/lib.rs", ""), ("docs/sample.rs", "")],
            &[("src/lib.rs", ""), ("src/snapshots/one.snap", "")],
            &[
                ("src/lib.rs", "// chock:modcheck-exempt\nmod nowhere;\n"),
                ("src/generated.rs", ""),
            ],
        ];
        for files in trees {
            reached(files);
        }
    }

    /// The findings for a crate whose root holds `lib`, beside the `nested` files and an empty file
    /// at each of `paths`.
    fn rooted(lib: &str, nested: &[(&str, &str)], paths: &[&str]) -> Vec<String> {
        let root = [("src/lib.rs", lib)];
        let empty = paths.iter().map(|path| (*path, ""));
        rendered(
            &root
                .into_iter()
                .chain(nested.iter().copied())
                .chain(empty)
                .collect::<Vec<_>>(),
        )
    }

    fn orphan(path: &str) -> String {
        format!("{path}: {ORPHAN}")
    }

    #[test]
    fn a_local_macro_declares_one_module_for_each_name_its_call_passes() {
        let lib = "macro_rules! shapes {\n    ($($m:ident $label:literal,)*) => {\n        \
                   $(pub mod $m;)*\n        pub const LABELS: &[&str] = &[$($label),*];\n    \
                   };\n}\n\nshapes! {\n    circle \"Circle\",\n    square \"Square\",\n}\n";
        let paths = ["src/circle/edge.rs", "src/square.rs", "src/triangle.rs"];
        assert_eq!(
            rooted(lib, &[("src/circle/mod.rs", "mod edge;\n")], &paths),
            [orphan("src/triangle.rs")]
        );
    }

    #[test]
    fn only_the_names_bound_to_the_declared_variable_become_modules() {
        let lib = "macro_rules! routes {\n    ($($m:ident => $handler:ident),* $(,)?) => \
                   { $(mod $m;)* };\n}\nroutes!(users => list, posts => show,);\n";
        let paths = ["src/users.rs", "src/posts.rs", "src/list.rs", "src/show.rs"];
        assert_eq!(
            rooted(lib, &[], &paths),
            [orphan("src/list.rs"), orphan("src/show.rs")]
        );
    }

    #[test]
    fn the_first_arm_that_matches_a_call_declares_its_modules() {
        let lib = "macro_rules! pick {\n    (only $m:ident) => { mod $m; };\n    \
                   ($($m:ident)*) => { $(mod $m;)* };\n}\npick!(only a);\npick!(b c);\n";
        let paths = ["src/a.rs", "src/b.rs", "src/c.rs", "src/only.rs"];
        assert_eq!(rooted(lib, &[], &paths), [orphan("src/only.rs")]);
    }

    #[test]
    fn a_module_a_macro_call_declares_resolves_from_the_call() {
        let lib = "macro_rules! one {\n    ($m:ident) => { mod $m; };\n}\nmod outer {\n    \
                   one!(inner);\n}\n";
        assert_eq!(
            rooted(lib, &[], &["src/outer/inner.rs"]),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_keyword_module_is_looked_for_under_the_name_without_its_escape() {
        assert_eq!(
            names(&decls("mod r#async;\nmod r#match;\n")),
            ["async", "match"]
        );
        reached(&[("src/lib.rs", "mod r#async;\n"), ("src/async.rs", "")]);
    }

    #[test]
    fn a_spliced_file_is_resolved_from_the_directory_of_the_file_that_splices_it() {
        assert_eq!(
            spliced("include!(\"prost.rs\");\n"),
            [Site {
                path: "src/generated/prost.rs".to_string(),
                base: "src".to_string(),
            }]
        );
    }

    #[test]
    fn a_splice_inside_an_inline_module_lands_in_that_module_not_the_file() {
        assert_eq!(
            spliced("mod proto {\n    include!(\"prost.rs\");\n}\n"),
            [Site {
                path: "src/generated/prost.rs".to_string(),
                base: "src/proto".to_string(),
            }]
        );
    }

    #[test]
    fn a_splice_naming_a_file_built_at_compile_time_reaches_nothing_in_the_tree() {
        assert_eq!(
            spliced("include!(concat!(env!(\"OUT_DIR\"), \"/gen.rs\"));\n"),
            []
        );
        assert_eq!(spliced("include_str!(\"table.rs\");\n"), []);
    }

    #[test]
    fn a_file_reached_only_by_include_is_not_dead_code() {
        reached(&[
            ("src/lib.rs", "mod generated;\n"),
            ("src/generated.rs", "include!(\"generated/prost.rs\");\n"),
            ("src/generated/prost.rs", ""),
        ]);
    }

    #[test]
    fn a_module_declared_inside_a_spliced_file_looks_from_the_module_it_was_spliced_into() {
        reached(&[
            ("src/lib.rs", "mod generated;\n"),
            (
                "src/generated/mod.rs",
                "mod proto {\n    include!(\"prost.rs\");\n}\n",
            ),
            ("src/generated/prost.rs", "mod part;\n"),
            ("src/generated/proto/part.rs", ""),
        ]);
    }

    #[test]
    fn a_declaration_reports_the_line_it_sits_on() {
        assert_eq!(decls("\n\nmod late;\n").first().unwrap().line, 3);
    }

    #[test]
    fn a_crate_root_owns_its_src_directory() {
        assert_eq!(
            base_dir("crates/c/src/lib.rs", Role::CrateRoot),
            "crates/c/src"
        );
        assert_eq!(base_dir("src/parser.rs", Role::Module), "src/parser");
    }

    #[test]
    fn a_mod_rs_file_shares_the_directory_it_sits_in() {
        assert_eq!(base_dir("src/gates/mod.rs", Role::Module), "src/gates");
    }

    /// A plain `mod` is looked for in two files, and one with a `#[path]` only where that points.
    #[test]
    fn a_mod_declared_with_no_file_behind_it_is_reported() {
        for (src, looked_for) in [
            ("mod parser;\n", "src/parser.rs or src/parser/mod.rs"),
            ("#[path = \"./gen//p.rs\"]\nmod parser;\n", "src/gen/p.rs"),
        ] {
            let want = format!(
                "src/lib.rs:{}: parser: names no file — looked for {looked_for}",
                src.lines().count()
            );
            assert_eq!(rendered(&[("src/lib.rs", src)]), [want], "{src}");
        }
    }

    /// A file no declaration reaches is reported, a stray one too, and a declaration such a file
    /// makes is not reported over it.
    #[test]
    fn a_file_no_declaration_reaches_is_reported_alone() {
        for (orphaned, src) in [
            ("orphan", ""),
            ("stray", ""),
            ("orphan", "mod also_missing;\n"),
        ] {
            let path = format!("src/{orphaned}.rs");
            let found = rendered(&[("src/lib.rs", ""), (&path, src)]);
            assert_eq!(found, [orphan(&path)], "{path}: {src}");
        }
    }

    #[test]
    fn a_module_file_named_mod_rs_satisfies_its_declaration() {
        reached(&[
            ("src/lib.rs", "mod gates;\n"),
            ("src/gates/mod.rs", "mod slop;\n"),
            ("src/gates/slop.rs", ""),
        ]);
    }

    #[test]
    fn a_nested_module_resolves_under_the_directory_its_parent_owns() {
        reached(&[
            ("src/lib.rs", "mod outer;\n"),
            ("src/outer.rs", "mod inner;\n"),
            ("src/outer/inner.rs", ""),
        ]);
    }

    #[test]
    fn a_crate_with_both_roots_resolves_its_modules_through_either() {
        reached(&[
            ("src/lib.rs", "mod cli;\n"),
            ("src/main.rs", "fn main() {}\n"),
            ("src/cli.rs", ""),
        ]);
    }

    #[test]
    fn an_integration_test_file_is_a_root_of_its_own() {
        reached(&[
            ("src/lib.rs", ""),
            ("tests/end_to_end.rs", "mod common;\n"),
            ("tests/common/mod.rs", ""),
        ]);
    }

    #[test]
    fn a_binary_under_src_bin_is_a_root_of_its_own() {
        reached(&[
            ("src/lib.rs", ""),
            ("src/bin/server.rs", "mod wiring;\n"),
            ("src/bin/wiring.rs", ""),
        ]);
    }

    #[test]
    fn a_directory_target_is_rooted_at_its_main_but_not_below_it() {
        reached(&[
            ("src/lib.rs", ""),
            ("examples/demo/main.rs", "mod steps;\n"),
            ("examples/demo/steps.rs", ""),
        ]);
    }

    #[test]
    fn a_stray_file_outside_src_is_left_alone_because_a_harness_may_read_it() {
        reached(&[
            ("src/lib.rs", ""),
            ("examples/demo/main.rs", ""),
            ("examples/demo/stray.rs", ""),
            ("tests/output/expected.rs", ""),
        ]);
    }

    #[test]
    fn a_build_script_is_a_root_whose_children_sit_beside_it() {
        reached(&[
            ("src/lib.rs", ""),
            ("build.rs", "mod codegen;\n"),
            ("codegen.rs", ""),
        ]);
        let outside = tree(&[
            ("one/Cargo.toml", ""),
            ("one/src/lib.rs", ""),
            ("loose/a.rs", ""),
        ]);
        assert_eq!(
            faults(&outside).unwrap(),
            [],
            "a file no crate holds is not compiled"
        );
    }

    #[test]
    fn a_path_attribute_reaching_out_of_its_own_directory_still_resolves() {
        reached(&[
            ("src/lib.rs", ""),
            (
                "tests/one.rs",
                "#[path = \"../shared/helper.rs\"]\nmod helper;\n",
            ),
            ("shared/helper.rs", ""),
        ]);
    }

    #[test]
    fn a_target_the_manifest_names_by_path_is_a_root() {
        reached(&[
            (
                "Cargo.toml",
                "[[bin]]\nname = \"tool\"\npath = \"src/tools/tool.rs\"\n",
            ),
            ("src/lib.rs", ""),
            ("src/tools/tool.rs", ""),
        ]);
    }

    #[test]
    fn a_nested_crate_is_judged_against_its_own_layout() {
        reached(&[
            ("Cargo.toml", "[workspace]\n"),
            ("crates/a/Cargo.toml", ""),
            ("crates/a/src/lib.rs", "mod inner;\n"),
            ("crates/a/src/inner.rs", ""),
        ]);
    }

    /// A shape once reported as a false orphan: a workspace member whose root holds a public
    /// inline module with no file of its own, and one child that has children in turn.
    #[test]
    fn a_public_inline_module_in_a_workspace_member_reaches_each_file_below_it() {
        let root = "pub mod handlers {\n    pub mod action;\n    pub mod landing;\n}\n";
        reached(&[
            ("Cargo.toml", "[workspace]\n"),
            ("crates/a/Cargo.toml", ""),
            ("crates/a/src/lib.rs", root),
            ("crates/a/src/handlers/action.rs", ""),
            ("crates/a/src/handlers/landing.rs", "mod page;\n"),
            ("crates/a/src/handlers/landing/page.rs", ""),
        ]);
    }

    #[test]
    fn a_target_compiles_what_a_root_reaches_and_what_a_waived_file_owns() {
        let files = [
            ("Cargo.toml", ""),
            ("src/lib.rs", "mod held;\n"),
            ("src/held.rs", ""),
            ("src/loose.rs", ""),
            ("tests/it.rs", "mod made;\n"),
            ("tests/made/mod.rs", "// chock:modcheck-exempt\n"),
            ("tests/made/by_a_macro.rs", ""),
            ("tests/ui/pass.rs", ""),
        ];
        let tree = tree(&files);
        let reach = walked(&tree, &tree.crates()).unwrap();
        let compiled: Vec<&str> = (files.iter().map(|(path, _)| *path))
            .filter(|path| reach.compiles(path))
            .collect();
        let expected = [
            "src/lib.rs",
            "src/held.rs",
            "tests/it.rs",
            "tests/made/mod.rs",
            "tests/made/by_a_macro.rs",
        ];
        assert_eq!(compiled, expected);
    }

    #[test]
    fn both_directions_of_a_module_fault_are_reported_in_one_run() {
        assert_eq!(
            rendered(&[("src/lib.rs", "mod parser;\n"), ("src/orphan.rs", "")]),
            [
                "src/lib.rs:1: parser: names no file — looked for src/parser.rs or src/parser/mod.rs",
                "src/orphan.rs: no `mod` declaration reaches this file — rustc never compiles it",
            ]
        );
    }

    /// Both roots declare `cli`; the finding below it shows the walk went on.
    #[test]
    fn a_file_the_walk_reaches_twice_does_not_stop_it_reaching_the_rest() {
        assert_eq!(
            rendered(&[
                ("src/lib.rs", "mod cli;\n"),
                ("src/main.rs", "mod cli;\n"),
                ("src/cli.rs", "mod deep;\n"),
                ("src/cli/deep.rs", "mod absent_one;\n"),
            ]),
            ["src/cli/deep.rs:1: absent_one: names no file — looked for \
                 src/cli/deep/absent_one.rs or src/cli/deep/absent_one/mod.rs"]
        );
    }

    /// A manifest target whose file was deleted queues a path with no source.
    #[test]
    fn a_queued_path_the_tree_holds_no_source_for_does_not_stop_the_walk() {
        assert_eq!(
            rendered(&[
                (
                    "Cargo.toml",
                    "[[bin]]\nname = \"tool\"\npath = \"src/absent_target.rs\"\n"
                ),
                ("src/lib.rs", "mod parser;\n"),
            ]),
            ["src/lib.rs:1: parser: names no file — looked for src/parser.rs or src/parser/mod.rs"]
        );
    }

    #[test]
    fn a_file_that_cannot_be_parsed_is_a_failure_to_run_not_a_pass() {
        let broken = tree(&[("Cargo.toml", ""), ("src/lib.rs", "fn f( {\n")]);
        assert!(
            faults(&broken)
                .unwrap_err()
                .starts_with("src/lib.rs: line 1")
        );
    }

    #[test]
    fn a_target_outside_src_that_cannot_be_parsed_does_not_take_the_gate_down() {
        assert_eq!(
            rendered(&[
                ("src/lib.rs", "mod parser;\n"),
                ("examples/weird.rs", "fn f( {\n")
            ]),
            ["src/lib.rs:1: parser: names no file — looked for src/parser.rs or src/parser/mod.rs"]
        );
    }

    #[test]
    fn a_tree_with_no_manifest_is_refused_rather_than_passed() {
        assert_eq!(
            faults(&tree(&[("src/lib.rs", "")])),
            Err("no Cargo.toml under the project root".to_string())
        );
    }

    #[test]
    fn a_finding_names_the_declared_module_so_a_reader_can_search_for_it() {
        let tree = tree(&[("Cargo.toml", ""), ("src/lib.rs", "mod parser;\n")]);
        let found = faults(&tree).unwrap();
        assert_eq!(found.first().unwrap().item.as_deref(), Some("parser"));
        assert_eq!(found.first().unwrap().line, Some(1));
    }

    /// A real tree's missing module blocks at a path relative to its root; a tree whose modules
    /// all resolve passes, and the modules of a fixture directory are not the crate's own.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn modcheck_reads_a_real_tree_and_reports_paths_relative_to_its_root() {
        let (cargo, declares) = (("Cargo.toml", ""), ("src/lib.rs", "mod parser;\n"));
        let fixture = ("src/evals/fixtures/before.rs", "mod nothing_here;\n");
        let resolved = [cargo, declares, ("src/parser.rs", "fn f() {}\n")];
        let clean: [&[(&str, &str)]; 2] =
            [&resolved, &[cargo, ("src/lib.rs", "fn f() {}\n"), fixture]];
        let blocker = (&[cargo, declares][..], true, "src/lib.rs", "parser");
        crate::gates::testing::finds_then_clean("gate-modcheck", inspect, blocker, &clean);
    }

    /// cargo's output is also named `target`, and the walk once passed over this module's files.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_module_named_target_under_src_is_read_and_judged_like_any_other() {
        let files = [
            ("Cargo.toml", ""),
            ("src/lib.rs", "mod route;\n"),
            ("src/route/mod.rs", "mod target;\n"),
            ("src/route/target/mod.rs", "mod gone;\n"),
        ];
        let named: Vec<(String, Option<String>)> =
            crate::gates::testing::inspected("gate-modcheck", inspect, &files)
                .blockers
                .into_iter()
                .map(|found| (found.file, found.item))
                .collect();
        let gone = (
            "src/route/target/mod.rs".to_string(),
            Some("gone".to_string()),
        );
        assert_eq!(named, [gone]);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri did not end this test in 19 minutes")]
    fn chocks_own_tree_resolves_in_both_directions() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let found = faults(&Tree(read(root).unwrap())).unwrap();
        let rendered = Finding::rendered(&found);
        assert_eq!(rendered, Vec::<String>::new());
    }
}
