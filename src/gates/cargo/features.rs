//! The `features` gate: declared features against the `cfg`s that read them, both ways round.
//! cargo-machete and cargo-udeps judge dependencies and never read a `cfg`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use proc_macro2::{Literal, TokenStream, TokenTree};

use crate::project;
use crate::project::workspace::{Dependency, Package};
use crate::run::verdicts::Reads;
use crate::run::{Ctx, Gate, Group, Inspection, Kind};

mod faults;
use faults::faults;

/// Fails a declared feature that nothing reaches, or a `cfg(feature)` the package never declares.
pub const GATE: Gate = Gate::new(
    "features",
    Group::Quality,
    Kind::Debt {
        inspect,
        unit: "feature declaration issue(s)",
    },
    "every declared feature is reached by something, and every `cfg(feature)` names a \
     feature the package declares",
)
.reading(Reads::cargo("features-v1"));

const BUILD_SCRIPT: &str = "build.rs";

/// Prefix of the variable cargo sets for a build script, one per active feature.
const ENV_PREFIX: &str = "CARGO_FEATURE_";

impl Package {
    /// The manifest's name for each optional dependency: the rename when there is one.
    fn optional(&self) -> BTreeSet<&str> {
        self.dependencies
            .iter()
            .filter(|dependency| dependency.optional)
            .map(Dependency::key)
            .collect()
    }

    /// The names a `cfg` in this package may test: its features and optional dependencies.
    fn declares(&self) -> BTreeSet<&str> {
        self.features
            .keys()
            .map(String::as_str)
            .chain(self.optional())
            .collect()
    }
}

fn inspect(ctx: &Ctx) -> Result<Inspection, String> {
    let metadata = project::metadata(&ctx.root)?;
    faults(&ctx.root, &metadata, &read(&ctx.root)?).map(Inspection::debt)
}

/// Every `.rs` file and manifest under the root, keyed by the path a finding prints.
type Tree = BTreeMap<String, String>;

/// The gate's only filesystem read. A file that is not UTF-8 holds no `cfg` and is dropped; any
/// other read failure stops the gate.
fn read(root: &Path) -> Result<Tree, String> {
    let mut tree = Tree::new();
    tree.extend(
        super::modcheck::read(root)?
            .into_iter()
            .filter_map(|(path, text)| Some((path, text?))),
    );
    Ok(tree)
}

