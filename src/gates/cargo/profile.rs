//! The `profile` gate: the release profile takes the wins that cost only compile time, no manifest
//! or cargo-config setting silences a check for the whole build, and lint tables meet the floor.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::project::workspace::{Metadata, Package};

use crate::gates::source::NEVER_SHIPPED;
use crate::project;
use crate::project::release::{self, Release};
use crate::run::report::Finding;
use crate::run::verdicts::Reads;
use crate::run::{Ctx, Gate, Group, Kind, Outcome};

mod floor;
mod toml;
use toml::parse;

pub use floor::Floor;

/// Holds the release profile, the cargo config and each lint table to the rules of this module.
pub const GATE: Gate = Gate::new(
    "profile",
    Group::Quality,
    Kind::Binary(check),
    "the release profile takes the wins that cost only compile time, nothing in the \
     manifest or the cargo config silences a check for the whole build, and each lint \
     table meets the lint floor",
)
.reading(Reads::cargo("profile-v1"));

const MANIFEST: &str = "Cargo.toml";

/// Read from the workspace root only, because cargo ignores `[profile]` in a member manifest.
const RELEASE: &str = "profile.release";

/// The profile local builds and tests use, also read from the workspace root.
const DEV: &str = "profile.dev";

fn check(ctx: &Ctx) -> Result<Outcome, String> {
    let review = review(&read(ctx)?)?;
    let passed = review.failures.is_empty();
    let findings = [review.failures, review.notes, review.dev, review.floor].concat();
    Ok(Outcome {
        passed,
        ..Outcome::noted(findings)
    })
}

/// The gate's findings, split by whether they fail it; notes are only advisory.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Review {
    /// The findings that fail the gate.
    pub failures: Vec<Finding>,
    /// Advisory notes on the release profile; none of them fails the gate.
    pub notes: Vec<Finding>,
    /// Advisory notes on the dev profile, kept apart from the release `notes`.
    pub dev: Vec<Finding>,
    /// Advisory gaps in the lint floor, kept apart so the release `notes` read as before.
    pub floor: Vec<Finding>,
}

impl Review {
    fn fail(&mut self, finding: Finding) {
        self.failures.push(finding);
    }

    fn note(&mut self, finding: Finding) {
        self.notes.push(advisory(finding));
    }
}

/// The finding with its item prefixed `advisory, `, so no reader takes it for a failure.
fn advisory(finding: Finding) -> Finding {
    let setting = finding.item.clone().unwrap_or_default();
    finding.item(&format!("advisory, {setting}"))
}

/// The text of every file the gate reads; `members` is keyed by the path a finding prints.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Sources {
    /// The text of the root manifest, which alone holds `[profile]`.
    pub root: String,
    /// The text of each member manifest, for its lint table.
    pub members: BTreeMap<String, String>,
    /// The cargo configuration: the name it was found under, then its text.
    pub config: Option<(String, String)>,
    /// Whether the workspace ships an executable; a library's consumers compile it with their own
    /// release profile.
    pub binary: bool,
    /// Clippy's own configuration at the root: the name it was found under, then its text.
    pub clippy: Option<(String, String)>,
    /// How `lint_floor` holds each lint table to the floor.
    pub floor: Floor,
    /// The `rust-version` of each member that sets one, keyed by its directory.
    pub promises: BTreeMap<String, Release>,
}

/// Applies every rule to the gathered text. A file that does not parse is an error, never a pass.
/// # Errors
/// Returns `Err` when a manifest, the cargo config or the clippy config does not parse.
pub fn review(sources: &Sources) -> Result<Review, String> {
    let root = parse(&sources.root).map_err(|e| format!("{MANIFEST}: {e}"))?;
    let mut review = Review::default();
    release_profile(&root, sources, &mut review);
    lints(sources, &root, &mut review)?;
    rustflags(sources, &mut review)?;
    review.dev = dev_profile(&root);
    Ok(review)
}

/// The lint rules: no table silences a check for the whole build, and each meets the lint floor.
fn lints(sources: &Sources, root: &Doc, review: &mut Review) -> Result<(), String> {
    lint_tables(sources, root, review)?;
    floor::clippy_config(sources, review)
}

fn release_profile(doc: &Doc, sources: &Sources, review: &mut Review) {
    if sources.binary {
        free_wins(doc, review);
        unchecked_overflow(doc, review);
    }
    if doc.get(&under(RELEASE, "debug")).is_some_and(is_full_debug)
        && !turned_on(doc, "strip", STRIP)
    {
        review.fail(about(
            doc,
            "debug",
            "release builds ship full debug information unstripped, so absolute build paths travel inside the binary",
        ));
    }
    advisories(doc, review);
}

/// The three settings that cost only compile time, and what a release build loses without each.
const FREE_WINS: [(&str, &str); 3] = [
    (
        "strip",
        "release builds keep their symbol table, which the binary does not need to run: `strip = true` drops it",
    ),
    (
        "lto",
        "release builds optimise each unit in isolation: `lto = true` lets the linker drop code nothing reaches",
    ),
    (
        "codegen-units",
        "release builds are split across 16 codegen units, which hides optimisations from each other: `codegen-units = 1` restores them",
    ),
];

/// Advises each of `FREE_WINS` that the profile lacks. Advisory, since most projects would trip it.
fn free_wins(doc: &Doc, review: &mut Review) {
    let one_unit = doc.get(&under(RELEASE, "codegen-units")) == Some(&Value::Int(1));
    let linked_whole = turned_on(doc, "lto", &["fat", "thin", "true"]);
    let held = [turned_on(doc, "strip", STRIP), linked_whole, one_unit];
    for (held, (key, why)) in held.into_iter().zip(FREE_WINS) {
        if !held {
            review.note(about(doc, key, why));
        }
    }
}

