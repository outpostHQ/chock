//! Lints suppressed without a reason, and two security shapes. The source is parsed, so an `allow`
//! inside a string or a comment does not count.

pub(crate) mod interpolation;
pub mod shipped;
pub(crate) mod targets;
mod testonly;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use syn::Meta;
use syn::visit::Visit;

use crate::gates::metrics::prodlines::Code;
use crate::project;
use crate::project::release::Release;
use crate::run::baseline::{Keys, Series};
use crate::run::report::Finding;
use crate::run::verdicts::Reads;
use crate::run::{Ctx, Gate, Group, Kind};
use targets::TARGET_DIRS;
use testonly::{test_gate, test_modules};

mod scan;
use scan::Scan;
#[cfg(test)]
use scan::is_crate_root;

/// The `source` gate: lints switched off with no reason, and two security shapes.
pub const GATE: Gate = Gate::new(
    "source",
    Group::Quality,
    // A ratchet: a mature tree can hold many suppressions, so the gate only stops them growing.
    Kind::Ratchet {
        measure,
        keys: Keys::Items,
        unit: "suppression(s)",
    },
    "lints blanket-disabled or suppressed without a reason, and two security shapes",
)
.reading(Reads::cargo("source-v1"));

const CRATE_LEVEL: &str = "crate_level_allow";
const STACKED: &str = "stacked_allow_attribute";
const UNREASONED: &str = "unreasoned_allow_attribute";
const SHIPPED_SAFETY: &str = "safety_lint_allowed_in_shipped_code";
const DISABLED_TLS: &str = "disabled_tls_verification";
const DYNAMIC_SHELL: &str = "dynamic_shell_command";

/// The paths to reqwest's client builder; a method chain counts only when it starts from one.
const TLS_BUILDERS: [&[&str]; 2] = [
    &["reqwest", "Client", "builder"],
    &["reqwest", "blocking", "Client", "builder"],
];

const COMMAND_NEW: &[&str] = &["std", "process", "Command", "new"];

/// The programs that read their `-c` argument as a script; `git -c`, for one, sets a config key.
const SHELLS: [&str; 4] = ["bash", "dash", "sh", "zsh"];

fn measure(ctx: &Ctx) -> Result<Series, String> {
    Ok(Series::counted(found_in(ctx)?.iter().map(Finding::key)))
}

fn found_in(ctx: &Ctx) -> Result<Vec<Finding>, String> {
    let (sources, crates) = sources(ctx)?;
    let judge = Judge::for_tree(ctx, &crates)?;
    let mut texts = texts_of(&ctx.root, &sources)?;
    texts.extend(declared_beyond(&ctx.root, &crates, &texts)?);
    let mut findings = Vec::new();
    // A test-only `mod x;` makes `x.rs` test code, which `x.rs` alone does not show, so the files
    // such declarations name are judged again below.
    let mut gated: BTreeSet<String> = BTreeSet::new();
    let mut read: Vec<&(String, String)> = Vec::new();
    for text in &texts {
        let (shown, src) = text;
        match judge.of(shown, src, Code::Production) {
            Ok(found) => {
                gated.extend(judge.test_modules(shown, src));
                read.push(text);
                findings.extend(found);
            }
            // A file outside crate code, or one only `include!` reads, may not parse on purpose.
            Err(_)
                if !project::is_crate_code(shown, &crates)
                    || project::only_included(&ctx.root, shown) => {}
            Err(why) => return Err(format!("{shown}: {why}")),
        }
    }
    for (shown, src) in read.into_iter().filter(|(shown, _)| gated.contains(shown)) {
        findings.retain(|found| &found.file != shown);
        findings.extend(judge.of(shown, src, Code::Test)?);
    }
    Finding::sort_by_place(&mut findings);
    Ok(findings)
}

/// Each source's text, keyed by root-relative path. A non-UTF-8 file is skipped; rustc rejects it.
fn texts_of(root: &Path, sources: &[PathBuf]) -> Result<Vec<(String, String)>, String> {
    let mut texts = Vec::new();
    for path in sources {
        let shown = project::relative(root, path);
        if let Some(src) = readable(path, &shown)? {
            texts.push((shown, src));
        }
    }
    Ok(texts)
}

/// The text of the file at `path`, shown as `shown`; none for bytes that are not text.
pub(crate) fn readable(path: &Path, shown: &str) -> Result<Option<String>, String> {
    match fs::read_to_string(path) {
        Ok(src) => Ok(Some(src)),
        Err(e) if e.kind() == std::io::ErrorKind::InvalidData => Ok(None),
        Err(e) => Err(format!("{shown}: {e}")),
    }
}

/// Modules compiled files declare outside what `is_target` covers, such as a `mod.rs` under
/// `tests/` that integration tests share.
fn declared_beyond(
    root: &Path,
    crates: &[String],
    texts: &[(String, String)],
) -> Result<Vec<(String, String)>, String> {
    let known: BTreeSet<&str> = texts.iter().map(|(shown, _)| shown.as_str()).collect();
    let mut pending: Vec<String> = texts
        .iter()
        .flat_map(|(shown, src)| declared(src, shown, crates))
        .collect();
    let mut found: Vec<(String, String)> = Vec::new();
    // Whether the `known` texts or the `found` ones hold a file already.
    let held = |module: &str, found: &[(String, String)]| {
        known.contains(module) || found.iter().any(|(it, _)| it == module)
    };
    while let Some(module) = pending.pop() {
        let Some(path) = project::in_tree(root, &module) else {
            continue;
        };
        if !path.is_file() || held(&module, &found) {
            continue;
        }
        if let Some(src) = readable(&path, &module)? {
            pending.extend(declared(&src, &module, crates));
            found.push((module, src));
        }
    }
    Ok(found)
}

/// The files every `mod x;` in the file `shown` may name, relative to the root.
fn declared(src: &str, shown: &str, crates: &[String]) -> Vec<String> {
    let base = modules_beside(shown, crates);
    let found = testonly::module_files(src, testonly::directory(shown), &base, &|_| true);
    found
        .iter()
        .map(|candidate| candidate.trim_start_matches('/').to_string())
        .collect()
}

/// The directory a `mod x;` in this file looks in. An integration test, example, bench or `src/bin`
/// file is a crate root, so its modules sit beside it.
fn modules_beside(shown: &str, crates: &[String]) -> String {
    let rooted = in_a_crate(shown, crates, |rest| {
        let parts: Vec<&str> = rest.split('/').collect();
        matches!(
            parts.as_slice(),
            ["build.rs"] | ["tests" | "examples" | "benches", _] | ["src", "bin", _]
        )
    });
    match (rooted, shown.rsplit_once('/')) {
        (true, Some((dir, _))) => dir.to_string(),
        (true, None) => String::new(),
        (false, _) => testonly::beside(shown),
    }
}

/// What every file is judged against, gathered once and shared by both passes.
struct Judge<'a> {
    reached: shipped::Reached,
    crates: &'a [String],
    not_shipped: &'a [String],
    /// The `rust-version` of each crate that sets one, keyed by its directory.
    promises: BTreeMap<String, Release>,
}

impl<'a> Judge<'a> {
    /// The judge of the tree whose crates are `crates`, from what `cargo metadata` says of it.
    fn for_tree(ctx: &'a Ctx, crates: &'a [String]) -> Result<Self, String> {
        let metadata = project::metadata(&ctx.root)?;
        let read = project::workspace::Metadata::parse(&metadata)?;
        Ok(Judge {
            reached: shipped::reached(&metadata, &ctx.not_shipped)?,
            crates,
            not_shipped: &ctx.not_shipped,
            promises: project::release::promises(&read),
        })
    }

    /// Whether a feature of this file's crate is test-only; in a crate the manifests miss, none is.
    fn test_only(&self, path: &str) -> impl Fn(&str) -> bool + use<'_> {
        let held = self.reached.get(&owning_crate(path, self.crates));
        move |name: &str| held.is_some_and(|held| !held.contains(name))
    }

    fn of(&self, path: &str, src: &str, gated: Code) -> Result<Vec<Finding>, String> {
        let delivery = if project::ships(path, self.not_shipped) {
            Delivery::Shipped
        } else {
            Delivery::Unshipped
        };
        let owner = Owner {
            test_only: &self.test_only(path),
            promise: self.promises.get(&owning_crate(path, self.crates)).copied(),
        };
        judged_with(path, src, delivery, gated, &owner)
    }

    fn test_modules(&self, path: &str, src: &str) -> Vec<String> {
        test_modules(src, path, &self.test_only(path))
    }
}