/// Each literal in `tokens` and its groups, and whether `key =` stands right before it.
pub(crate) fn each_literal(tokens: TokenStream, key: &str, each: &mut dyn FnMut(Literal, bool)) {
    // Whether the tree before this one is `key`, and whether the two before are `key =`.
    let mut after = (false, false);
    for tree in tokens {
        let keyed = after.1;
        let equals = matches!(&tree, TokenTree::Punct(eq) if eq.as_char() == '=');
        after = (
            matches!(&tree, TokenTree::Ident(word) if word == key),
            after.0 && equals,
        );
        match tree {
            TokenTree::Group(group) => each_literal(group.stream(), key, each),
            TokenTree::Literal(value) => each(value, keyed),
            TokenTree::Ident(_) | TokenTree::Punct(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::faults::{Site, cfg_sites};
    use super::*;
    use crate::gates::source::targets::TARGET_DIRS;
    use crate::gates::testing::{FIXTURE, Files};
    use crate::project::MANIFEST;
    use crate::run::report::Finding;

    const ROOT: &str = "/w";

    const DECLARED: &str = "declared but nothing reaches it — no cfg names it, \
                            it activates nothing, and no target requires it";

    const UNDECLARED: &str = "no [features] entry and no optional dependency of \"demo\" \
                              declares it, so this cfg is never true";

    fn root() -> &'static Path {
        Path::new(ROOT)
    }

    /// One workspace member at the root, with whatever `[features]` and extra tables a case needs.
    fn metadata(features: &str, extra: &str) -> String {
        format!(
            r#"{{"packages":[{{"id":"me","name":"demo","manifest_path":"{ROOT}/Cargo.toml",
               "features":{{{features}}}{extra}}}],"workspace_members":["me"]}}"#
        )
    }

    fn tree(files: Files<'_>) -> Tree {
        crate::gates::testing::keyed_texts(files, str::to_string)
    }

    fn rendered(features: &str, extra: &str, files: &[(&str, &str)]) -> Vec<String> {
        let mut all = vec![(MANIFEST, "")];
        all.extend_from_slice(files);
        Finding::rendered(&faults(root(), &metadata(features, extra), &tree(&all)).unwrap())
    }

    /// Each case declares a feature that nothing reaches: a name in a string, in a plain source
    /// file's variable or in a file cargo compiles nowhere is no reach.
    #[test]
    fn a_feature_no_cfg_names_and_nothing_activates_is_reported() {
        let variable = "fn f() -> &'static str {\n    \"CARGO_FEATURE_STALE\"\n}\n";
        let quoted = "const S: &str = \"#[cfg(feature = \\\"stale\\\")]\";\n";
        let nowhere = ("docs/sample.rs", "#[cfg(feature = \"stale\")]\nfn f() {}\n");
        let (stale, full) = (r#""stale":[]"#, r#""serde":[],"full":["dep:serde"]"#);
        let cases = [
            (stale, ("src/lib.rs", "fn f() {}\n"), "stale"),
            (stale, ("src/lib.rs", variable), "stale"),
            (stale, ("src/lib.rs", quoted), "stale"),
            (stale, nowhere, "stale"),
            (full, ("src/lib.rs", ""), "serde"),
        ];
        for (features, file, name) in cases {
            let want = format!("Cargo.toml: demo: {name}: {DECLARED}");
            assert_eq!(
                rendered(features, "", &[file]),
                [want],
                "{features} {file:?}"
            );
        }
    }

    /// Each case reads one feature no entry declares, once at line 1 of `src/lib.rs`: past a
    /// second read, and past a file cargo compiles nowhere or that does not parse.
    #[test]
    fn a_cfg_naming_a_feature_the_manifest_never_declares_is_reported() {
        let lib = |src| ("src/lib.rs", src);
        let ghost = lib("#[cfg(feature = \"ghost\")]\nfn g() {}\n");
        let twice =
            "#[cfg(feature = \"ghost\")]\nfn a() {}\n#[cfg(feature = \"ghost\")]\nfn b() {}\n";
        let fixed = r#","dependencies":[{"name":"serde","optional":false}]"#;
        let nightly = lib("#[cfg(feature = \"nightly\")]\nfn f() {}\n");
        let serde = lib("#[cfg(feature = \"serde\")]\nfn f() {}\n");
        let cases: [(&str, Files<'_>, &str); 5] = [
            ("", &[nightly], "nightly"),
            (fixed, &[serde], "serde"),
            ("", &[lib(twice)], "ghost"),
            ("", &[("docs/sample.rs", "fn f() {}\n"), ghost], "ghost"),
            ("", &[("benches/input.rs", "fn f( {\n"), ghost], "ghost"),
        ];
        for (extra, files, name) in cases {
            let want = format!("src/lib.rs:1: {name}: {UNDECLARED}");
            assert_eq!(rendered("", extra, files), [want], "{extra} {files:?}");
        }
    }

    /// Each case declares a feature that a cfg, cargo, a dependency, another feature, a target or a
    /// build script reaches, so nothing is reported.
    #[test]
    fn a_feature_something_reaches_is_not_reported() {
        let optional = r#","dependencies":[{"name":"serde","optional":true}]"#;
        let renamed = r#","dependencies":[{"name":"real","optional":true,"rename":"alias"}]"#;
        let required = r#","targets":[{"required-features":["testkit"]}]"#;
        let reads_env = "fn main() {\n    let on = std::env::var(\"CARGO_FEATURE_SLOW_TESTS\").is_ok();\n    println!(\"{on}\");\n}\n";
        let probe = "#[cfg(feature = \"probe\")]\nfn probe() {}\nfn main() {}\n";
        let live = ("src/lib.rs", "#[cfg(feature = \"live\")]\nfn f() {}\n");
        let serde = ("src/lib.rs", "#[cfg(feature = \"serde\")]\nfn f() {}\n");
        let module = ("src/lib.rs", "#[cfg(feature = \"tabular\")]\nmod df;\n");
        let (empty, plain) = (("src/lib.rs", ""), ("src/lib.rs", "fn f() {}\n"));
        let cases: [(&str, &str, (&str, &str)); 11] = [
            (r#""live":[]"#, "", live),
            (r#""default":[]"#, "", empty),
            (r#""serde":[]"#, optional, empty),
            (r#""alias":[]"#, renamed, empty),
            (r#""tabular":["polars/lazy"]"#, "", plain),
            (r#""leaf":[],"production":["leaf"]"#, "", empty),
            (r#""testkit":[]"#, required, empty),
            (r#""slow-tests":[]"#, "", (BUILD_SCRIPT, reads_env)),
            ("", optional, serde),
            (r#""tabular":[]"#, "", module),
            (r#""probe":[]"#, "", (BUILD_SCRIPT, probe)),
        ];
        for (features, extra, file) in cases {
            let found = rendered(features, extra, &[file]);
            assert_eq!(found, Vec::<String>::new(), "{features} {extra}");
        }
    }

    #[test]
    fn both_directions_of_a_feature_fault_are_reported_in_one_run() {
        assert_eq!(
            rendered(
                r#""stale":[]"#,
                "",
                &[("src/lib.rs", "#[cfg(feature = \"ghost\")]\nfn f() {}\n")]
            ),
            [
                format!("Cargo.toml: demo: stale: {DECLARED}"),
                format!("src/lib.rs:1: ghost: {UNDECLARED}"),
            ]
        );
    }

    #[test]
    fn the_same_undeclared_feature_in_two_files_is_reported_in_each_of_them() {
        let src = "#[cfg(feature = \"ghost\")]\nfn f() {}\n";
        assert_eq!(
            rendered("", "", &[("src/a.rs", src), ("src/b.rs", src)]),
            [
                format!("src/a.rs:1: ghost: {UNDECLARED}"),
                format!("src/b.rs:1: ghost: {UNDECLARED}"),
            ]
        );
    }

    #[test]
    fn a_cfg_in_a_test_an_example_or_a_benchmark_counts_as_reading_the_feature() {
        for dir in TARGET_DIRS {
            let path = format!("{dir}/case.rs");
            assert_eq!(
                rendered(
                    r#""live":[]"#,
                    "",
                    &[(path.as_str(), "#[cfg(feature = \"live\")]\nfn f() {}\n")]
                ),
                Vec::<String>::new(),
                "{dir}"
            );
        }
    }

    /// Each source, and the features its `cfg`s name: not in a comment, a string or a call, but
    /// through nested lists, `cfg_attr`, `cfg!`, inner attributes, macro bodies and `cfg_if!`.
    #[test]
    fn each_cfg_names_the_features_written_in_it_and_nothing_else() {
        let none: &[&str] = &[];
        for (src, named) in [
            (
                "// #[cfg(feature = \"commented\")]\nconst S: &str = \"cfg(feature = \\\"quoted\\\")\";\n",
                none,
            ),
            (
                "#[cfg(all(unix, any(feature = \"a\", not(feature = \"b\"))))]\nfn f() {}\n",
                &["a", "b"],
            ),
            (
                "#[cfg(all(target_os = \"linux\", unix, feature = \"a\"))]\nfn f() {}\n",
                &["a"],
            ),
            ("#[cfg(feature, \"a\")]\nfn f() {}\n", none),
            ("#[cfg(\"a\")]\nfn f() {}\n", none),
            ("#[cfg(= \"a\")]\nfn f() {}\n", none),
            ("#[cfg(feature = 1)]\nfn f() {}\n", none),
            (
                "#[cfg_attr(feature = \"serde\", derive(Serialize))]\nstruct S;\n",
                &["serde"],
            ),
            (
                "fn f() -> bool {\n    cfg!(feature = \"live\")\n}\n",
                &["live"],
            ),
            ("#![cfg(feature = \"whole\")]\nfn f() {}\n", &["whole"]),
            (
                "macro_rules! wrap {\n    () => {\n        #[cfg(feature = \"inner\")]\n        fn f() {}\n    };\n}\n",
                &["inner"],
            ),
            (
                "macro_rules! wrap {\n    () => {\n        call(feature = \"a\")\n    };\n}\n",
                none,
            ),
            (
                "fn f() {\n    cfg_if! {\n        if #[cfg(feature = \"fast\")] { g() } else { h() }\n    }\n}\n",
                &["fast"],
            ),
            (
                "fn f() {\n    my_macro!(cfg!(feature = \"slow\"))\n}\n",
                &["slow"],
            ),
            ("fn f() {\n    my_macro!(cfg; nothing)\n}\n", none),
            (
                "fn f() {\n    let feature = \"nightly\";\n    drop(feature);\n}\n",
                none,
            ),
        ] {
            let found = cfg_sites(src).unwrap().into_iter().map(|site| site.feature);
            assert_eq!(found.collect::<Vec<_>>(), named, "{src}");
        }
    }

    #[test]
    fn a_cfg_reports_the_line_the_feature_is_written_on() {
        let sites = cfg_sites("fn f() {}\n\n#[cfg(feature = \"late\")]\nfn g() {}\n").unwrap();
        assert_eq!(
            sites,
            [Site {
                feature: "late".to_string(),
                line: 3,
            }]
        );
    }

    #[test]
    fn a_source_file_that_will_not_parse_stops_the_gate_rather_than_passing() {
        let broken = tree(&[(MANIFEST, ""), ("src/lib.rs", "fn f( {\n")]);
        let err = faults(root(), &metadata("", ""), &broken).unwrap_err();
        assert!(err.starts_with("src/lib.rs: line 1"), "{err}");
    }

    #[test]
    fn feature_metadata_that_is_not_json_is_refused_rather_than_read_as_clean() {
        assert!(faults(root(), "not json", &tree(&[])).is_err());
    }

    #[test]
    fn an_included_fragment_under_src_that_does_not_parse_is_skipped() {
        let include = ("src/lib.rs", "const N: u8 = include!(\"table.rs\");\n");
        let fragment = ("src/table.rs", "1 + 2\n");
        assert_eq!(rendered("", "", &[include, fragment]), Vec::<String>::new());
    }

    #[test]
    fn a_file_belonging_to_a_nested_crate_is_not_read_for_its_neighbour() {
        assert_eq!(
            rendered(
                "",
                "",
                &[
                    ("tests/fixtures/demo/Cargo.toml", ""),
                    (
                        "tests/fixtures/demo/src/lib.rs",
                        "#[cfg(feature = \"magic\")]\nfn f() {}\n"
                    ),
                ]
            ),
            Vec::<String>::new()
        );
    }

    /// Metadata for two workspace members, `core` and `cli`, each declaring one feature.
    fn workspace() -> String {
        format!(
            r#"{{"packages":[
               {{"id":"a","name":"core","manifest_path":"{ROOT}/crates/core/Cargo.toml",
                 "features":{{"tabular":[]}}}},
               {{"id":"b","name":"cli","manifest_path":"{ROOT}/crates/cli/Cargo.toml",
                 "features":{{"live":[]}}}}],
               "workspace_members":["a","b"]}}"#
        )
    }

    fn workspace_faults(files: &[(&str, &str)]) -> Vec<String> {
        Finding::rendered(&faults(root(), &workspace(), &tree(files)).unwrap())
    }

    #[test]
    fn each_member_of_a_workspace_answers_for_its_own_features() {
        let found = workspace_faults(&[
            ("crates/core/Cargo.toml", ""),
            (
                "crates/core/src/lib.rs",
                "#[cfg(feature = \"tabular\")]\nfn f() {}\n",
            ),
            ("crates/cli/Cargo.toml", ""),
            (
                "crates/cli/src/main.rs",
                "#[cfg(feature = \"live\")]\nfn f() {}\n",
            ),
        ]);
        assert_eq!(found, Vec::<String>::new());
    }

    #[test]
    fn a_cfg_in_one_member_neither_declares_nor_reads_a_feature_of_another() {
        let found = workspace_faults(&[
            ("crates/core/Cargo.toml", ""),
            ("crates/core/src/lib.rs", "fn f() {}\n"),
            ("crates/cli/Cargo.toml", ""),
            (
                "crates/cli/src/main.rs",
                "#[cfg(feature = \"tabular\")]\nfn f() {}\n",
            ),
        ]);
        assert_eq!(
            found,
            [
                "crates/cli/Cargo.toml: cli: live: declared but nothing reaches it — \
                 no cfg names it, it activates nothing, and no target requires it",
                "crates/cli/src/main.rs:1: tabular: no [features] entry and no optional \
                 dependency of \"cli\" declares it, so this cfg is never true",
                "crates/core/Cargo.toml: core: tabular: declared but nothing reaches it — \
                 no cfg names it, it activates nothing, and no target requires it",
            ]
        );
    }

    /// A package outside the root chock was given is left alone, and so is a package the
    /// workspace does not hold: it is not this project's problem.
    #[test]
    fn a_package_outside_the_root_chock_was_given_is_left_alone() {
        let far = r#"{"packages":[{"id":"a","name":"far","manifest_path":"/elsewhere/Cargo.toml",
                      "features":{"stale":[]}}],"workspace_members":["a"]}"#;
        let vendored = format!(
            r#"{{"packages":[{{"id":"other","name":"vendored",
               "manifest_path":"{ROOT}/Cargo.toml","features":{{"stale":[]}}}}],
               "workspace_members":["me"]}}"#
        );
        for json in [far, vendored.as_str()] {
            let found = faults(root(), json, &tree(&[(MANIFEST, "")])).unwrap();
            assert_eq!(found, vec![], "{json}");
        }
    }

    /// cargo runs against a real tree and the stale feature is debt; a tree whose features are all
    /// read passes, and the one cfg of a fixture directory is not the crate's own.
    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn the_gate_runs_cargo_against_a_real_tree_and_reports_what_it_finds() {
        let [stale, live] =
            ["stale", "live"].map(|name| format!("{FIXTURE}\n[features]\n{name} = []\n"));
        let lib = ("src/lib.rs", "pub fn f() {}\n");
        let reads = ("src/lib.rs", "#[cfg(feature = \"live\")]\npub fn f() {}\n");
        let fixture = "#[cfg(feature = \"tree-sitter-tags\")]\nfn g() {}\n";
        let found = [(MANIFEST, stale.as_str()), lib];
        let fixtures = [
            (MANIFEST, FIXTURE),
            lib,
            ("src/evals/fixtures/before.rs", fixture),
        ];
        let clean: [Files<'_>; 2] = [&[(MANIFEST, live.as_str()), reads], &fixtures];
        let debt = (&found[..], false, MANIFEST, "fixture: stale");
        crate::gates::testing::finds_then_clean("gate-features", inspect, debt, &clean);
    }

    /// chock declares no feature, so its own tree must come out clean.
    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn chocks_own_tree_invents_nothing() {
        let ctx = Ctx::at(Path::new(env!("CARGO_MANIFEST_DIR")));
        assert_eq!(inspect(&ctx).unwrap(), Inspection::default());
    }
}