/// Fails an explicit `overflow-checks = false`. An absent key is cargo's default, the norm, which
/// also wraps, so it is only advised.
fn unchecked_overflow(doc: &Doc, review: &mut Review) {
    match doc.get(&under(RELEASE, "overflow-checks")) {
        Some(Value::Bool(false)) => review.fail(about(
            doc,
            "overflow-checks",
            "the release profile turns overflow checks off, so integer overflow wraps silently in the shipped binary",
        )),
        None => review.note(about(
            doc,
            "overflow-checks",
            "release builds let integer overflow wrap silently: `overflow-checks = true` makes an overflow panic",
        )),
        Some(_) => {}
    }
}

/// Settings that trade speed or behaviour rather than compile time: reported, never enforced.
fn advisories(doc: &Doc, review: &mut Review) {
    if doc.text(&under(RELEASE, "panic")) == Some("abort") {
        review.note(about(
            doc,
            "panic",
            "`panic = \"abort\"` removes unwinding: a panic can no longer be caught and destructors stop running",
        ));
    }
    if matches!(doc.text(&under(RELEASE, "opt-level")), Some("z" | "s")) {
        review.note(about(
            doc,
            "opt-level",
            "the release profile optimises for size rather than speed, which is a trade this gate reports and never enforces",
        ));
    }
}

/// Advice on the dev profile. It changes only build speed, so none of it fails the gate.
fn dev_profile(doc: &Doc) -> Vec<Finding> {
    let mut advice = Review::default();
    // Absent means cargo's dev default, which is full debug information.
    if doc.get(&under(DEV, "debug")).is_none_or(is_full_debug) {
        advice.note(about_in(
            doc,
            DEV,
            "debug",
            "dev builds carry full debug information: `debug = \"line-tables-only\"` keeps panic line numbers and compiles and links faster",
        ));
        if !matches!(
            doc.text(&under(DEV, "split-debuginfo")),
            Some("unpacked" | "packed")
        ) {
            advice.note(about_in(
                doc,
                DEV,
                "split-debuginfo",
                "full debug information passes through the linker on every dev build: `split-debuginfo = \"unpacked\"` leaves it beside the objects",
            ));
        }
    }
    advice.notes
}

/// The directories `[workspace] exclude` keeps out of this workspace, as the manifest writes them.
pub(crate) fn excluded_members(manifest: &str) -> Result<Vec<String>, String> {
    let doc = parse(manifest).map_err(|e| format!("{MANIFEST}: {e}"))?;
    Ok(match doc.get("workspace.exclude") {
        Some(Value::List(dirs)) => dirs
            .iter()
            .map(|dir| dir.trim_end_matches('/').to_string())
            .collect(),
        _ => Vec::new(),
    })
}

/// Where a release-profile finding points: at the setting when it is written, at the section
/// header when it is not, and at the manifest alone when neither is there.
fn about(doc: &Doc, setting: &str, message: &str) -> Finding {
    about_in(doc, RELEASE, setting, message)
}

fn about_in(doc: &Doc, table: &str, setting: &str, message: &str) -> Finding {
    let finding = Finding::at(MANIFEST, message).item(&format!("{table}.{setting}"));
    match doc
        .line(&under(table, setting))
        .or_else(|| doc.tables.get(table).copied())
    {
        Some(line) => finding.line(line),
        None => finding,
    }
}

/// The `strip` modes that drop the symbol table; `strip = "debuginfo"` keeps the symbols.
const STRIP: &[&str] = &["symbols", "true"];

/// Whether release sets `key` to `true` or to one of `modes`.
fn turned_on(doc: &Doc, key: &str, modes: &[&str]) -> bool {
    match doc.get(&under(RELEASE, key)) {
        Some(Value::Bool(on)) => *on,
        Some(Value::Text(mode)) => modes.contains(&mode.as_str()),
        _ => false,
    }
}

fn is_full_debug(value: &Value) -> bool {
    matches!(value, Value::Bool(true) | Value::Int(2))
        || matches!(value, Value::Text(name) if name == "full")
}

/// One lint namespace: the groups and single rules whose crate-wide `allow` removes a check.
struct Tool {
    name: &'static str,
    groups: &'static [&'static str],
    rules: &'static [&'static str],
}

/// Clippy's default lints that flag a likely bug, plus the three that keep panics out of shipped
/// code. Others, such as `type_complexity`, are a project's own call.
const CLIPPY: Tool = Tool {
    name: "clippy",
    groups: &[
        "all",
        "correctness",
        "suspicious",
        "complexity",
        "perf",
        "style",
    ],
    rules: &[
        "arc_with_non_send_sync",
        "await_holding_lock",
        "await_holding_refcell_ref",
        // Allowed crate-wide, these ship a panic without the per-site reason `source` requires.
        "expect_used",
        "missing_safety_doc",
        "mut_mutex_lock",
        "panic",
        "permissions_set_readonly_false",
        "ptr_arg",
        "redundant_allocation",
        "suspicious_command_arg_space",
        "unwrap_used",
        "zombie_processes",
    ],
};

/// rustc's lint groups, plus `unsafe_code`; allowing any other single lint is a project's own call.
const RUST: Tool = Tool {
    name: "rust",
    groups: &[
        "warnings",
        "future_incompatible",
        "nonstandard_style",
        "unused",
    ],
    rules: &["unsafe_code"],
};

/// The finding for a catalogued rule allowed crate-wide. It names the cost, not who enabled the
/// rule, since some, such as `unwrap_used`, are off by default.
const WHOLE_CRATE: &str =
    "allowed for the whole crate, where an `#[allow]` at the site it fires on would carry a reason";

impl Tool {
    /// The finding for an `allow` on this rule, or `None` outside the catalogue. `-` and `_` are
    /// interchangeable in a lint name.
    fn cost(&self, rule: &str) -> Option<String> {
        let name = rule.replace('-', "_");
        if self.groups.contains(&name.as_str()) {
            return Some(format!(
                "the whole \"{rule}\" group is allowed, which switches off every lint inside it for this crate"
            ));
        }
        self.rules
            .contains(&name.as_str())
            .then(|| WHOLE_CRATE.to_string())
    }
}