/// The deepest crate directory holding a file, `""` for the project root.
fn owning_crate(path: &str, crates: &[String]) -> String {
    crates
        .iter()
        .filter(|dir| project::under(path, dir).is_some())
        .max_by_key(|dir| dir.len())
        .cloned()
        .unwrap_or_default()
}

/// Whether anybody receives a file's code, so the shipped-code rules apply to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    /// Somebody receives the code: every rule applies.
    Shipped,
    /// Nobody receives the code, such as a fuzz target: no shipped-code rule applies.
    Unshipped,
}

/// The findings in one file's source, whose crate promises `promise` as its `rust-version`.
/// # Errors
/// When `src` does not parse as Rust.
pub fn judged(
    path: &str,
    src: &str,
    delivery: Delivery,
    promise: Option<Release>,
) -> Result<Vec<Finding>, String> {
    let owner = Owner {
        test_only: &|_| false,
        promise,
    };
    judged_with(path, src, delivery, Code::Production, &owner)
}

/// What the crate that owns a file tells the rules: which features are test-only, and the
/// `rust-version` it promises.
struct Owner<'a> {
    /// Whether a feature of that name is one only tests turn on.
    test_only: &'a dyn Fn(&str) -> bool,
    /// The crate's `rust-version`, where its manifest names one.
    promise: Option<Release>,
}

/// `judged`, given whether a parent's `mod x;` already made this file test code (`gated`), and what
/// its `owner` tells.
/// # Errors
/// When `src` does not parse as Rust.
fn judged_with(
    path: &str,
    src: &str,
    delivery: Delivery,
    gated: Code,
    owner: &Owner<'_>,
) -> Result<Vec<Finding>, String> {
    let file = syn::parse_file(src).map_err(|e| format!("line {}: {e}", e.span().start().line))?;
    let mut scan = Scan::new(path, src, Imports::of(&file), delivery, owner.test_only);
    scan.test_file |= gated == Code::Test || test_gate(&file.attrs, owner.test_only);
    scan.promise = owner.promise;
    scan.visit_file(&file);
    Ok(scan.into_findings())
}

/// One `allow(...)` attribute as the suppression rules read it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Reading {
    /// Written the way the source writes them, `clippy::` prefix and all, sorted and deduplicated.
    lints: Vec<String>,
    reasoned: bool,
}

/// One attribute of any kind and its span; all are kept so an attribute between two allows does not
/// split a stack.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Seen {
    inner: bool,
    from: usize,
    to: usize,
    line: u32,
    allow: Option<Reading>,
    /// Every lint this attribute switches off, through `allow`, `expect` or `cfg_attr`.
    suppresses: Vec<String>,
    in_tests: bool,
}

/// The lints that keep panics and `unsafe` out of shipped code. Allowing one outside test code is a
/// finding even with a reason.
pub(crate) const NEVER_SHIPPED: [&str; 4] = [
    "clippy::unwrap_used",
    "clippy::expect_used",
    "clippy::panic",
    "unsafe_code",
];

fn shipped(path: &str, attrs: &[Seen]) -> Vec<Finding> {
    attrs
        .iter()
        .filter(|seen| !seen.in_tests)
        .filter_map(|seen| {
            let named: Vec<&str> = seen
                .suppresses
                .iter()
                .map(String::as_str)
                .filter(|lint| NEVER_SHIPPED.contains(lint))
                .collect();
            if named.is_empty() {
                return None;
            }
            let what = "lets a panic or an unsafe block into shipped code, which a stated reason \
                        does not change";
            Some(said(path, seen, &named.join(", "), what, SHIPPED_SAFETY))
        })
        .collect()
}

/// The finding of `rule` at `seen`: the allow as written, naming `lints`, then `what` it does.
fn said(path: &str, seen: &Seen, lints: &str, what: &str, rule: &str) -> Finding {
    let bang = if seen.inner { "!" } else { "" };
    let message = format!("#{bang}[allow({lints})] {what}");
    Finding::at(path, &message).line(seen.line).item(rule)
}

fn stack(path: &str, run: &[Seen]) -> Option<Finding> {
    let allows: Vec<(&Seen, &Reading)> = run
        .iter()
        .filter(|seen| !seen.inner)
        .filter_map(|seen| Some((seen, seen.allow.as_ref()?)))
        .collect();
    let (first, _) = allows.first()?;
    let widest = allows.iter().map(|(_, r)| r.lints.len()).max().unwrap_or(0);
    if allows.len() < 2 && widest < 4 {
        return None;
    }
    let mut lints: Vec<String> = allows.iter().flat_map(|(_, r)| r.lints.clone()).collect();
    lints.sort();
    lints.dedup();
    let message = if allows.len() >= 2 {
        format!(
            "{} allow attributes stack {} suppressions on one item",
            allows.len(),
            lints.len()
        )
    } else {
        format!(
            "#[allow({})] stacks {} suppressions on one item",
            lints.join(", "),
            lints.len()
        )
    };
    Some(Finding::at(path, &message).line(first.line).item(STACKED))
}

fn named(meta: &Meta) -> String {
    crate::gates::metrics::duplication::path_text(meta.path())
}

/// The file's `use` bindings, so an imported name and its full path resolve to the same item.
#[derive(Debug, Default, PartialEq, Eq)]
struct Imports {
    bound: BTreeMap<String, Vec<String>>,
    glob: bool,
}

impl Imports {
    fn of(file: &syn::File) -> Self {
        let leaves = crate::gates::rules::used(file);
        let glob = leaves.iter().any(|leaf| leaf.glob);
        let bound = leaves
            .into_iter()
            .filter_map(|leaf| Some((leaf.called?, leaf.path)));
        Self {
            bound: bound.collect(),
            glob,
        }
    }

    /// The full path a written path names. An unbound head is taken as a crate name, unless a glob
    /// import could have bound it, which gives `None`.
    fn resolve(&self, written: &[String]) -> Option<Vec<String>> {
        let (first, rest) = written.split_first()?;
        if matches!(first.as_str(), "crate" | "self" | "super" | "Self") {
            return None;
        }
        match self.bound.get(first) {
            Some(path) => Some(path.iter().chain(rest).cloned().collect()),
            None if self.glob => None,
            None => Some(written.to_vec()),
        }
    }
}

/// Every `.rs` file cargo compiles outside fixture crates, in a stable order, and the crate
/// directories found on the same walk.
fn sources(ctx: &Ctx) -> Result<(Vec<PathBuf>, Vec<String>), String> {
    let (kept, dirs, _) = crate::gates::metrics::prodlines::rust_sources(
        ctx,
        &|name| !project::SKIPPED.contains(&name),
        &|name, path| project::is_manifest_or_rust(name) && !project::is_compile_fail_fixture(path),
        &|shown, crates| in_a_crate(shown, crates, is_target),
    )?;
    Ok((kept, dirs))
}

/// Whether the text names the waiver followed by a reason of at least `LEAST_REASON` characters.
fn reasoned(text: &str, want: &str) -> bool {
    text.split_once(want)
        .is_some_and(|(_, rest)| rest.trim().chars().count() >= LEAST_REASON)
}

/// Short enough to allow a terse reason, long enough that a stray word is not one.
const LEAST_REASON: usize = 8;

/// Whether `holds` is true of the path from some crate's directory to this file.
fn in_a_crate(shown: &str, crates: &[String], holds: impl Fn(&str) -> bool) -> bool {
    crates
        .iter()
        .filter_map(|dir| project::under(shown, dir))
        .any(holds)
}

/// Whether this gate skips one file: cargo does not compile it, or it sits in a fixture crate.
/// Decided from the file's ancestors, so the editor hook needs no tree walk.
pub(crate) fn unread(root: &Path, shown: &str) -> bool {
    let crates: Vec<String> = Path::new(shown)
        .parent()
        .into_iter()
        .flat_map(Path::ancestors)
        .filter(|dir| root.join(dir).join(project::MANIFEST).is_file())
        .map(|dir| dir.to_string_lossy().replace('\\', "/"))
        .collect();
    let fixtures = project::fixture_crates(&crates);
    (!in_a_crate(shown, &crates, is_target) && !targets::declared_by_a_target(root, shown, &crates))
        || crate::gates::metrics::prodlines::under_any(shown, &fixtures)
}