/// Judges each member's `[lints]` against the catalogue and the floor. A member setting
/// `workspace = true` inherits the root's `[workspace.lints]`, which is judged once, at the root.
fn lint_tables(sources: &Sources, root: &Doc, review: &mut Review) -> Result<(), String> {
    // The promise of each member that inherits the workspace lints.
    let mut inheriting = Vec::new();
    for (path, text) in &sources.members {
        let doc = parse(text).map_err(|e| format!("{path}: {e}"))?;
        let promise = project::crate_dir(path).and_then(|dir| sources.promises.get(&dir).copied());
        if doc.get("lints.workspace") == Some(&Value::Bool(true)) {
            inheriting.push(promise);
            continue;
        }
        permissive(&doc, ("lints", path), (sources.floor, promise), review);
    }
    if !inheriting.is_empty() {
        // A member with no promise builds on the newest Rust, so only the others can lower it.
        let lowest = inheriting.into_iter().flatten().min();
        let held = (sources.floor, lowest);
        permissive(root, ("workspace.lints", MANIFEST), held, review);
    }
    Ok(())
}

/// Fails each catalogued lint the table `key` of `file` sets to `allow`, then holds the table to
/// the floor for `promise`; `deny` and `warn` silence nothing.
fn permissive(
    doc: &Doc,
    (key, file): (&str, &str),
    (least, promise): (Floor, Option<Release>),
    review: &mut Review,
) {
    for tool in [CLIPPY, RUST] {
        for (rule, level, line) in levels(doc, key, tool.name) {
            let cost = if level == "allow" {
                tool.cost(rule)
            } else {
                None
            };
            if let Some(message) = cost {
                review.fail(
                    Finding::at(file, &message)
                        .line(line)
                        .item(&format!("{}::{rule}", tool.name)),
                );
            }
        }
    }
    floor::hold(&floor::Table { doc, key, file }, least, promise, review);
}

/// Every level one lint table sets, however the table spells it: a bare level, or the detailed
/// form whose `level` key carries it. `priority` says where a rule applies, not whether.
fn levels<'d>(doc: &'d Doc, table: &str, tool: &str) -> Vec<(&'d str, &'d str, u32)> {
    let prefix = format!("{table}.{tool}.");
    let mut found = Vec::new();
    for (key, (value, line)) in &doc.keys {
        let Some(rest) = key.strip_prefix(&prefix) else {
            continue;
        };
        let (rule, field) = rest
            .split_once('.')
            .map_or((rest, None), |(r, f)| (r, Some(f)));
        if let (None | Some("level"), Value::Text(level)) = (field, value) {
            found.push((rule, level.as_str(), *line));
        }
    }
    found
}

/// Fails flags that switch a check off in the root cargo config's `build` and `target` tables.
/// No config file means no finding.
fn rustflags(sources: &Sources, review: &mut Review) -> Result<(), String> {
    let Some((file, text)) = &sources.config else {
        return Ok(());
    };
    let doc = parse(text).map_err(|e| format!("{file}: {e}"))?;
    let carry_flags = doc.keys.iter().filter(|(key, _)| {
        key.as_str() == "build.rustflags"
            || (key.starts_with("target.") && key.ends_with(".rustflags"))
    });
    for (key, (value, line)) in carry_flags {
        for flag in neutralizing(&arguments(value)) {
            let message = format!("\"{flag}\" switches a check off for every build");
            review.fail(Finding::at(file, &message).line(*line).item(key));
        }
    }
    Ok(())
}

/// The flags from a list or one space-separated string, as cargo accepts. Any other shape yields
/// none, as refusing it is cargo's job.
fn arguments(value: &Value) -> Vec<String> {
    match value {
        Value::List(items) => items.clone(),
        Value::Text(joined) => joined.split_whitespace().map(str::to_string).collect(),
        Value::Bool(_) | Value::Int(_) | Value::Table(_) | Value::Other => Vec::new(),
    }
}

const CAP_LINTS: &str = "--cap-lints allow";
const ALLOW_WARNINGS: &str = "-A warnings";
const NO_OVERFLOW: &str = "-C overflow-checks=off";

/// The check-silencing flags, each in one canonical spelling. A flag may span one or two arguments.
fn neutralizing(arguments: &[String]) -> Vec<&'static str> {
    let mut matched = Vec::new();
    let mut rest = arguments;
    while let Some((argument, after)) = rest.split_first() {
        let next = after.first().map_or("", String::as_str);
        let (flag, consumed) = neutralized(argument, next);
        if let Some(flag) = flag {
            matched.push(flag);
        }
        rest = rest.get(consumed..).unwrap_or_default();
    }
    matched
}

fn neutralized(argument: &str, next: &str) -> (Option<&'static str>, usize) {
    match argument {
        "--cap-lints" if next == "allow" => (Some(CAP_LINTS), 2),
        "--cap-lints=allow" => (Some(CAP_LINTS), 1),
        "-A" | "--allow" if next == "warnings" => (Some(ALLOW_WARNINGS), 2),
        "-Awarnings" | "--allow=warnings" => (Some(ALLOW_WARNINGS), 1),
        "-A" | "--allow" if never_shipped(next) => (Some(ALLOW_SHIPPED), 2),
        other if allowed_by_name(other).is_some_and(never_shipped) => (Some(ALLOW_SHIPPED), 1),
        "-C" | "--codegen" if unchecks_overflow(next) => (Some(NO_OVERFLOW), 2),
        _ => joined(argument),
    }
}

const ALLOW_SHIPPED: &str =
    "-A of clippy::unwrap_used, clippy::expect_used, clippy::panic or unsafe_code";

/// Whether `source` keeps this lint out of shipped code; a build-wide allow bypasses that.
fn never_shipped(lint: &str) -> bool {
    NEVER_SHIPPED.contains(&lint)
}

/// The lint in a joined allow such as `-Aclippy::panic` or `--allow=clippy::panic`.
fn allowed_by_name(argument: &str) -> Option<&str> {
    argument
        .strip_prefix("-A")
        .or_else(|| argument.strip_prefix("--allow="))
        .filter(|rest| !rest.is_empty())
}

fn joined(argument: &str) -> (Option<&'static str>, usize) {
    let setting = argument
        .strip_prefix("-C")
        .or_else(|| argument.strip_prefix("--codegen="));
    match setting {
        Some(setting) if unchecks_overflow(setting) => (Some(NO_OVERFLOW), 1),
        _ => (None, 1),
    }
}

fn unchecks_overflow(setting: &str) -> bool {
    setting.split_once('=').is_some_and(|(key, value)| {
        key == "overflow-checks" && matches!(value, "off" | "false" | "no" | "n" | "0")
    })
}

/// Whether this package ships an executable. A `publish = false` member is taken as an example or
/// dev helper.
fn ships_a_binary(package: &Package) -> bool {
    let publishable = package.publish.as_ref().is_none_or(|to| !to.is_empty());
    publishable
        && package
            .targets
            .iter()
            .any(|target| target.kind.iter().any(|kind| kind == "bin"))
}

/// Reads the manifests and cargo config. `cargo metadata` names the root, members and binaries but
/// not `[profile]` or `[lints]`, so those come from the files.
fn read(ctx: &Ctx) -> Result<Sources, String> {
    collect(&Metadata::of(&ctx.root)?, Floor::of(ctx.lint_floor))
}

fn collect(metadata: &Metadata, floor: Floor) -> Result<Sources, String> {
    let root = Path::new(&metadata.workspace_root);
    let mut sources = at_root(root, floor)?;
    for package in super::members(metadata) {
        let manifest = Path::new(&package.manifest_path);
        sources
            .members
            .insert(project::relative(root, manifest), slurp(manifest)?);
        sources.binary |= ships_a_binary(package);
    }
    sources.promises = release::promises(metadata);
    Ok(sources)
}

/// The files at the workspace root: its manifest, cargo's config and clippy's.
fn at_root(root: &Path, floor: Floor) -> Result<Sources, String> {
    Ok(Sources {
        root: slurp(&root.join(MANIFEST))?,
        config: first_of(root, [".cargo/config.toml", ".cargo/config"])?,
        clippy: first_of(root, [".clippy.toml", "clippy.toml"])?,
        floor,
        ..Sources::default()
    })
}

/// The first of `names` that is a file, and its text: each tool reads its own names in that order.
fn first_of(root: &Path, names: [&str; 2]) -> Result<Option<(String, String)>, String> {
    for name in names {
        let path = root.join(name);
        if path.is_file() {
            return Ok(Some((name.to_string(), slurp(&path)?)));
        }
    }
    Ok(None)
}

fn slurp(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

/// One TOML value in the shapes this gate reads; any other legal TOML is `Other`, not an error.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Value {
    Bool(bool),
    Int(i64),
    Text(String),
    List(Vec<String>),
    Table(Vec<(String, Value, u32)>),
    Other,
}

/// Leaf settings by dotted path, with their lines. Flat, so a table header and a dotted key naming
/// the same setting land on one key.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Doc {
    keys: BTreeMap<String, (Value, u32)>,
    tables: BTreeMap<String, u32>,
}

impl Doc {
    fn get(&self, path: &str) -> Option<&Value> {
        self.keys.get(path).map(|(value, _)| value)
    }

    fn line(&self, path: &str) -> Option<u32> {
        self.keys.get(path).map(|(_, line)| *line)
    }

    fn text(&self, path: &str) -> Option<&str> {
        match self.get(path) {
            Some(Value::Text(text)) => Some(text),
            _ => None,
        }
    }
}