/// Whether cargo builds this crate-relative path: anything under `src/`, the build script, a target
/// file, or a target subdirectory's `main.rs`.
fn is_target(rest: &str) -> bool {
    let mut parts = rest.split('/');
    let head = parts.next().unwrap_or_default();
    if head == "build.rs" {
        return true;
    }
    if head == "src" {
        return parts.next().is_some();
    }
    if !TARGET_DIRS.contains(&head) {
        return false;
    }
    // Anything deeper compiles only if a target declares it, which `declared_beyond` follows.
    match (parts.next(), parts.next(), parts.next()) {
        (Some(name), None, _) => Path::new(name).extension().is_some_and(|ext| ext == "rs"),
        (Some(_), Some("main.rs"), None) => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gates::testing;

    fn faults(path: &str, src: &str) -> Result<Vec<Finding>, String> {
        judged(path, src, Delivery::Shipped, None)
    }

    fn rendered(src: &str) -> Vec<String> {
        at("src/lib.rs", src)
    }

    fn at(path: &str, src: &str) -> Vec<String> {
        Finding::rendered(&faults(path, src).unwrap())
    }

    /// What `STACKED` says of the two allows at `line`.
    fn stacked(line: u32) -> String {
        format!("src/lib.rs:{line}: {STACKED}: 2 allow attributes stack 2 suppressions on one item")
    }

    /// What `DISABLED_TLS` says of the builder call at `line`.
    fn tls(line: u32) -> String {
        let why = "reqwest client builder disables TLS certificate verification";
        format!("src/lib.rs:{line}: {DISABLED_TLS}: {why}")
    }

    fn only_rule(rule: &str, src: &str) -> Vec<String> {
        let mut found = faults("src/lib.rs", src).unwrap();
        found.retain(|f| f.item.as_deref() == Some(rule));
        Finding::rendered(&found)
    }

    /// A blanket allow over a file or an inline module is reported whatever its reason, and an
    /// inner attribute that is no allow does not hide the blanket behind it.
    #[test]
    fn a_blanket_allow_over_a_whole_file_or_an_inline_module_is_reported_whatever_its_reason() {
        let blanket = |line: u8, lints: &str, scope: &str| {
            format!("src/lib.rs:{line}: {CRATE_LEVEL}: #![allow({lints})] covers {scope}")
        };
        let (lints, file) = ("clippy::unwrap_used", "this whole file");
        let src = "#![allow(clippy::unwrap_used)]\nfn free() {}\n";
        assert_eq!(only_rule(CRATE_LEVEL, src), [blanket(1, lints, file)]);
        let src = "#![allow(dead_code, reason = \"scope is what is judged\")]\n";
        assert_eq!(only_rule(CRATE_LEVEL, src), [blanket(1, "dead_code", file)]);
        let src = "#![deny(dead_code)]\n#![allow(clippy::unwrap_used)]\n";
        assert_eq!(only_rule(CRATE_LEVEL, src), [blanket(2, lints, file)]);
        let src = "mod imports {\n    #![allow(unused_imports)]\n    pub use std::fs;\n}\n";
        let module = blanket(2, "unused_imports", "the whole module `imports`");
        assert_eq!(only_rule(CRATE_LEVEL, src), [module]);
    }

    /// An inner allow over test code, or over one item, is not a blanket.
    #[test]
    fn a_blanket_allow_over_test_code_asks_for_a_scope_that_does_not_exist() {
        let one_item = "fn free() {\n    #![allow(dead_code)]\n}\n";
        assert_eq!(only_rule(CRATE_LEVEL, one_item), Vec::<String>::new());
        let gated = "#[cfg(test)]\nmod tests {\n    #![allow(clippy::unwrap_used)]\n}\n";
        assert_eq!(only_rule(CRATE_LEVEL, gated), Vec::<String>::new());
        let narrowed = "#[cfg(all(test, unix))]\nmod tests {\n    #![allow(dead_code)]\n}\n";
        assert_eq!(only_rule(CRATE_LEVEL, narrowed), Vec::<String>::new());
        assert_eq!(
            at(
                "tests/cli.rs",
                "#![allow(clippy::unwrap_used, reason = \"tests unwrap\")]\n"
            ),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_cfg_that_still_builds_outside_a_test_run_is_not_a_test_gate() {
        for shipped in [
            "#[cfg(any(test, feature = \"x\"))]\nmod m {\n    #![allow(dead_code)]\n}\n",
            "#[cfg(not(test))]\nmod m {\n    #![allow(dead_code)]\n}\n",
            "#[cfg(test = \"yes\")]\nmod m {\n    #![allow(dead_code)]\n}\n",
        ] {
            let said =
                "src/lib.rs:3: crate_level_allow: #![allow(dead_code)] covers the whole module `m`";
            assert_eq!(only_rule(CRATE_LEVEL, shipped), [said], "{shipped}");
        }
    }

    #[test]
    fn what_suppresses_nothing_or_says_why_is_not_reported() {
        for (quiet, why) in [
            ("#![deny(dead_code)]\n", "a deny"),
            ("#![warn(dead_code)]\n", "a warn"),
            ("#![doc = \"a crate\"]\n", "an attribute that is no allow"),
            ("#![allow()]\n", "an empty allow"),
            (
                "#[allow(dead_code, reason = \"the surface is public\")]\nfn free() {}\n",
                "an allow carrying a reason",
            ),
            ("#[expect(dead_code)]\nfn free() {}\n", "an expect"),
            (
                "#[cfg_attr(test, allow(dead_code))]\nfn free() {}\n",
                "an allow gated on test",
            ),
            ("#[deny(dead_code)]\nfn free() {}\n", "a deny on an item"),
            (
                "#[cfg(test)]\n#[allow(\n    clippy::unwrap_used,\n    clippy::panic,\n    \
                 reason = \"a failed unwrap in a test is the test failing\"\n)]\nmod tests {}\n",
                "a reasoned two-lint exemption on a test module",
            ),
            (
                "const A: &str = \"#[allow(dead_code)]\";\nconst B: &str = \"#![allow(a)]\";\n// #[allow(x)]\n",
                "an allow written inside a string literal or a comment",
            ),
        ] {
            assert_eq!(rendered(quiet), Vec::<String>::new(), "{why}: {quiet}");
        }
    }

    #[test]
    fn an_allow_with_no_reason_names_the_lints_it_switched_off_as_it_is_written() {
        for (src, attribute) in [
            ("#[allow(dead_code)]\nfn free() {}\n", "#[allow(dead_code)]"),
            ("#![allow(dead_code)]\n", "#![allow(dead_code)]"),
        ] {
            let said = "switches a lint off with no stated reason";
            let want = format!("src/lib.rs:1: {UNREASONED}: {attribute} {said}");
            assert_eq!(only_rule(UNREASONED, src), [want], "{src}");
        }
    }

    #[test]
    fn allows_stack_where_one_item_carries_more_than_three_suppressions() {
        let stack = |what: &str| format!("src/lib.rs:1: {STACKED}: {what} on one item");
        let cases = [
            (
                "#[allow(dead_code)]\n#[allow(unused_variables)]\nfn f() {}\n".to_string(),
                vec![stacked(1)],
                "two allow attributes on one item",
            ),
            (
                "#[allow(a, b, c, d)]\nfn wide() {}\n".to_string(),
                vec![stack("#[allow(a, b, c, d)] stacks 4 suppressions")],
                "one attribute naming four lints is the same act as four attributes",
            ),
            (
                "#[allow(a, b, c)]\nfn three() {}\n".to_string(),
                vec![],
                "three lints stay under the bar",
            ),
            (
                "#[allow(a, b, c, reason = \"still three lints\")]\nfn f() {}\n".to_string(),
                vec![],
                "a reason is not a lint",
            ),
            (
                "#[allow(a)]\nfn one() {}\n#[allow(b)]\nfn other() {}\n".to_string(),
                vec![],
                "two different items",
            ),
            (
                "#[allow(a)] fn one() {} #[allow(b)] fn other() {}\n".to_string(),
                vec![],
                "two different items on one line",
            ),
            (
                "#[allow(a)]\n#[allow(a)]\nfn f() {}\n".to_string(),
                vec![stack("2 allow attributes stack 1 suppressions")],
                "the same lint written twice",
            ),
            (
                "mod m {\n    #![allow(a)]\n    #[allow(b)]\n    fn f() {}\n}\n".to_string(),
                vec![],
                "an inner allow is no part of the stack below it",
            ),
            (
                "struct S {\n    #[allow(a)]\n    #[allow(b)]\n    field: u8,\n}\n".to_string(),
                vec![stacked(2)],
                "a stack on a struct field",
            ),
        ];
        for (src, want, why) in cases {
            assert_eq!(only_rule(STACKED, &src), want, "{why}: {src}");
        }
        for (between, why) in [
            ("#[cfg(unix)]", "an unrelated attribute"),
            ("// why", "a line comment"),
            ("/* why */", "a block comment"),
            ("/* /* nested */ */", "a nested comment"),
            ("/// why", "a doc comment"),
        ] {
            let src = format!("#[allow(a)]\n{between}\n#[allow(b)]\nfn f() {{}}\n");
            assert_eq!(only_rule(STACKED, &src), [stacked(1)], "{why}: {src}");
        }
    }

    #[test]
    fn a_file_that_will_not_parse_is_a_failure_to_run_not_a_pass() {
        assert!(
            faults("src/lib.rs", "fn f( {\n")
                .unwrap_err()
                .starts_with("line 1")
        );
    }

    #[test]
    fn a_reqwest_builder_told_to_accept_an_invalid_certificate_is_reported() {
        assert_eq!(
            rendered(
                "fn c() {\n    let _ = reqwest::Client::builder().danger_accept_invalid_certs(true);\n}\n"
            ),
            [
                "src/lib.rs:2: disabled_tls_verification: reqwest client builder disables TLS certificate verification"
            ]
        );
    }

    #[test]
    fn the_blocking_builder_and_the_hostname_switch_are_recognised_too() {
        let src = "fn c() {\n    let _ = reqwest::blocking::Client::builder()\n        \
                   .tls_danger_accept_invalid_hostnames(true);\n}\n";
        assert_eq!(
            rendered(src),
            [
                "src/lib.rs:3: disabled_tls_verification: reqwest client builder disables TLS hostname verification"
            ]
        );
    }

    #[test]
    fn an_imported_or_renamed_client_resolves_to_the_same_builder() {
        for imported in [
            "use reqwest::Client;\nfn c() {\n    let _ = Client::builder().danger_accept_invalid_certs(true);\n}\n",
            "use reqwest::Client as Http;\nfn c() {\n    let _ = Http::builder().danger_accept_invalid_certs(true);\n}\n",
            "use reqwest as http;\nfn c() {\n    let _ = http::Client::builder().danger_accept_invalid_certs(true);\n}\n",
        ] {
            assert_eq!(only_rule(DISABLED_TLS, imported), [tls(3)], "{imported}");
        }
    }

    #[test]
    fn a_builder_call_reached_through_a_longer_chain_is_still_the_same_builder() {
        let src = "fn c() {\n    let _ = reqwest::Client::builder()\n        .timeout(t)\n        \
                   .danger_accept_invalid_certs(true);\n}\n";
        assert_eq!(only_rule(DISABLED_TLS, src), [tls(4)]);
    }

    #[test]
    fn a_method_is_test_code_only_when_it_is_marked_itself() {
        let src = "impl S {\n    #[test]\n    fn t() {\n        let _ = \
                   reqwest::Client::builder().danger_accept_invalid_certs(true);\n    }\n    \
                   fn c() {\n        let _ = \
                   reqwest::Client::builder().danger_accept_invalid_certs(true);\n    }\n}\n";
        assert_eq!(
            rendered(src),
            [
                "src/lib.rs:7: disabled_tls_verification: reqwest client builder disables TLS certificate verification"
            ]
        );
    }

    #[test]
    fn a_builder_that_is_not_reqwests_or_keeps_verification_or_is_test_code_is_left_alone() {
        let call = "let _ = reqwest::Client::builder().danger_accept_invalid_certs(true);";
        for (quiet, why) in [
            ("fn c() {\n    let _ = mine::Client::builder().danger_accept_invalid_certs(true);\n}\n".to_string(), "another crate's builder"),
            ("fn c() {\n    let _ = self.client.danger_accept_invalid_certs(true);\n}\n".to_string(), "a field"),
            ("fn c() {\n    let _ = reqwest::Client::new().danger_accept_invalid_certs(true);\n}\n".to_string(), "no builder"),
            ("fn c() {\n    let _ = reqwest::Client::builder(cfg).danger_accept_invalid_certs(true);\n}\n".to_string(), "a builder with an argument"),
            (format!("fn c() {{\n    {}\n}}\n", call.replace("true", "false")), "verification left on"),
            (format!("#[cfg(test)]\nmod tests {{\n    fn c() {{\n        {call}\n    }}\n}}\n"), "a test module"),
            (format!("#[test]\nfn c() {{\n    {call}\n}}\n"), "a test"),
            ("use whatever::*;\nfn c() {\n    let _ = Client::builder().danger_accept_invalid_certs(true);\n}\n".to_string(), "a glob import makes the provenance undecidable"),
        ] {
            assert_eq!(only_rule(DISABLED_TLS, &quiet), Vec::<String>::new(), "{why}: {quiet}");
        }
        let under = format!("fn c() {{\n    {call}\n}}\n");
        assert_eq!(at("tests/wire.rs", &under), Vec::<String>::new());
    }

    #[test]
    fn a_shell_command_interpolated_by_format_is_reported() {
        let src = "use std::process::Command;\nfn run(name: &str) {\n    let _ = Command::new(\"sh\")\n        \
                   .arg(\"-c\")\n        .arg(format!(\"ls {name}\"));\n}\n";
        assert_eq!(
            rendered(src),
            [
                "src/lib.rs:5: dynamic_shell_command: a dynamic value is interpolated into a shell command"
            ]
        );
    }

    #[test]
    fn a_shell_command_built_by_concatenation_is_reported() {
        let src = "fn run(name: &str) {\n    let _ = ::std::process::Command::new(\"bash\")\n        \
                   .arg(\"-c\")\n        .arg(\"ls \".to_string() + name);\n}\n";
        assert_eq!(
            only_rule(DYNAMIC_SHELL, src),
            [
                "src/lib.rs:4: dynamic_shell_command: a dynamic value is interpolated into a shell \
              command"
            ]
        );
    }

    /// A command written out in full, a program that reads `-c` as no script, and a shell handed
    /// another flag than `-c`.
    #[test]
    fn a_shell_command_written_out_in_full_or_with_no_script_is_not_a_finding() {
        for quiet in [
            "fn run() {\n    let _ = std::process::Command::new(\"sh\").arg(\"-c\").arg(\"ls -l\");\n}\n",
            "fn run() {\n    let _ = std::process::Command::new(\"sh\").arg(\"-c\").arg(format!(\"ls {}\", \"here\"));\n}\n",
            "fn run() {\n    let _ = std::process::Command::new(\"sh\").arg(\"-c\").arg(format!(\"ls -l\"));\n}\n",
            "fn run(key: &str) {\n    let _ = std::process::Command::new(\"git\")\n        \
             .arg(\"-c\")\n        .arg(format!(\"user.name={key}\"));\n}\n",
            "fn run(f: &str) {\n    let _ = std::process::Command::new(\"sh\")\n        \
             .arg(\"-x\")\n        .arg(format!(\"{f}\"));\n}\n",
            "fn run(c: C, f: &str) { c.arg(format!(\"{f}\")); c.arg(\"-c\").arg(format!(\"{f}\")); }\n",
            "fn run(f: &str) { Other::new(\"sh\").arg(\"-c\").arg(format!(\"{f}\")); }\n",
            "fn run(f: &str) { (make)(\"sh\").arg(\"-c\").arg(format!(\"{f}\")); }\n",
            "fn run(f: &str) { <Command>::new(\"sh\").arg(\"-c\").arg(format!(\"{f}\")); }\n",
            "fn run(f: &str) { Command::<X>::new(\"sh\").arg(\"-c\").arg(format!(\"{f}\")); }\n",
            "fn run(f: &str) { crate::Command::new(\"sh\").arg(\"-c\").arg(format!(\"{f}\")); }\n",
        ] {
            let found = only_rule(DYNAMIC_SHELL, quiet);
            assert_eq!(found, Vec::<String>::new(), "{quiet}");
        }
    }

    #[test]
    fn a_waiver_another_checker_wrote_for_the_same_shape_is_honoured() {
        let shell =
            "    let _ = std::process::Command::new(\"sh\").arg(\"-c\").arg(format!(\"ls {d}\"));";
        for marker in [
            format!("    // chock: ignore[{DYNAMIC_SHELL}] git runs a declared hook this way"),
            "    // outpost: ignore[interpolated-command] git runs a declared hook this way"
                .to_string(),
        ] {
            let src = format!("fn run(d: &str) {{\n{marker}\n{shell}\n}}\n");
            assert_eq!(
                only_rule(DYNAMIC_SHELL, &src),
                Vec::<String>::new(),
                "{marker}"
            );
        }
        let reported = [
            "src/lib.rs:3: dynamic_shell_command: a dynamic value is interpolated \
                        into a shell command"
                .to_string(),
        ];
        // Another checker's name for a different shape waives nothing here.
        let wrong = format!(
            "fn run(d: &str) {{\n    // outpost: ignore[unrelated-rule] we accept this one\n{shell}\n}}\n"
        );
        assert_eq!(only_rule(DYNAMIC_SHELL, &wrong), reported);
        // A marker with no reason waives nothing.
        let silent = format!(
            "fn run(d: &str) {{\n    // outpost: ignore[interpolated-command]\n{shell}\n}}\n"
        );
        assert_eq!(only_rule(DYNAMIC_SHELL, &silent), reported);
    }

    #[test]
    fn a_shell_command_whose_format_field_is_dynamic_is_reported() {
        for built in ["\"ls {user}\"", "\"ls {}\", name", "\"ls {n}\", n = name"] {
            let src = format!(
                "fn run() {{ let _ = std::process::Command::new(\"zsh\").arg(\"-c\").arg(format!({built})); }}\n"
            );
            assert_eq!(
                only_rule(DYNAMIC_SHELL, &src),
                [
                    "src/lib.rs:1: dynamic_shell_command: a dynamic value is interpolated into a \
                  shell command"
                ],
                "{built}"
            );
        }
        for written in ["\"ls {}\", \"here\"", "\"ls {{user}}\""] {
            let src = format!(
                "fn run() {{ let _ = std::process::Command::new(\"zsh\").arg(\"-c\").arg(format!({written})); }}\n"
            );
            assert_eq!(
                only_rule(DYNAMIC_SHELL, &src),
                Vec::<String>::new(),
                "{written}"
            );
        }
    }

    #[test]
    fn a_shell_interpolation_inside_a_test_is_still_reported() {
        let src = "#[cfg(test)]\nmod tests {\n    fn run(n: &str) {\n        let _ = \
                   std::process::Command::new(\"sh\").arg(\"-c\").arg(format!(\"ls {n}\"));\n    }\n}\n";
        let why = "a dynamic value is interpolated into a shell command";
        assert_eq!(
            only_rule(DYNAMIC_SHELL, src),
            [format!("src/lib.rs:4: {DYNAMIC_SHELL}: {why}")]
        );
    }

    #[test]
    fn a_format_in_a_string_literal_builds_no_command() {
        let src = "const S: &str = \"Command::new(\\\"sh\\\").arg(\\\"-c\\\").arg(format!(\\\"{x}\\\"))\";\n";
        assert_eq!(rendered(src), Vec::<String>::new());
    }

    #[test]
    fn every_finding_is_reported_once_and_in_the_order_the_file_reads() {
        let src = "#![allow(a)]\n#[allow(b)]\n#[allow(c)]\nfn f() {}\n";
        assert_eq!(
            rendered(src),
            [
                "src/lib.rs:1: crate_level_allow: #![allow(a)] covers this whole file",
                "src/lib.rs:1: unreasoned_allow_attribute: #![allow(a)] switches a lint off with no stated reason",
                "src/lib.rs:2: stacked_allow_attribute: 2 allow attributes stack 2 suppressions on one item",
                "src/lib.rs:2: unreasoned_allow_attribute: #[allow(b)] switches a lint off with no stated reason",
                "src/lib.rs:3: unreasoned_allow_attribute: #[allow(c)] switches a lint off with no stated reason",
            ]
        );
    }

    #[test]
    fn a_multi_byte_character_above_an_attribute_moves_no_offset_below_it() {
        let src = "const S: &str = \"—— ——\";\n#[allow(a)]\n#[allow(b)]\nfn f() {}\n";
        assert_eq!(only_rule(STACKED, src), [stacked(2)]);
    }

    /// Whether cargo compiles the file, judged from the crates' directories alone.
    fn compiled(shown: &str, crates: &[String]) -> bool {
        in_a_crate(shown, crates, is_target)
    }

    #[test]
    fn only_the_files_cargo_compiles_are_read() {
        let here = [String::new(), "crates/a".to_string()];
        assert!(compiled("src/lib.rs", &here));
        assert!(compiled("crates/a/src/gates/mod.rs", &here));
        assert!(compiled("tests/end_to_end.rs", &here));
        assert!(compiled("build.rs", &here));
        assert!(!compiled("docs/sample.rs", &here));
        assert!(!compiled("lib.rs", &here));
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_shared_test_module_a_target_declares_is_read_and_an_undeclared_one_is_not() {
        let dir = crate::testdir::tree(
            "source-shared-test-module",
            &[
                (
                    "Cargo.toml",
                    "[package]\nname = \"a\"\nversion = \"0.0.0\"\n",
                ),
                ("tests/uses.rs", "mod common;\n"),
                ("tests/common/mod.rs", "mod repo;\n"),
                ("tests/common/repo.rs", ""),
                ("tests/orphan/mod.rs", ""),
                ("examples/tour/main.rs", "mod steps;\n"),
                ("examples/tour/steps.rs", ""),
                (
                    "crates/inner/Cargo.toml",
                    "[package]\nname = \"inner\"\nversion = \"0.0.0\"\n",
                ),
                ("crates/inner/tests/it.rs", "mod shared;\n"),
                ("crates/inner/tests/shared/mod.rs", ""),
            ],
        );
        assert!(!unread(&dir, "tests/common/mod.rs"));
        assert!(
            !unread(&dir, "tests/common/repo.rs"),
            "declared by a declared module"
        );
        assert!(
            !unread(&dir, "examples/tour/steps.rs"),
            "declared by a directory target"
        );
        assert!(unread(&dir, "tests/orphan/mod.rs"), "no target declares it");
        assert!(
            unread(&dir, "benches/none/mod.rs"),
            "a directory with no targets"
        );
        assert!(
            !unread(&dir, "crates/inner/tests/shared/mod.rs"),
            "a crate below the root"
        );
    }

    /// Declarations pop in reverse order, so finding `inside` shows the walk skips the escape and
    /// the known file and does not stop.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_module_a_path_attribute_places_outside_the_tree_is_not_read() {
        let outer = crate::testdir::make("source-declared-outside");
        let root = outer.join("project");
        std::fs::create_dir_all(root.join("tests")).unwrap();
        for file in [
            outer.join("escape.rs"),
            root.join("tests/inside.rs"),
            root.join("tests/known.rs"),
        ] {
            std::fs::write(file, "").unwrap();
        }
        let src = "#[path = \"inside.rs\"]\nmod inside;\n#[path = \"known.rs\"]\nmod known;\n\
                   #[path = \"../../escape.rs\"]\nmod escape;\n";
        let texts = [
            ("tests/uses.rs".to_string(), src.to_string()),
            ("tests/known.rs".to_string(), String::new()),
        ];
        let found = declared_beyond(&root, &[String::new()], &texts).unwrap();
        let named: Vec<&str> = found.iter().map(|(module, _)| module.as_str()).collect();
        assert_eq!(named, ["tests/inside.rs"]);
    }

    #[test]
    fn a_file_below_a_targets_own_directory_is_corpus_rather_than_a_target() {
        let here = [String::new()];
        assert!(!compiled("tests/ui/ast_lowering/anon_const.rs", &here));
        assert!(!compiled("tests/ui/case.rs", &here));
        assert!(!compiled("examples/data/sample.rs", &here));
        // The shapes cargo does build.
        assert!(compiled("tests/ui/main.rs", &here));
        assert!(compiled("src/deep/nested/module.rs", &here));
        // A target directory holds files that are not Rust, and nothing below an entry point.
        assert!(!compiled("tests/README", &here));
        assert!(!compiled("tests/ui/main.rs/extra.rs", &here));
    }

    #[test]
    fn a_target_directory_is_read_relative_to_the_crate_that_owns_it() {
        let here = [String::new()];
        assert!(!compiled("vendor/other/src/lib.rs", &here));
        assert!(compiled(
            "vendor/other/src/lib.rs",
            &[String::new(), "vendor/other".to_string()]
        ));
    }

    /// A manifest cargo can read; the empty `[workspace]` stops cargo finding chock's own above it.
    const MANIFEST: &str = "[package]\nname = \"fixture\"\nversion = \"0.0.0\"\n\
                            edition = \"2021\"\n[workspace]\n";

    const WITH_MEMBER: &str = "[package]\nname = \"fixture\"\nversion = \"0.0.0\"\n\
                               edition = \"2021\"\n[workspace]\nmembers = [\"benchmark\"]\n";

    const MEMBER: &str = "[package]\nname = \"bench-fixture\"\nversion = \"0.0.0\"\n\
                          edition = \"2021\"\n";

    /// Neither a reason, nor `expect`, nor a `cfg_attr` that is not test-only lets a panic ship;
    /// a suppression written across lines is still one.
    #[test]
    fn a_reason_does_not_let_a_panic_ship() {
        let mut ships: Vec<String> = ["allow", "expect"]
            .into_iter()
            .flat_map(|attr| {
                NEVER_SHIPPED.map(|lint| {
                    format!("#[{attr}({lint}, reason = \"we mean it\")]\nfn f() {{}}\n")
                })
            })
            .collect();
        ships.extend(
            [
                "#[cfg_attr(not(test), allow(unsafe_code, reason = \"deliberate\"))]\nfn f() {}\n",
                "#[cfg_attr(feature = \"x\", expect(clippy::panic))]\nfn f() {}\n",
                "#[allow(\n    unsafe_code,\n    reason = \"the only production unsafe\"\n)]\nfn f() {}\n",
            ]
            .map(String::from),
        );
        for src in ships {
            assert_eq!(rules("src/gates/a.rs", &src), [SHIPPED_SAFETY], "{src}");
        }
    }

    #[test]
    fn a_cfg_attr_gated_on_test_is_left_alone() {
        let gated = "#![cfg_attr(test, allow(unsafe_code))]\npub fn f() {}\n";
        assert_eq!(rules("crates/a/src/lib.rs", gated), Vec::<String>::new());
        // One that names no predicate, or whose arguments do not parse, switches nothing off.
        let broken = "#[cfg_attr()]\n#[cfg_attr(not(test) allow(unsafe_code))]\npub fn f() {}\n";
        assert_eq!(rules("crates/a/src/lib.rs", broken), Vec::<String>::new());
    }

    #[test]
    fn test_code_may_still_switch_those_lints_off() {
        let src = "#[cfg(test)]\nmod tests {\n    #![allow(clippy::unwrap_used, reason = \"a failed \
                   unwrap is the test failing\")]\n    fn t() {}\n}\n";
        assert_eq!(rules("src/gates/a.rs", src), Vec::<String>::new());
    }

    #[test]
    fn an_ordinary_lint_is_still_excused_by_a_reason() {
        let src = "#[allow(dead_code, reason = \"the surface is public\")]\nfn f() {}\n";
        assert_eq!(rules("src/gates/a.rs", src), Vec::<String>::new());
    }

    #[test]
    fn a_module_file_keeps_its_reasoned_inner_allow_and_loses_an_unreasoned_one() {
        // Not a never-shipped lint, so only scope is tested.
        let reasoned = "#![allow(dead_code, reason = \"the surface is public\")]\nfn f() {}\n";
        assert_eq!(
            rules("crates/a/src/test.rs", reasoned),
            Vec::<String>::new()
        );
        let silent = "#![allow(dead_code)]\nfn f() {}\n";
        assert_eq!(
            rules("crates/a/src/test.rs", silent),
            vec![UNREASONED.to_string()]
        );
    }

    #[test]
    fn a_crate_root_is_still_flagged_however_well_it_explains_itself() {
        // Not a never-shipped lint, so only scope is tested.
        let reasoned = "#![allow(dead_code, reason = \"the surface is public\")]\nfn f() {}\n";
        assert_eq!(
            rules("crates/a/src/lib.rs", reasoned),
            vec![CRATE_LEVEL.to_string()]
        );
    }

    #[test]
    fn an_attribute_naming_both_kinds_reports_only_the_one_that_ships() {
        let src =
            "#[allow(dead_code, clippy::panic, reason = \"a deliberate trade\")]\nfn f() {}\n";
        let found = faults("src/gates/a.rs", src).unwrap();
        let shipped: Vec<String> = found
            .iter()
            .filter(|f| f.item.as_deref() == Some(SHIPPED_SAFETY))
            .map(|f| f.message.clone())
            .collect();
        assert_eq!(
            shipped,
            vec![
                "#[allow(clippy::panic)] lets a panic or an unsafe block into shipped code, which \
                 a stated reason does not change"
                    .to_string()
            ]
        );
    }

    #[test]
    fn a_module_file_is_not_where_a_crate_begins() {
        assert!(is_crate_root("src/lib.rs"));
        assert!(is_crate_root("src/main.rs"));
        assert!(is_crate_root("crates/outpost-core/src/lib.rs"));
        assert!(is_crate_root("crates/a/src/bin/tool.rs"));
        assert!(!is_crate_root("crates/outpost-core/src/test.rs"));
        assert!(!is_crate_root("src/gates/tools.rs"));
        assert!(!is_crate_root("src/bin/deep/nested.rs"));
        assert!(!is_crate_root("build.rs"));
    }

    #[test]
    fn a_feature_no_shipped_build_enables_makes_an_any_test_cfg_a_test_gate() {
        let src = "#[cfg(any(test, feature = \"test-utils\"))]\n\
                   #[allow(clippy::unwrap_used, reason = \"a helper for tests\")]\n\
                   pub fn helper() {}\n";
        let shipped = Delivery::Shipped;
        let judged = |test_only: &dyn Fn(&str) -> bool| {
            judged_with(
                "src/lib.rs",
                src,
                shipped,
                Code::Production,
                &features(test_only),
            )
        };
        // Nothing shipped turns `test-utils` on: the never-shipped rule is not about this.
        assert_eq!(judged(&|f| f == "test-utils").unwrap(), Vec::new());
        // The same feature, reachable from something shipped: it is a suppression that ships.
        assert_eq!(
            testing::items(&judged(&|_| false).unwrap()),
            [SHIPPED_SAFETY]
        );
    }

    /// An owner whose `test_only` features are given, with no `rust-version`.
    fn features(test_only: &dyn Fn(&str) -> bool) -> Owner<'_> {
        Owner {
            test_only,
            promise: None,
        }
    }

    /// Whether a `clippy::panic` allow under `cfg(<cfg>)` is excused as test code.
    fn any_arm(cfg: &str, test_only: &dyn Fn(&str) -> bool) -> bool {
        let src = format!(
            "#[cfg({cfg})]\n#[allow(clippy::panic, reason = \"deliberate\")]\nfn f() {{}}\n"
        );
        judged_with(
            "src/lib.rs",
            &src,
            Delivery::Shipped,
            Code::Production,
            &features(test_only),
        )
        .unwrap()
        .is_empty()
    }

    #[test]
    fn every_arm_of_an_any_has_to_be_test_only_and_an_all_needs_only_one() {
        let only_utils = |f: &str| f == "test-utils";
        assert!(any_arm("any(test, feature = \"test-utils\")", &only_utils));
        // `semantic` ships, so this cfg reaches a shipped build.
        assert!(!any_arm(
            "any(test, feature = \"test-utils\", feature = \"semantic\")",
            &only_utils
        ));
        // Nested, and still every arm.
        assert!(any_arm(
            "any(test, any(feature = \"test-utils\", test))",
            &only_utils
        ));
        // `all()` needs only one test-only arm.
        assert!(any_arm("all(test, feature = \"semantic\")", &|_| false));
        // A feature alone, with nothing shipped enabling it.
        assert!(any_arm("feature = \"test-utils\"", &only_utils));
        assert!(!any_arm("feature = \"semantic\"", &only_utils));
    }

    #[test]
    fn a_module_a_parent_gated_test_only_is_test_code_in_the_file_it_names() {
        let parent = "#[cfg(any(test, feature = \"test-utils\"))]\npub mod helpers;\n";
        let named = test_modules(parent, "src/lib.rs", &|f| f == "test-utils");
        assert_eq!(named, vec!["src/helpers.rs", "src/helpers/mod.rs"]);
        // An ungated module, a module with a body, and a source that will not parse name nothing;
        // the file's own judgement reports the last.
        for src in [
            "pub mod helpers;\n",
            "#[cfg(test)]\nmod helpers { fn f() {} }\n",
            "mod helpers",
        ] {
            let named = test_modules(src, "src/lib.rs", &|_| true);
            assert_eq!(named, Vec::<String>::new(), "{src}");
        }
        // The file it names is test code, so its suppressions are excused.
        let src = "#[allow(clippy::panic, reason = \"deliberate\")]\nfn f() {}\n";
        let owner = features(&|_| false);
        let judged = |code| judged_with("src/helpers.rs", src, Delivery::Shipped, code, &owner);
        let shipped = testing::items(&judged(Code::Production).unwrap());
        assert_eq!(shipped, [SHIPPED_SAFETY]);
        assert_eq!(judged(Code::Test).unwrap(), Vec::new());
    }

    #[test]
    fn a_module_declaration_is_resolved_the_way_rustc_resolves_one() {
        let gated = "#[cfg(test)]\nmod helpers;\n";
        // A crate root and a `mod.rs` own their own directory.
        assert_eq!(
            test_modules(gated, "crates/a/src/lib.rs", &|_| true),
            vec!["crates/a/src/helpers.rs", "crates/a/src/helpers/mod.rs"]
        );
        assert_eq!(
            test_modules(gated, "src/deep/mod.rs", &|_| true),
            vec!["src/deep/helpers.rs", "src/deep/helpers/mod.rs"]
        );
        // Any other module owns the directory named after it.
        assert_eq!(
            test_modules(gated, "src/deep.rs", &|_| true),
            vec!["src/deep/helpers.rs", "src/deep/helpers/mod.rs"]
        );
        // A `#[path]` replaces both candidates, and `r#` only escapes a keyword.
        assert_eq!(
            test_modules(
                "#[cfg(test)]\n#[path = \"d/y.rs\"]\nmod helpers;\n",
                "src/lib.rs",
                &|_| true
            ),
            vec!["src/d/y.rs"]
        );
        // Beside a file that owns a directory, a `#[path]` still starts from the file's own.
        assert_eq!(
            test_modules(
                "#[cfg(test)]\n#[path = \"step_tests.rs\"]\nmod tests;\n",
                "src/step.rs",
                &|_| true
            ),
            vec!["src/step_tests.rs"]
        );
        assert_eq!(
            test_modules("#[cfg(test)]\nmod r#async;\n", "src/lib.rs", &|_| true),
            vec!["src/async.rs", "src/async/mod.rs"]
        );
    }

    #[test]
    fn no_waiver_comment_excuses_a_never_shipped_lint() {
        for lint in NEVER_SHIPPED {
            for waiver in [
                format!("// chock: ignore[{SHIPPED_SAFETY}] we accept this\n"),
                format!("// chock: ignore[{UNREASONED}] we accept this\n"),
                "// chock: ignore[everything] we accept this\n".to_string(),
            ] {
                let src =
                    format!("{waiver}#[allow({lint}, reason = \"deliberate\")]\nfn f() {{}}\n");
                assert_eq!(
                    rules("src/gates/a.rs", &src),
                    vec![SHIPPED_SAFETY.to_string()],
                    "{lint} under {waiver}"
                );
            }
        }
    }

    #[test]
    fn a_member_the_project_says_nobody_receives_is_not_shipped_code() {
        let declared = [
            "conformance/**".to_string(),
            "benchmark/**".to_string(),
            "crates/outpost-xtask".to_string(),
        ];
        assert!(!project::ships("conformance/fuzz/src/main.rs", &declared));
        assert!(!project::ships("benchmark/src/lib.rs", &declared));
        assert!(!project::ships(
            "crates/outpost-xtask/src/main.rs",
            &declared
        ));
        // The member itself, named without anything under it.
        assert!(!project::ships("crates/outpost-xtask", &declared));
        assert!(project::ships("crates/outpost-core/src/lib.rs", &declared));
        // A prefix that is not a path component: this is a different member.
        assert!(project::ships(
            "crates/outpost-xtask-helper/src/lib.rs",
            &declared
        ));
        assert!(project::ships("src/lib.rs", &[]));
    }

    /// An empty pattern would otherwise prefix-match every path.
    #[test]
    fn an_empty_pattern_excludes_nothing() {
        for pattern in ["", "/", "**", "/**"] {
            assert!(
                project::ships("src/lib.rs", &[pattern.to_string()]),
                "{pattern:?}"
            );
        }
    }

    #[test]
    fn below_rust_1_81_a_line_comment_beside_an_allow_is_its_reason() {
        let src = "// the parser reads each byte, so the cast is exact\n\
                   #[allow(clippy::cast_possible_truncation)]\nfn a() {}\n\
                   #[allow(clippy::too_many_lines)] // one match holds the whole table\nfn b() {}\n\
                   /// Docs, which say what `c` does and not why it may be dead.\n\
                   #[allow(dead_code)]\nfn c() {}\n\
                   // short\n#[allow(unused)]\nfn d() {}\n";
        let unreasoned = |promise| {
            let found = judged(
                "src/lib.rs",
                src,
                Delivery::Shipped,
                Release::parse(promise),
            )
            .unwrap();
            let lines = found
                .iter()
                .filter(|f| f.item.as_deref() == Some(UNREASONED));
            lines.filter_map(|f| f.line).collect::<Vec<u32>>()
        };
        assert_eq!(unreasoned("1.70"), [7, 10]);
        assert_eq!(unreasoned("1.81"), [2, 4, 7, 10]);
        let newest = judged("src/lib.rs", src, Delivery::Shipped, None).unwrap();
        assert_eq!(
            newest.iter().filter_map(|f| f.line).collect::<Vec<u32>>(),
            [2, 4, 7, 10]
        );
        let below = judged("src/lib.rs", src, Delivery::Shipped, Release::parse("1.70")).unwrap();
        assert!(
            below.first().unwrap().message.ends_with(
                "; rust-version 1.70 cannot build `reason = \"…\"`, so write the reason in a `//` \
                 comment on the line above"
            ),
            "{below:?}"
        );
        let message = &newest.first().unwrap().message;
        assert!(!message.contains("rust-version"), "{newest:?}");
    }

    #[test]
    fn a_member_nobody_receives_still_has_to_say_why_it_suppresses() {
        let src = "#[allow(clippy::unwrap_used)]\nfn f() {}\n";
        let unshipped = judged("benchmark/src/lib.rs", src, Delivery::Unshipped, None).unwrap();
        assert_eq!(testing::items(&unshipped), [UNREASONED]);
        let reasoned = "#[allow(clippy::unwrap_used, reason = \"a bench panics\")]\nfn f() {}\n";
        assert_eq!(
            judged("benchmark/src/lib.rs", reasoned, Delivery::Unshipped, None).unwrap(),
            Vec::new()
        );
    }

    /// A crate cargo can read: `manifest` as its `Cargo.toml`, then `files`.
    fn crate_of(manifest: &str, files: &[(&str, &str)]) -> crate::testdir::Held {
        let mut all = vec![("Cargo.toml", manifest)];
        all.extend_from_slice(files);
        crate::testdir::Held::tree("source-gate", &all)
    }

    fn ctx_of(files: &[(&str, &str)]) -> crate::testdir::Held {
        crate::testdir::Held::tree("source-gate", files)
    }

    /// What the gate measures in a crate of `MANIFEST` and `files`.
    fn measured(files: testing::Files<'_>) -> Series {
        measure(&crate_of(MANIFEST, files)).unwrap()
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn a_crate_file_that_only_include_reads_may_not_parse() {
        let lib = "#[allow(dead_code)]\npub const T: [u8; 2] = include!(\"table.rs\");\n";
        let series = measured(&[("src/lib.rs", lib), ("src/table.rs", "[1, 2]\n")]);
        assert_eq!(series.get(&format!("src/lib.rs#{UNREASONED}")), Some(1));
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn a_module_that_its_parent_gates_on_test_is_test_code() {
        let unverified = "fn c() {\n    let _ = reqwest::Client::builder().danger_accept_invalid_certs(true);\n}\n";
        let series = measured(&[
            ("src/lib.rs", "mod net;\n#[cfg(test)]\nmod helpers;\n"),
            ("src/net.rs", unverified),
            ("src/helpers.rs", unverified),
        ]);
        assert_eq!(series.get(&format!("src/net.rs#{DISABLED_TLS}")), Some(1));
        assert_eq!(series.get(&format!("src/helpers.rs#{DISABLED_TLS}")), None);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn source_reads_a_real_tree_and_reports_paths_relative_to_its_root() {
        let series = measured(&[
            ("src/lib.rs", "#![allow(dead_code)]\n"),
            ("docs/sample.rs", "#![allow(dead_code)]\n"),
        ]);
        // cargo does not compile `docs/`, so only the `src/` file counts.
        assert_eq!(series.get(&format!("src/lib.rs#{CRATE_LEVEL}")), Some(1));
        assert_eq!(series.get(&format!("src/lib.rs#{UNREASONED}")), Some(1));
        assert_eq!(series.get(&format!("docs/sample.rs#{CRATE_LEVEL}")), None);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn a_real_tree_with_every_suppression_accounted_for_passes() {
        let lib = "#[allow(dead_code, reason = \"the surface is public\")]\npub fn f() {}\n";
        assert_eq!(measured(&[("src/lib.rs", lib)]), Series::new());
    }

    /// A crate with a suppression in each of two places that sit behind `test-utils`.
    fn gated_helpers(manifest: &str) -> crate::testdir::Held {
        let suppression = "#[allow(clippy::unwrap_used, reason = \"a helper for tests\")]\n\
                           pub fn helper() {}\n";
        let gate = "#[cfg(any(test, feature = \"test-utils\"))]";
        let lib = format!("{gate}\npub mod helpers;\n{gate}\n{suppression}");
        ctx_of(&[
            ("Cargo.toml", manifest),
            ("src/lib.rs", &lib),
            ("src/helpers.rs", suppression),
        ])
    }

    /// Only a dev-dependency enables `test-utils`, so both the item and `helpers` are test code.
    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn the_gate_excuses_a_suppression_no_shipped_build_can_reach() {
        let manifest = "[package]\nname = \"fixture\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\
                        [workspace]\n[features]\ntest-utils = []\nsemantic = []\n\
                        [dev-dependencies]\nfixture = { path = \".\", features = [\"test-utils\"] }\n";
        assert_eq!(measure(&gated_helpers(manifest)).unwrap(), Series::new());
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn the_gate_reports_a_suppression_a_shipped_feature_reaches() {
        let manifest = "[package]\nname = \"fixture\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\
                        [workspace]\n[features]\ndefault = [\"test-utils\"]\ntest-utils = []\n";
        let series = measure(&gated_helpers(manifest)).unwrap();
        assert_eq!(series.get(&format!("src/lib.rs#{SHIPPED_SAFETY}")), Some(1));
        assert_eq!(
            series.get(&format!("src/helpers.rs#{SHIPPED_SAFETY}")),
            Some(1)
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn a_corpus_file_the_parser_rejects_does_not_stop_the_gate_reading_the_crate() {
        let series = measured(&[
            ("src/lib.rs", "#[allow(dead_code)]\nfn f() {}\n"),
            ("tests/corpus/broken.rs", "fn f( {\n"),
        ]);
        let key = format!("src/lib.rs#{UNREASONED}");
        assert_eq!(crate::testdir::rows(&series), [(key.as_str(), 1)]);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn a_module_the_integration_tests_share_is_read_where_cargo_compiles_it() {
        let series = measured(&[
            ("src/lib.rs", "mod util;\n"),
            ("src/util.rs", "pub fn u() {}\n"),
            ("tests/it.rs", "mod common;\n#[test]\nfn t() {}\n"),
            ("tests/common/mod.rs", "#![allow(dead_code)]\nmod deeper;\n"),
            ("tests/common/deeper.rs", "#[allow(unused)]\nfn x() {}\n"),
            ("tests/corpus/case.rs", "#[allow(unused)]\nfn y() {}\n"),
        ]);
        assert_eq!(
            [
                "tests/common/mod.rs",
                "tests/common/deeper.rs",
                "tests/corpus/case.rs"
            ]
            .map(|file| series.get(&format!("{file}#{UNREASONED}"))),
            [Some(1), Some(1), None]
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn the_gate_applies_the_projects_not_shipped_list() {
        let files = [
            (
                "src/lib.rs",
                "#[allow(clippy::panic, reason = \"deliberate\")]\npub fn f() {}\n",
            ),
            ("benchmark/Cargo.toml", MEMBER),
            (
                "benchmark/src/lib.rs",
                "#[allow(clippy::panic, reason = \"a bench panics\")]\npub fn f() {}\n",
            ),
        ];
        let shipped = |not_shipped: &[&str], file: &str| {
            let mut ctx = crate_of(WITH_MEMBER, &files);
            ctx.not_shipped = not_shipped.iter().map(ToString::to_string).collect();
            measure(&ctx)
                .unwrap()
                .get(&format!("{file}#{SHIPPED_SAFETY}"))
        };
        assert_eq!(shipped(&[], "benchmark/src/lib.rs"), Some(1));
        assert_eq!(shipped(&["benchmark/**"], "benchmark/src/lib.rs"), None);
        // What ships is untouched by the declaration.
        assert_eq!(shipped(&["benchmark/**"], "src/lib.rs"), Some(1));
    }

    fn rules(path: &str, src: &str) -> Vec<String> {
        testing::items(&faults(path, src).unwrap())
    }

    /// A target or a module it declares that is not text is stepped over; a file that cannot be
    /// read at all is an error.
    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn a_source_file_that_is_not_text_is_stepped_over_rather_than_ending_the_gate() {
        let err = readable(Path::new("/nonexistent-chock-root/a.rs"), "a.rs").unwrap_err();
        assert!(err.starts_with("a.rs: "), "{err}");
        let nowhere = crate::run::Ctx::at(Path::new("/nonexistent-chock-root"));
        assert!(sources(&nowhere).is_err());
        let lib = ("src/lib.rs", "#![allow(dead_code)]\n");
        let it = ("tests/it.rs", "mod common;\n");
        let ctx = crate_of(MANIFEST, &[lib, it, ("tests/common/mod.rs", "")]);
        for binary in ["src/binary.rs", "tests/common/mod.rs"] {
            std::fs::write(ctx.root.join(binary), [0xff, 0xfe, 0x00]).unwrap();
        }
        let series = measure(&ctx).unwrap();
        assert_eq!(series.get(&format!("src/lib.rs#{CRATE_LEVEL}")), Some(1));
        assert_eq!(series.get(&format!("src/binary.rs#{CRATE_LEVEL}")), None);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn a_tree_holding_a_file_the_parser_rejects_reports_that_it_could_not_run() {
        let ctx = crate_of(MANIFEST, &[("src/lib.rs", "fn f( {\n")]);
        assert!(measure(&ctx).unwrap_err().starts_with("src/lib.rs: line 1"));
    }

    #[test]
    fn a_crate_root_keeps_its_modules_beside_it_and_a_module_keeps_them_below() {
        let here = [String::new()];
        let nested = [String::new(), "crates/a".to_string()];
        assert_eq!(
            [
                modules_beside("tests/it.rs", &here),
                modules_beside("examples/demo.rs", &here),
                modules_beside("benches/speed.rs", &here),
                modules_beside("src/bin/tool.rs", &here),
                modules_beside("build.rs", &here),
                modules_beside("crates/a/tests/it.rs", &nested),
                modules_beside("src/lib.rs", &here),
                modules_beside("src/net.rs", &here),
                modules_beside("tests/common/mod.rs", &here),
            ],
            [
                "tests",
                "examples",
                "benches",
                "src/bin",
                "",
                "crates/a/tests",
                "src",
                "src/net",
                "tests/common",
            ]
        );
    }

    #[test]
    fn every_module_declaration_names_the_files_rustc_would_look_for() {
        let src = "mod a;\nmod inline {}\n#[path = \"x/y.rs\"]\nmod c;\n";
        let here = [String::new()];
        for (file, names) in [
            ("src/lib.rs", ["src/a.rs", "src/a/mod.rs", "src/x/y.rs"]),
            ("build.rs", ["a.rs", "a/mod.rs", "x/y.rs"]),
            // Outside a crate root or `mod.rs`, a `#[path]` is relative to the file's own directory.
            (
                "src/step.rs",
                ["src/step/a.rs", "src/step/a/mod.rs", "src/x/y.rs"],
            ),
        ] {
            assert_eq!(declared(src, file, &here), names, "{file}");
        }
        let broken = declared("mod broken {", "src/lib.rs", &here);
        assert_eq!(broken, Vec::<String>::new());
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri did not end this test in 15 minutes")]
    fn chocks_own_source_trips_no_rule() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let here = Ctx::at(root);
        let mut found = Vec::new();
        for path in sources(&here).unwrap().0 {
            let shown = project::relative(root, &path);
            let src = std::fs::read_to_string(&path).unwrap();
            found.extend(faults(&shown, &src).unwrap().iter().map(Finding::render));
        }
        assert_eq!(found, Vec::<String>::new());
    }
}