fn under(table: &str, key: &str) -> String {
    format!("{table}.{key}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gates::testing::Files;
    use crate::project::workspace::Target;

    #[test]
    fn a_rustflag_allowing_a_lint_that_keeps_a_panic_out_is_caught() {
        for lint in NEVER_SHIPPED {
            let spellings = [
                vec!["-A".to_string(), lint.to_string()],
                vec![format!("-A{lint}")],
            ];
            for flags in spellings
                .into_iter()
                .chain([vec![format!("--allow={lint}")]])
            {
                assert_eq!(neutralizing(&flags), vec![ALLOW_SHIPPED], "{flags:?}");
            }
        }
    }

    #[test]
    fn a_rustflag_allowing_an_ordinary_lint_is_left_alone() {
        for flags in [
            &["-A", "dead_code"][..],
            &["-Adead_code"],
            &["-C", "debuginfo=0"],
        ] {
            let flags: Vec<String> = flags.iter().map(ToString::to_string).collect();
            assert_eq!(neutralizing(&flags), Vec::<&str>::new(), "{flags:?}");
        }
    }

    #[test]
    fn an_array_of_tables_in_free_form_metadata_does_not_stop_the_gate() {
        let root = "[workspace]\nmembers = []\n\n\
                    [[workspace.metadata.release.pre-release-replacements]]\nfile = \"README.md\"\n";
        assert!(parse(root).is_ok(), "{:?}", parse(root));
        let per_target = "[package]\nname = \"x\"\n\n\
                          [[target.'cfg(windows)'.example]]\nname = \"with_flags\"\n";
        assert!(parse(per_target).is_ok(), "{:?}", parse(per_target));
    }

    #[test]
    fn an_array_of_tables_where_cargo_wants_a_table_is_still_refused() {
        for wrong in [
            "[[profile]]\nx = 1\n",
            "[[profile.release]]\nlto = true\n",
            "[[lints.clippy]]\nall = \"deny\"\n",
            "[[workspace]]\nmembers = []\n",
            "[[build]]\nrustflags = []\n",
        ] {
            assert!(parse(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn stripping_only_debug_info_does_not_satisfy_the_strip_rule() {
        let strips = |text: &str| turned_on(&parse(text).unwrap(), "strip", STRIP);
        assert!(!strips("[profile.release]\nstrip = \"debuginfo\"\n"));
        assert!(strips("[profile.release]\nstrip = \"symbols\"\n"));
        assert!(strips("[profile.release]\nstrip = true\n"));
    }

    /// A release profile with nothing to advise: it takes every free win and keeps overflow checks.
    const FREE: &str =
        "[profile.release]\nstrip = true\nlto = true\ncodegen-units = 1\noverflow-checks = true\n";

    fn from(root: &str) -> Sources {
        Sources {
            root: root.to_string(),
            binary: true,
            ..Sources::default()
        }
    }

    fn with_lints(member: &str) -> Sources {
        with_members(&[("Cargo.toml", member)])
    }

    /// A root that takes every free win, with `members` as its members' manifests.
    fn with_members(members: Files<'_>) -> Sources {
        let mut sources = from(FREE);
        for (path, text) in members {
            sources.members.insert(path.to_string(), text.to_string());
        }
        sources
    }

    fn with_config(config: &str) -> Sources {
        let mut sources = from(FREE);
        sources.config = Some((".cargo/config.toml".to_string(), config.to_string()));
        sources
    }

    pub(super) fn failures(sources: &Sources) -> Vec<String> {
        Finding::rendered(&review(sources).unwrap().failures)
    }

    /// The first failure of `sources`, rendered.
    fn failure(sources: &Sources) -> String {
        failures(sources).into_iter().next().unwrap()
    }

    fn advised(sources: &Sources) -> Vec<String> {
        Finding::rendered(&review(sources).unwrap().notes)
    }

    /// The setting each failure and each of `also` names, without the `advisory, ` label.
    pub(super) fn named(failures: &[Finding], also: &[Finding]) -> Vec<String> {
        let items = failures
            .iter()
            .chain(also)
            .filter_map(|finding| finding.item.as_deref());
        items
            .map(|item| item.trim_start_matches("advisory, ").to_string())
            .collect()
    }

    /// Adds two members that take their lints from the workspace table.
    pub(super) fn inheriting(sources: &mut Sources) {
        for member in ["crates/one/Cargo.toml", "crates/two/Cargo.toml"] {
            let lints = "[lints]\nworkspace = true\n".to_string();
            sources.members.insert(member.to_string(), lints);
        }
    }

    /// Every setting the review named, failed or advised.
    fn settings(sources: &Sources) -> Vec<String> {
        let read = review(sources).unwrap();
        named(&read.failures, &read.notes)
    }

    #[test]
    fn declining_a_free_win_is_advised_and_never_failed() {
        let bare = "[package]\nname = \"x\"\n";
        assert_eq!(failures(&from(bare)), Vec::<String>::new());
        assert_eq!(
            settings(&from(bare)),
            [
                "profile.release.strip",
                "profile.release.lto",
                "profile.release.codegen-units",
                "profile.release.overflow-checks"
            ]
        );
    }

    #[test]
    fn a_silenced_check_still_fails_where_a_declined_win_does_not() {
        let failed = failures(&with_lints("[lints.clippy]\nstyle = \"allow\"\n"));
        assert!(
            failed.iter().any(|said| said.contains("style")),
            "{failed:?}"
        );
        assert!(
            advised(&with_lints("[lints.clippy]\nstyle = \"allow\"\n")).is_empty(),
            "FREE takes every win, so there is nothing to advise"
        );
    }

    /// A manifest taking every free win says nothing, with no cargo configuration, debug symbols
    /// stripped again, an unread lint table or table array, or the wins as one inline table.
    #[test]
    fn each_manifest_taking_every_free_win_says_nothing() {
        let lints = "\n[workspace.lints.clippy]\nall = \"allow\"\n";
        for extra in ["", "debug = 2\n", lints, "\n[[bin]]\nname = \"demo\"\n"] {
            let manifest = format!("{FREE}{extra}");
            assert_eq!(settings(&from(&manifest)), Vec::<String>::new(), "{extra}");
        }
        let inline = "[profile]\nrelease = { strip = true, lto = true, codegen-units = 1, overflow-checks = true }\n";
        assert_eq!(settings(&from(inline)), Vec::<String>::new());
    }

    /// Each release profile written below, and the free wins it declines.
    #[test]
    fn each_free_win_a_release_profile_declines_is_reported() {
        for (written, declined) in [
            (
                "lto = true\ncodegen-units = 1",
                &["profile.release.strip"][..],
            ),
            (
                "strip = false\nlto = true\ncodegen-units = 1",
                &["profile.release.strip"],
            ),
            ("strip = \"symbols\"\nlto = true\ncodegen-units = 1", &[]),
            ("strip = true\ncodegen-units = 1", &["profile.release.lto"]),
            (
                "strip = true\nlto = \"off\"\ncodegen-units = 1",
                &["profile.release.lto"],
            ),
            ("strip = true\nlto = \"thin\"\ncodegen-units = 1", &[]),
            (
                "strip = true\nlto = true",
                &["profile.release.codegen-units"],
            ),
            (
                "debug = 1\nstrip = false\nlto = true\ncodegen-units = 1",
                &["profile.release.strip"],
            ),
        ] {
            let manifest = format!("[profile.release]\n{written}\noverflow-checks = true\n");
            assert_eq!(settings(&from(&manifest)), declined, "{written}");
        }
    }

    #[test]
    fn a_free_win_finding_points_at_the_line_that_declined_it() {
        let manifest = "[profile.release]\nstrip = false\nlto = true\ncodegen-units = 1\n";
        assert_eq!(
            advised(&from(manifest)).first().unwrap(),
            "Cargo.toml:2: advisory, profile.release.strip: release builds keep their symbol \
             table, which the binary does not need to run: `strip = true` drops it"
        );
    }

    #[test]
    fn a_free_win_nobody_wrote_points_at_the_section_that_should_have_carried_it() {
        let manifest =
            "[package]\nname = \"demo\"\n\n[profile.release]\nstrip = true\nlto = true\n";
        assert_eq!(
            advised(&from(manifest)).first().unwrap(),
            "Cargo.toml:4: advisory, profile.release.codegen-units: release builds are split \
             across 16 codegen units, which hides optimisations from each other: \
             `codegen-units = 1` restores them"
        );
    }

    #[test]
    fn a_workspace_that_builds_no_binary_is_not_held_to_a_release_profile() {
        let sources = Sources {
            root: "[package]\nname = \"demo\"\n".to_string(),
            ..Sources::default()
        };
        assert_eq!(settings(&sources), Vec::<String>::new());
    }

    #[test]
    fn a_binary_its_own_workspace_declines_to_publish_is_not_one_the_project_ships() {
        let helper = |publish| Package {
            id: "dev".to_string(),
            manifest_path: "dev/Cargo.toml".to_string(),
            targets: vec![Target {
                kind: vec!["bin".to_string()],
                ..Target::default()
            }],
            publish,
            ..Package::default()
        };
        assert!(!ships_a_binary(&helper(Some(Vec::new()))));
        assert!(ships_a_binary(&helper(None)));
        assert!(ships_a_binary(&helper(Some(vec!["crates-io".to_string()]))));
        let library = Package {
            targets: vec![Target {
                kind: vec!["lib".to_string()],
                ..Target::default()
            }],
            ..helper(None)
        };
        assert!(!ships_a_binary(&library));
    }

    #[test]
    fn a_release_profile_that_keeps_debug_symbols_is_reported() {
        let manifest =
            "[profile.release]\nstrip = false\nlto = true\ncodegen-units = 1\ndebug = true\n";
        assert!(
            settings(&from(manifest)).contains(&"profile.release.debug".to_string()),
            "{:?}",
            failures(&from(manifest))
        );
    }

    /// The only case reaching `is_full_debug`'s level arm: no stripped or line-table build does.
    #[test]
    fn full_symbols_left_unstripped_carry_build_paths_out_of_the_build() {
        for level in ["2", "true", "\"full\""] {
            let manifest = format!(
                "[profile.release]\ndebug = {level}\nstrip = false\nlto = true\ncodegen-units = 1\n"
            );
            assert!(
                failures(&from(&manifest))
                    .iter()
                    .any(|f| f.contains("build paths")),
                "debug = {level}"
            );
        }
    }

    #[test]
    fn debug_named_full_carries_the_symbols_a_narrower_name_does_not() {
        for (name, expected) in [
            (
                "full",
                // `debug` fails and `strip` is only advised, so the failure is named first.
                vec!["profile.release.debug", "profile.release.strip"],
            ),
            ("line-tables-only", vec!["profile.release.strip"]),
        ] {
            let manifest = format!(
                "[profile.release]\nstrip = false\nlto = true\ncodegen-units = 1\noverflow-checks = true\ndebug = \"{name}\"\n"
            );
            assert_eq!(settings(&from(&manifest)), expected, "{name}");
        }
    }

    #[test]
    fn a_release_profile_that_turns_overflow_checks_off_is_reported() {
        let manifest = FREE.replace("overflow-checks = true", "overflow-checks = false");
        assert_eq!(
            settings(&from(&manifest)),
            ["profile.release.overflow-checks"]
        );
    }

    /// cargo's release default wraps on overflow too, so an absent key is advised once and never
    /// failed; `true` says nothing, and `false` fails as the test above shows.
    #[test]
    fn a_release_profile_that_leaves_overflow_checks_unwritten_is_advised_and_never_failed() {
        let unwritten = from(&FREE.replace("overflow-checks = true\n", ""));
        assert_eq!(failures(&unwritten), Vec::<String>::new());
        assert_eq!(
            advised(&unwritten),
            [
                "Cargo.toml:1: advisory, profile.release.overflow-checks: release builds let integer \
              overflow wrap silently: `overflow-checks = true` makes an overflow panic"
            ]
        );
        assert_eq!(settings(&from(FREE)), Vec::<String>::new());
    }

    #[test]
    fn a_profile_in_a_member_manifest_is_not_reported_because_cargo_ignores_it() {
        let member = (
            "crates/one/Cargo.toml",
            "[profile.release]\nstrip = false\n",
        );
        assert_eq!(settings(&with_members(&[member])), Vec::<String>::new());
    }

    #[test]
    fn aborting_on_panic_is_an_advisory_and_never_fails_the_gate() {
        let manifest = format!("{FREE}panic = \"abort\"\n");
        let review = review(&from(&manifest)).unwrap();
        assert!(review.failures.is_empty(), "{:?}", review.failures);
        assert_eq!(
            review.notes.first().unwrap().render(),
            "Cargo.toml:6: advisory, profile.release.panic: `panic = \"abort\"` removes \
             unwinding: a panic can no longer be caught and destructors stop running"
        );
    }

    #[test]
    fn optimising_for_size_is_an_advisory_and_never_fails_the_gate() {
        let manifest = format!("{FREE}opt-level = \"z\"\n");
        let review = review(&from(&manifest)).unwrap();
        assert!(review.failures.is_empty(), "{:?}", review.failures);
        let note = review.notes.first().unwrap().render();
        assert!(note.contains("optimises for size"), "{:?}", review.notes);
    }

    #[test]
    fn optimising_for_speed_says_nothing_at_all() {
        let manifest = format!("{FREE}opt-level = 3\n");
        assert_eq!(review(&from(&manifest)).unwrap().notes, Vec::new());
    }

    fn dev_advice(root: &str) -> Vec<String> {
        review(&from(root))
            .unwrap()
            .dev
            .iter()
            .filter_map(|finding| finding.item.clone())
            .collect()
    }

    /// No `[profile.dev]` is cargo's default: full debug information, passed through the linker.
    #[test]
    fn a_manifest_without_a_dev_profile_is_advised_both_debug_info_wins() {
        assert_eq!(
            dev_advice(FREE),
            [
                "advisory, profile.dev.debug",
                "advisory, profile.dev.split-debuginfo"
            ]
        );
    }

    /// Line tables, or no debug information whatever build scripts use, need no advice; full
    /// information already split off the link is advised only to trim it.
    #[test]
    fn a_dev_profile_is_advised_only_the_debug_information_win_it_declines() {
        let off = "debug = 0\n\n[profile.dev.build-override]\nopt-level = 0\n";
        for quiet in ["debug = \"line-tables-only\"\n", off] {
            let manifest = format!("[profile.dev]\n{quiet}");
            assert_eq!(dev_advice(&manifest), Vec::<String>::new(), "{quiet}");
        }
        let split = "[profile.dev]\ndebug = true\nsplit-debuginfo = \"unpacked\"\n";
        assert_eq!(dev_advice(split), ["advisory, profile.dev.debug"]);
    }

    #[test]
    fn dev_advice_points_at_the_setting_line_and_never_fails_the_gate() {
        let manifest = "[profile.dev]\ndebug = 2\n";
        let review = review(&from(manifest)).unwrap();
        assert_eq!(
            Finding::rendered(&review.dev),
            [
                "Cargo.toml:2: advisory, profile.dev.debug: dev builds carry full debug \
                 information: `debug = \"line-tables-only\"` keeps panic line numbers and compiles \
                 and links faster",
                "Cargo.toml:1: advisory, profile.dev.split-debuginfo: full debug information \
                 passes through the linker on every dev build: `split-debuginfo = \"unpacked\"` \
                 leaves it beside the objects",
            ]
        );
        assert_eq!(review.failures, Vec::new());
    }

    #[test]
    fn a_lint_table_allowing_a_whole_clippy_group_is_reported() {
        let sources = with_lints("[lints.clippy]\nall = \"allow\"\n");
        assert_eq!(
            failure(&sources),
            "Cargo.toml:2: clippy::all: the whole \"all\" group is allowed, which switches off \
             every lint inside it for this crate"
        );
    }

    /// Each member lint table, and the rules it is reported for: a catalogued rule or a group
    /// allowed in any spelling, but no rule outside the catalogue and no `deny` or `warn`.
    #[test]
    fn each_lint_table_is_reported_for_the_catalogued_rules_it_allows() {
        for (tool, table, allowed) in [
            ("clippy", "ptr_arg = \"allow\"", &["clippy::ptr_arg"][..]),
            ("clippy", "type_complexity = \"allow\"", &[]),
            ("clippy", "all = \"deny\"\nptr_arg = \"warn\"", &[]),
            (
                "clippy",
                "all = { level = \"allow\", priority = -1 }",
                &["clippy::all"],
            ),
            (
                "rust",
                "future-incompatible = \"allow\"",
                &["rust::future-incompatible"],
            ),
            ("rust", "warnings = \"allow\"", &["rust::warnings"]),
        ] {
            let member = format!("[lints.{tool}]\n{table}\n");
            assert_eq!(settings(&with_lints(&member)), allowed, "{member}");
        }
    }

    #[test]
    fn a_rule_allowed_for_the_whole_crate_is_reported_at_its_line_with_what_it_costs() {
        let sources = with_lints(
            "[lints.rust]\nunsafe_code = \"allow\"\n[lints.clippy]\nunwrap_used = \"allow\"\n",
        );
        assert_eq!(
            failures(&sources),
            [
                "Cargo.toml:4: clippy::unwrap_used: allowed for the whole crate, where an \
                 `#[allow]` at the site it fires on would carry a reason",
                "Cargo.toml:2: rust::unsafe_code: allowed for the whole crate, where an \
                 `#[allow]` at the site it fires on would carry a reason",
            ]
        );
    }

    #[test]
    fn a_member_inheriting_the_workspace_lints_is_judged_once_at_the_root() {
        let mut sources = from(&format!(
            "{FREE}\n[workspace.lints.clippy]\nall = \"allow\"\n"
        ));
        inheriting(&mut sources);
        assert_eq!(settings(&sources), ["clippy::all"]);
        assert_eq!(failure(&sources).split(':').next(), Some("Cargo.toml"));
    }

    /// A member that does not inherit is judged under its own path, alone or behind one that does.
    #[test]
    fn a_member_that_does_not_inherit_is_judged_under_its_own_path() {
        let own = ("crates/two/Cargo.toml", "[lints.clippy]\nall = \"allow\"\n");
        let inherits = ("crates/one/Cargo.toml", "[lints]\nworkspace = true\n");
        for members in [vec![own], vec![inherits, own]] {
            let sources = with_members(&members);
            assert_eq!(settings(&sources), ["clippy::all"], "{members:?}");
            let failed = failure(&sources);
            assert!(failed.starts_with("crates/two/Cargo.toml:"), "{failed}");
        }
    }

    #[test]
    fn rustflags_capping_every_lint_are_reported() {
        let sources = with_config("[build]\nrustflags = [\"--cap-lints\", \"allow\"]\n");
        assert_eq!(
            failure(&sources),
            ".cargo/config.toml:2: build.rustflags: \"--cap-lints allow\" switches a check off \
             for every build"
        );
    }

    /// Each spelling of a flag that caps every lint, allows every warning or turns overflow checks
    /// off.
    #[test]
    fn rustflags_allowing_every_warning_or_unchecked_overflow_are_reported_however_spelled() {
        let (warnings, overflow) = ("\"-A warnings\"", "\"-C overflow-checks=off\"");
        for (flags, said) in [
            ("\"--cap-lints=allow\"", "\"--cap-lints allow\""),
            ("[\"-A\", \"warnings\"]", warnings),
            ("\"-Awarnings\"", warnings),
            ("\"--allow=warnings\"", warnings),
            ("[\"-C\", \"overflow-checks=off\"]", overflow),
            ("[\"-Coverflow-checks=no\"]", overflow),
            ("[\"--codegen=overflow-checks=0\"]", overflow),
        ] {
            let sources = with_config(&format!("[build]\nrustflags = {flags}\n"));
            assert!(
                failure(&sources).contains(said),
                "{flags}: {:?}",
                failures(&sources)
            );
        }
    }

    /// A flag outside the closed list says nothing, nor does a value of a shape cargo refuses.
    #[test]
    fn a_rustflag_outside_the_closed_list_is_left_alone() {
        for flags in [
            "[\"-C\", \"target-cpu=native\"]",
            "[1, \"-Awarnings\"]",
            "true",
        ] {
            let sources = with_config(&format!("[build]\nrustflags = {flags}\n"));
            assert_eq!(failures(&sources), Vec::<String>::new(), "{flags}");
        }
    }

    #[test]
    fn rustflags_under_a_target_table_are_read_as_well_as_the_build_table() {
        let config = "[target.x86_64-unknown-linux-gnu]\nrustflags = [\"-Awarnings\"]\n";
        assert_eq!(
            settings(&with_config(config)),
            ["target.x86_64-unknown-linux-gnu.rustflags"]
        );
    }

    #[test]
    fn a_rustflags_array_spanning_several_lines_is_read_whole() {
        let config = "[build]\nrustflags = [\n  \"-D\",\n  \"warnings\",\n  \"-Awarnings\",\n]\n";
        assert_eq!(settings(&with_config(config)), ["build.rustflags"]);
    }

    #[test]
    fn rustflags_written_as_one_string_are_split_into_arguments() {
        let sources = with_config("[build]\nrustflags = \"-D dead_code --cap-lints allow\"\n");
        assert!(
            failure(&sources).contains("\"--cap-lints allow\""),
            "{:?}",
            failures(&sources)
        );
    }

    #[test]
    fn a_manifest_that_is_not_toml_is_refused_rather_than_read_as_clean() {
        let error = review(&from("[profile.release\nstrip = true\n")).unwrap_err();
        assert_eq!(
            error,
            "Cargo.toml: line 2: a table header with no closing bracket"
        );
    }

    #[test]
    fn a_member_manifest_that_is_not_toml_is_refused_under_its_own_path() {
        let mut sources = from(FREE);
        sources
            .members
            .insert("crates/one/Cargo.toml".to_string(), "name = \n".to_string());
        assert!(
            review(&sources)
                .unwrap_err()
                .starts_with("crates/one/Cargo.toml: "),
            "{:?}",
            review(&sources)
        );
    }

    #[test]
    fn a_cargo_configuration_that_is_not_toml_is_refused_rather_than_read_as_clean() {
        let sources = with_config("[build]\nrustflags = [\"-Awarnings\"\n");
        assert_eq!(
            review(&sources).unwrap_err(),
            ".cargo/config.toml: line 3: an array with no closing bracket"
        );
    }

    /// Each text stops inside a string or a statement, and is refused at its line.
    #[test]
    fn a_string_that_never_closes_is_refused_rather_than_swallowing_the_file() {
        let unclosed = "a string with no closing quote";
        for (text, said) in [
            (
                "[profile.release]\nstrip = \"symbols\nlto = true\n",
                format!("line 2: {unclosed}"),
            ),
            ("a = \"x\\", format!("line 1: {unclosed}")),
            ("a b = 1\n", "line 1: a key with no value".to_string()),
            ("= 1\n", "line 1: a key with no name".to_string()),
            ("a =", "line 1: a key with no value".to_string()),
        ] {
            assert_eq!(parse(text), Err(said), "{text}");
        }
    }

    #[test]
    fn a_comment_that_looks_like_a_table_header_is_not_one() {
        let manifest = "# [profile.release]\n[package]\nname = \"demo\"\n";
        assert_eq!(parse(manifest).unwrap().tables.get("profile.release"), None);
    }

    #[test]
    fn a_multi_line_string_holding_a_table_header_is_not_read_as_one() {
        let manifest =
            "[package]\ndescription = \"\"\"\n[profile.release]\nstrip = false\n\"\"\"\n";
        let doc = parse(manifest).unwrap();
        assert_eq!(doc.tables.get("profile.release"), None);
        assert!(doc.get("package.description").is_some());
    }

    /// A dotted key reaches the setting a table header would, and a `[patch."https://…"]` table,
    /// which a manifest that overrides a git dependency carries, does not stop the read.
    #[test]
    fn a_dotted_key_reaches_the_same_setting_as_a_table_header_would() {
        let patched = "[patch.\"https://github.com/o/p\"]\n\
                       thing = { path = \"src/thing\" }\n\
                       [profile.release]\n\
                       lto = true\n";
        for manifest in ["profile.release.lto = true\n", patched] {
            let doc = parse(manifest).unwrap();
            let lto = doc.get("profile.release.lto");
            assert_eq!(lto, Some(&Value::Bool(true)), "{manifest}");
        }
    }

    #[test]
    fn an_array_of_tables_where_a_profile_belongs_is_refused() {
        assert!(parse("[[profile.release]]\nstrip = true\n").is_err());
    }

    /// A quoted key holding a dot is one key, so a quoted `"profile.release"` is not that profile.
    #[test]
    fn a_quoted_key_holding_a_dot_is_not_split_into_two() {
        for (text, key) in [
            ("[target.\"a.b\"]\nrustflags = []\n", "target.a.b"),
            ("[\"profile.release\"]\nlto = true\n", "profile.release"),
        ] {
            let doc = parse(text).unwrap();
            assert_eq!(doc.tables.get(key), None, "{text}");
            let setting = doc.keys.keys().find(|path| path.starts_with(key));
            assert_eq!(setting, None, "{text}");
        }
    }

    #[test]
    fn an_inline_entry_this_gate_cannot_address_leaves_its_neighbours_alone() {
        let doc = parse("[profile.release]\nx = { \"a.b\" = 1, lto = true }\n").unwrap();
        assert_eq!(doc.get("profile.release.x.lto"), Some(&Value::Bool(true)));
        assert_eq!(doc.get("profile.release.x.a.b"), None);
    }

    #[test]
    fn a_comment_after_a_value_is_not_part_of_it() {
        let doc = parse("[profile.release]\ncodegen-units = 1 # one unit\n").unwrap();
        assert_eq!(
            doc.get("profile.release.codegen-units"),
            Some(&Value::Int(1))
        );
        let quoted = parse("a = \"x\\\" # y\"\n").unwrap();
        assert_eq!(quoted.get("a"), Some(&Value::Text("x\\\" # y".to_string())));
    }
}
