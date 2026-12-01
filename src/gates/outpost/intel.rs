//! Gates over Outpost's parsed index and call graph: hazards, lenses, unreferenced and unread code.
//! Each needs `outpost`, so each is opt-in.

use std::collections::BTreeSet;

use serde::Deserialize;

use crate::exec;
use crate::gates::metrics::{dead, prodlines};
use crate::gates::outpost::{Tested, UNKNOWN};
use crate::run::baseline::{Keys, Series};
use crate::run::report::Finding;
use crate::run::{Ctx, Gate, Group, Kind, Measurement, Outcome};

/// Counts syntax that is about to be wrong, as outpost's hazard lenses read it.
pub const HAZARDS: Gate = Gate {
    name: "hazards",
    about: "syntax that is about to be wrong — a value spliced into a command, a comparison whose \
            halves match, a loop re-reading what it just read; needs `outpost`",
    group: Group::OptIn,
    builds: false,
    reads: Some(crate::run::verdicts::OUTPOST),
    kind: Kind::Ratchet {
        measure: hazards,
        // Keyed by file, so a hazard in a file that had none shows as new debt there.
        keys: Keys::Items,
        unit: "hazard(s)",
    },
};

/// Counts shipped Rust that nothing reaches, or that only its own tests reach.
pub const UNREFERENCED: Gate = Gate {
    name: "unreferenced",
    about: "shipped Rust that nothing reaches, or that only its own tests reach; needs `outpost`",
    group: Group::OptIn,
    builds: false,
    reads: Some(crate::run::verdicts::OUTPOST),
    kind: Kind::Ratchet {
        measure: unreferenced,
        keys: Keys::Items,
        unit: "line(s) no shipped path reaches",
    },
};

/// Counts the regions outpost could not read, where no lens judged the code.
pub const UNREAD: Gate = Gate {
    name: "unread",
    about: "regions outpost could not read, so no lens judged them; an advisory that never fails, \
            because a grammar lagging the language is nobody's debt to pay; needs `outpost`",
    group: Group::OptIn,
    builds: false,
    reads: Some(crate::run::verdicts::OUTPOST),
    kind: Kind::Binary(unread),
};

/// Regions Outpost's grammar could not model, reported but never ratcheted: the gap is the tool's.
fn unread(ctx: &Ctx) -> Result<Outcome, String> {
    Ok(gaps(super::once(ctx)?))
}

/// Every unread region as an advisory, with a passing verdict.
fn gaps(check: &super::Check) -> Outcome {
    Outcome::noted(check.read_around.iter().map(|at| gap(at)).collect())
}

/// One region, given as `path:line` or a bare path.
fn gap(at: &str) -> Finding {
    let message = "outpost read around this line, so no lens judged it";
    match at
        .rsplit_once(':')
        .and_then(|(file, line)| line.parse::<u32>().ok().map(|line| (file, line)))
    {
        Some((file, line)) => Finding::at(file, message).line(line),
        None => Finding::at(at, message),
    }
}

/// Keeps a retired hazard lens from reading as hazards that someone fixed.
pub const LENSES: Gate = Gate {
    name: "lenses",
    about: "every hazard lens outpost still reports, so one retired does not read as the hazards \
            being fixed; needs `outpost`",
    group: Group::OptIn,
    builds: false,
    reads: Some(crate::run::verdicts::OUTPOST),
    kind: Kind::AnnotatedRatchet {
        measure: lenses,
        // One row per lens, zeros included, so a missing row means the lens was retired.
        keys: Keys::Census,
        unit: "hazard(s)",
    },
};

fn hazards(ctx: &Ctx) -> Result<Series, String> {
    read_hazards(super::once(ctx)?)
}

/// Its own `outpost measure dead` call: the shared check's `dead_items` is a different analysis
/// and does not set apart the entities whose callers the graph cannot know.
fn unreferenced(ctx: &Ctx) -> Result<Series, String> {
    let out = super::spawn(&ctx.root, &["measure", "dead", "--json"])?;
    read_unreferenced(&out, ctx)
}

/// One row per lens, with the sites of any lens counted past its record.
fn lenses(ctx: &Ctx) -> Result<Measurement, String> {
    let check = super::once(ctx)?;
    let series = read_lenses(check)?;
    let findings = check.sites_over(&series, &ctx.record(LENSES.name));
    Ok(Measurement::of(series, findings))
}

/// The prefix of every hazard lens; the roster comes from Outpost's response, not a list here.
const LENS: &str = "hazard_";

/// The lenses neither gate here counts. A comment run over two lines is for `slop`, which owns
/// comment length and passes a rustdoc section heading that this lens counts.
const LEFT_OUT: [&str; 1] = ["hazard_long_comment_block"];

/// Whether a measure is a hazard lens that `hazards` and `lenses` count.
fn counted(name: &str) -> bool {
    name.starts_with(LENS) && !LEFT_OUT.contains(&name)
}

/// Whether a record key of `gate` is a row an older chock wrote for a lens the gate now leaves out.
/// A run ignores such a row and the next record drops it, so an upgrade asks for no new record.
#[must_use]
pub fn leaves_out(gate: &str, key: &str) -> bool {
    let lens = match key.rsplit_once('#') {
        Some((_, lens)) if gate == HAZARDS.name => lens,
        None if gate == LENSES.name => key,
        _ => return false,
    };
    LEFT_OUT.contains(&lens)
}

fn read_hazards(check: &super::Check) -> Result<Series, String> {
    let mut series = Series::new();
    for lens in check.measures(&counted) {
        for found in lens
            .ran()?
            .findings
            .iter()
            .filter(|found| !found.advisory())
        {
            let key = format!("{}#{}", found.file, lens.measure);
            series.set(&key, series.get(&key).unwrap_or(0) + 1);
        }
    }
    Ok(series)
}

/// One row per lens, zeros included, so a retired lens differs from a quiet one. No `note` counts.
fn read_lenses(check: &super::Check) -> Result<Series, String> {
    let roster = check.measures(&counted);
    if roster.is_empty() {
        return Err(super::nothing_read("lens"));
    }
    let mut series = Series::new();
    for lens in roster {
        let held = &lens.ran()?.findings;
        let debt = held.iter().filter(|found| !found.advisory()).count();
        series.set(&lens.measure, u64::try_from(debt).unwrap_or(u64::MAX));
    }
    Ok(series)
}

#[derive(Deserialize)]
struct Dead {
    #[serde(default)]
    files_indexed: u64,
    #[serde(default)]
    found: Vec<Unreached>,
    /// The lines of the entities the graph cannot know every caller of, kept out of `found`. An
    /// outpost that does not print it may mix them into `found`, so its answer is refused.
    #[serde(default)]
    lines_unknown_callers: Option<u64>,
    #[serde(default)]
    unknown: Vec<super::Unread>,
}

#[derive(Deserialize)]
struct Unreached {
    path: String,
    name: String,
    #[serde(default)]
    start_line: usize,
    #[serde(default)]
    lines: u64,
    #[serde(default)]
    origin: String,
}

/// The `origin` Outpost gives shipped code.
const SHIPPED: &str = "production";

impl Unreached {
    /// Whether this is code that ships: what Outpost says so of, and what it cannot place outside
    /// the code `tested` says only tests build.
    fn ships(&self, tested: Tested<'_>) -> bool {
        match self.origin.as_str() {
            SHIPPED => true,
            UNKNOWN => !tested(&self.path, self.start_line),
            _ => false,
        }
    }
}

fn read_unreferenced(out: &exec::Output, ctx: &Ctx) -> Result<Series, String> {
    let read: Dead = super::read(out, "measure")?;
    answers(&read)?;
    let code = prodlines::TestCode::of(ctx)?;
    let mut found = read.found;
    found.retain(|one| one.ships(&|file, line| code.holds(file, line)));
    unrooted(&found, ctx)
}

/// Whether what Outpost read of the tree can say that nothing calls an entity.
fn answers(read: &Dead) -> Result<(), String> {
    super::answered(&read.unknown)?;
    if read.files_indexed == 0 {
        return Err(super::nothing_read("reference"));
    }
    if read.lines_unknown_callers.is_none() {
        return Err(
            "this outpost does not set apart the code whose callers it cannot know, so \
                    its dead code may be live; update outpost"
                .to_string(),
        );
    }
    Ok(())
}

/// The shipped findings no root reaches, read against the sources in the tree at `ctx`.
fn unrooted(found: &[Unreached], ctx: &Ctx) -> Result<Series, String> {
    let entry_point = |path: &str, name: &str| {
        // chock reads entry points only in Rust, so an entity in another language is left alone.
        let Some(src) = rust_source(ctx, path)? else {
            return Ok(true);
        };
        dead::is_entry_point(&src, name).map_err(|why| format!("{path}: {why}"))
    };
    let named_by = |path: &str, name: &str| {
        let Some(src) = rust_source(ctx, path)? else {
            return Ok(BTreeSet::new());
        };
        dead::named_by(&src, name).map_err(|why| format!("{path}: {why}"))
    };
    let rooted = rooted(found, &entry_point, &named_by)?;
    keyed(found, &|path, name| {
        Ok(rooted
            .iter()
            .any(|&(file, item)| file == path && item == name))
    })
}

/// A finding's file and name.
type Site<'a> = (&'a str, &'a str);

/// Whether something outside the crate calls the function at a file and name.
type Judge<'a> = &'a dyn Fn(&str, &str) -> Result<bool, String>;

/// The names the body of the function at a file and name writes.
type Reader<'a> = &'a dyn Fn(&str, &str) -> Result<BTreeSet<String>, String>;

/// The text of `path` when it is Rust, the one language chock reads entry points in.
fn rust_source(ctx: &Ctx, path: &str) -> Result<Option<String>, String> {
    if std::path::Path::new(path)
        .extension()
        .is_none_or(|ext| ext != "rs")
    {
        return Ok(None);
    }
    std::fs::read_to_string(ctx.root.join(path))
        .map(Some)
        .map_err(|e| format!("outpost indexed {path}, which chock cannot read: {e}"))
}

/// The shipped findings an entry point reaches, itself included, through the names each reached
/// body writes in its crate; the graph walks from no export. Errors stop the gate.
fn rooted<'a>(
    found: &'a [Unreached],
    entry_point: Judge<'_>,
    named_by: Reader<'_>,
) -> Result<BTreeSet<Site<'a>>, String> {
    let shipped: Vec<Site<'a>> = found
        .iter()
        .map(|one| (one.path.as_str(), one.name.as_str()))
        .collect();
    let mut reached = BTreeSet::new();
    let mut callers = Vec::new();
    for &(path, name) in &shipped {
        if entry_point(path, name)? {
            reached.insert((path, name));
            callers.push((path, name));
        }
    }
    while let Some((from, caller)) = callers.pop() {
        let names = named_by(from, caller)?;
        for &(path, name) in &shipped {
            let called = crate_of(path) == crate_of(from) && names.contains(name);
            if called && reached.insert((path, name)) {
                callers.push((path, name));
            }
        }
    }
    Ok(reached)
}

/// The directory of the crate that holds `path`: what precedes its `src`, or the file itself when
/// no `src` holds it, so a name reaches no further than one crate.
fn crate_of(path: &str) -> &str {
    if path.starts_with("src/") {
        return "";
    }
    path.split_once("/src/").map_or(path, |(dir, _)| dir)
}

/// Shipped findings no root reaches, keyed by file and name at their largest size. `rooted` is
/// injected for tests, and its error stops the gate.
fn keyed(
    found: &[Unreached],
    entry_point: &dyn Fn(&str, &str) -> Result<bool, String>,
) -> Result<Series, String> {
    let mut series = Series::new();
    for one in found {
        if entry_point(&one.path, &one.name)? {
            continue;
        }
        let key = format!("{}#{}", one.path, one.name);
        let worst = series.get(&key).unwrap_or(0).max(one.lines);
        series.set(&key, worst);
    }
    Ok(series)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::baseline::Keep;
    use crate::testdir::Held;

    #[test]
    fn a_left_out_lens_is_left_out_in_the_key_shape_of_its_own_gate() {
        let left_out = "hazard_long_comment_block";
        let in_file = format!("src/a.rs#{left_out}");
        assert!(leaves_out(HAZARDS.name, &in_file));
        assert!(leaves_out(LENSES.name, left_out));
        assert!(!leaves_out(LENSES.name, &in_file));
        assert!(!leaves_out(HAZARDS.name, "src/a.rs#hazard_flag_never_read"));
        assert!(!leaves_out(LENSES.name, "hazard_flag_never_read"));
    }

    #[expect(
        clippy::unnecessary_wraps,
        reason = "it fits the check that `keyed` takes"
    )]
    fn never(_path: &str, _name: &str) -> Result<bool, String> {
        Ok(false)
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_function_the_graph_and_the_tree_both_say_nothing_reaches_is_reported() {
        let dir = Held::tree(
            "intel-unreferenced",
            &[
                ("Cargo.toml", "[package]\nname = \"p\"\n"),
                ("src/lib.rs", "fn helper() {}\n"),
            ],
        );
        let json = r#"{"files_indexed":1,"lines_unknown_callers":0,"found":[
            {"path":"src/lib.rs","name":"helper","lines":21,"origin":"production"}]}"#;
        let series = read_unreferenced(&said(json), &dir).unwrap();
        assert_eq!(series.get("src/lib.rs#helper"), Some(21));
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_function_the_tree_names_again_is_reported_when_the_graph_knows_all_its_callers() {
        let dir = Held::tree(
            "intel-named-again",
            &[
                ("Cargo.toml", "[package]\nname = \"p\"\n"),
                (
                    "src/lib.rs",
                    "fn helper() {}\nconst WHY: &str = \"helper\";\n#[test]\nfn t() { helper(); }\n",
                ),
            ],
        );
        let json = r#"{"files_indexed":1,"lines_unknown_callers":0,"found":[
            {"path":"src/lib.rs","name":"helper","lines":21,"origin":"production",
             "callers":"tests_only"}]}"#;
        let series = read_unreferenced(&said(json), &dir).unwrap();
        assert_eq!(series.get("src/lib.rs#helper"), Some(21));
    }

    #[test]
    fn an_outpost_that_does_not_set_apart_unknown_callers_is_refused() {
        let json = r#"{"files_indexed":1,"found":[
            {"path":"src/lib.rs","name":"helper","lines":21,"origin":"production"}]}"#;
        let err = read_unreferenced(&said(json), &nowhere_ctx()).unwrap_err();
        assert!(err.ends_with("; update outpost"), "{err}");
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_method_reached_through_a_trait_is_not_reported() {
        let dir = Held::tree(
            "intel-trait-method",
            &[
                ("Cargo.toml", "[package]\nname = \"p\"\n"),
                (
                    "src/lib.rs",
                    "struct S;\ntrait T { fn go(&self); }\nimpl T for S { fn go(&self) {} }\n",
                ),
            ],
        );
        let json = r#"{"files_indexed":1,"lines_unknown_callers":0,"found":[
            {"path":"src/lib.rs","name":"go","lines":4,"origin":"production"}]}"#;
        assert_eq!(read_unreferenced(&said(json), &dir).unwrap(), Series::new());
    }

    /// The shape of corbin's JNI bridge: the graph walks from no export, so it finds the export and
    /// every helper only the export calls.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn what_an_exported_symbol_alone_calls_is_reached_through_it() {
        let src = "#[unsafe(no_mangle)]\npub unsafe extern \"system\" fn Java_a_B_c() { read(); }\n\
                   fn read() -> u8 { mount_of() }\nfn mount_of() -> u8 { 0 }\nfn lonely() {}\n";
        let dir = Held::tree(
            "intel-export-reaches",
            &[
                ("Cargo.toml", "[package]\nname = \"p\"\n"),
                ("src/lib.rs", src),
            ],
        );
        let json = r#"{"files_indexed":1,"lines_unknown_callers":0,"found":[
            {"path":"src/lib.rs","name":"Java_a_B_c","lines":3,"origin":"production"},
            {"path":"src/lib.rs","name":"read","lines":3,"origin":"production"},
            {"path":"src/lib.rs","name":"mount_of","lines":3,"origin":"production"},
            {"path":"src/lib.rs","name":"lonely","lines":3,"origin":"production"}]}"#;
        let mut lonely = Series::new();
        lonely.set("src/lib.rs#lonely", 3);
        assert_eq!(read_unreferenced(&said(json), &dir).unwrap(), lonely);
    }

    #[expect(
        clippy::unnecessary_wraps,
        reason = "it fits the check that `rooted` takes"
    )]
    fn exported(_path: &str, name: &str) -> Result<bool, String> {
        Ok(name == "exported")
    }

    #[expect(
        clippy::unnecessary_wraps,
        reason = "it fits the check that `rooted` takes"
    )]
    fn names_helper(_path: &str, _name: &str) -> Result<BTreeSet<String>, String> {
        Ok(BTreeSet::from(["helper".to_string()]))
    }

    /// A name reaches no further than its crate: another crate's function of that name stays found.
    #[test]
    fn an_export_reaches_a_name_in_its_own_crate_only() {
        let found = [
            unreached("crates/a/src/ffi.rs", "exported", 9, SHIPPED),
            unreached("crates/a/src/lib.rs", "helper", 4, SHIPPED),
            unreached("crates/b/src/lib.rs", "helper", 4, SHIPPED),
        ];
        let reached = rooted(&found, &exported, &names_helper).unwrap();
        let expected = BTreeSet::from([
            ("crates/a/src/ffi.rs", "exported"),
            ("crates/a/src/lib.rs", "helper"),
        ]);
        assert_eq!(reached, expected);
        assert_eq!(crate_of("src/lib.rs"), "");
        assert_eq!(crate_of("build.rs"), "build.rs");
        assert_eq!(crate_of("crates/a/src/x/src/y.rs"), "crates/a");
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn an_entity_in_a_language_this_scan_cannot_read_is_left_alone() {
        let dir = Held::tree(
            "intel-other-language",
            &[
                ("Cargo.toml", "[package]\nname = \"p\"\n"),
                ("src/lib.rs", "fn helper() {}\n"),
            ],
        );
        let json = r#"{"files_indexed":2,"lines_unknown_callers":0,"found":[
            {"path":"py/app.py","name":"read","lines":12,"origin":"production"}]}"#;
        assert_eq!(read_unreferenced(&said(json), &dir).unwrap(), Series::new());
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_file_outpost_named_and_the_tree_does_not_hold_stops_the_gate() {
        let dir = Held::tree(
            "intel-absent-file",
            &[
                ("Cargo.toml", "[package]\nname = \"p\"\n"),
                ("src/lib.rs", "fn helper() {}\n"),
            ],
        );
        let json = r#"{"files_indexed":2,"lines_unknown_callers":0,"found":[
            {"path":"src/gone.rs","name":"helper","lines":3,"origin":"production"}]}"#;
        let err = read_unreferenced(&said(json), &dir).unwrap_err();
        assert!(err.starts_with("outpost indexed src/gone.rs"), "{err}");
    }

    fn unreached(path: &str, name: &str, lines: u64, origin: &str) -> Unreached {
        Unreached {
            path: path.to_string(),
            name: name.to_string(),
            start_line: 1,
            lines,
            origin: origin.to_string(),
        }
    }

    /// The contract: code Outpost cannot place is reported unless chock knows it as test code.
    #[test]
    fn what_outpost_cannot_place_is_reported_unless_it_is_test_code() {
        let held = |origin: &str, line: usize| {
            let mut one = unreached("src/win.rs", "helper", 9, origin);
            one.start_line = line;
            one.ships(&|file, line| file == "src/win.rs" && line > 50)
        };
        assert_eq!([held(SHIPPED, 1), held(SHIPPED, 60)], [true, true]);
        assert_eq!([held(UNKNOWN, 1), held(UNKNOWN, 60)], [true, false]);
        assert_eq!([held("test", 1), held("", 1)], [false, false]);
    }

    /// What a real tree read on a machine where `cargo metadata` failed: one file of 106, and a pass.
    #[test]
    fn rust_outpost_could_not_read_stops_the_gate() {
        let json = r#"{"files_indexed":1,"lines_unknown_callers":0,"found":[],"unknown":[
            {"language":null,"why":"no analyzer reads this language","files":3},
            {"language":"rust","why":"`cargo metadata --locked` failed","files":105}]}"#;
        assert_eq!(
            read_unreferenced(&said(json), &nowhere_ctx()).unwrap_err(),
            "outpost could not read 105 Rust file(s): `cargo metadata --locked` failed"
        );
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn code_outpost_calls_test_code_is_no_row_and_code_it_cannot_place_is() {
        let dir = Held::tree(
            "intel-origins",
            &[
                ("Cargo.toml", "[package]\nname = \"p\"\n"),
                ("src/lib.rs", "fn one() {}\nfn two() {}\nfn three() {}\n"),
            ],
        );
        let json = r#"{"files_indexed":1,"lines_unknown_callers":0,"found":[
            {"path":"src/lib.rs","name":"one","lines":1,"origin":"test"},
            {"path":"src/lib.rs","name":"two","lines":1,"origin":"unknown"},
            {"path":"src/lib.rs","name":"three","lines":1,"origin":"production"}],"unknown":[
            {"language":"rust","why":"the index holds no such file","files":1}]}"#;
        let mut held = Series::new();
        held.set("src/lib.rs#two", 1);
        held.set("src/lib.rs#three", 1);
        assert_eq!(read_unreferenced(&said(json), &dir).unwrap(), held);
    }

    #[test]
    fn a_shipped_entity_is_reported_at_its_size() {
        let found = [unreached("src/a.rs", "helper", 9, SHIPPED)];
        let series = keyed(&found, &never).unwrap();
        assert_eq!(series.get("src/a.rs#helper"), Some(9));
    }

    fn nowhere() -> &'static std::path::Path {
        std::path::Path::new("/nonexistent")
    }

    /// A context over a missing tree, for cases that refuse before reading one.
    fn nowhere_ctx() -> Ctx {
        Ctx::at(nowhere())
    }

    fn checked_from(json: &str) -> super::super::Check {
        super::super::checked(&said(json)).unwrap()
    }

    #[test]
    fn a_region_outpost_read_around_is_no_part_of_the_hazard_count() {
        let check = checked_from(
            r#"{"contract": 1, "measures": [
              {"measure": "hazard_interpolated_command", "verdict": "passed",
               "findings": [{"file": "crates/a/src/x.rs", "item": "f"}]}],
              "read_around": ["crates/a/src/y.rs:412", "crates/b/src/z.rs:9"]}"#,
        );
        let mut only = Series::new();
        only.set("crates/a/src/x.rs#hazard_interpolated_command", 1);
        assert_eq!(read_hazards(&check).unwrap(), only);
    }

    #[test]
    fn a_region_outpost_read_around_is_reported_as_an_advisory_that_passes() {
        let check = checked_from(
            r#"{"contract": 1, "measures": [],
              "read_around": ["crates/a/src/y.rs:412", "crates/b/src/z.rs"]}"#,
        );
        let outcome = gaps(&check);
        assert!(outcome.passed);
        assert_eq!(
            Finding::rendered(&outcome.findings),
            [
                // The line is split off so an editor opens where the region begins.
                "crates/a/src/y.rs:412: outpost read around this line, so no lens judged it",
                "crates/b/src/z.rs: outpost read around this line, so no lens judged it"
            ]
        );
    }

    #[test]
    fn a_tree_with_no_unread_region_reports_nothing() {
        let check = checked_from(r#"{"contract": 1, "measures": []}"#);
        let outcome = gaps(&check);
        assert!(outcome.passed);
        assert_eq!(outcome.findings, Vec::new());
    }

    #[test]
    fn a_lens_that_could_not_run_refuses_rather_than_counting_zero() {
        let check = checked_from(
            r#"{"contract": 1, "measures": [
              {"measure": "hazard_interpolated_command", "verdict": "cannot_run",
               "cannot_run_reason": "the grammar could not open the tree", "findings": []}]}"#,
        );
        assert_eq!(
            read_hazards(&check).unwrap_err(),
            "outpost could not measure `hazard_interpolated_command`: the grammar could not open \
             the tree"
        );
        assert!(read_lenses(&check).is_err());
    }

    #[test]
    fn the_roster_carries_a_row_for_every_lens_including_the_quiet_ones() {
        let check = checked_from(
            r#"{"contract": 1, "measures": [
              {"measure": "hazard_half_an_inverse", "verdict": "passed", "findings": []},
              {"measure": "hazard_flag_never_read", "verdict": "passed",
               "findings": [{"file": "a.rs"}, {"file": "b.rs"}]},
              {"measure": "duplicate_groups", "verdict": "passed", "findings": [{"file": "c.rs"}]}]}"#,
        );
        let series = read_lenses(&check).unwrap();
        assert_eq!(series.get("hazard_half_an_inverse"), Some(0));
        assert_eq!(series.get("hazard_flag_never_read"), Some(2));
        // A measure that is not a hazard lens belongs to another gate, not this roster.
        assert_eq!(series.get("duplicate_groups"), None);
    }

    #[test]
    fn a_note_is_advice_and_no_part_of_a_lens_count() {
        let check = checked_from(
            r#"{"contract": 1, "measures": [
              {"measure": "hazard_expensive_call_in_loop", "verdict": "passed", "findings": [
                {"file": "src/a.rs", "severity": "warn"},
                {"file": "src/a.rs", "severity": "note"},
                {"file": "src/b.rs"}]}]}"#,
        );
        let series = read_lenses(&check).unwrap();
        assert_eq!(series.get("hazard_expensive_call_in_loop"), Some(2));
    }

    /// The `note` beside the warning is neither counted nor named.
    #[test]
    fn a_lens_past_its_record_names_where_its_findings_sit() {
        let ctx = Ctx::for_root(
            std::path::PathBuf::from("/nowhere"),
            crate::run::baseline::Baseline::default(),
        );
        let check = checked_from(
            r#"{"contract": 1, "measures": [
              {"measure": "hazard_expensive_call_in_loop", "verdict": "passed", "findings": [
                {"file": "src/a.rs", "line": 4, "message": "sync_all per item", "severity": "warn"},
                {"file": "src/a.rs", "line": 9, "severity": "note"}]}]}"#,
        );
        assert!(ctx.checked.set(Ok(check)).is_ok());
        let measured = lenses(&ctx).unwrap();
        assert_eq!(
            measured.series.get("hazard_expensive_call_in_loop"),
            Some(1)
        );
        let told: Vec<String> = Finding::rendered(&measured.findings);
        assert_eq!(
            told,
            ["src/a.rs:4: hazard_expensive_call_in_loop: sync_all per item"]
        );
    }

    #[test]
    fn a_response_with_no_lens_in_it_is_a_gate_that_could_not_run() {
        let check = checked_from(r#"{"contract": 1, "measures": []}"#);
        assert_eq!(
            read_lenses(&check).unwrap_err(),
            "outpost read no files, so no lens ran"
        );
    }

    fn said(stdout: &str) -> exec::Output {
        exec::Output::of(Some(0), stdout, "")
    }

    fn refused() -> exec::Output {
        exec::Output::of(Some(1), "", "not a repository")
    }

    #[test]
    fn a_hazard_is_counted_against_the_file_that_holds_it() {
        let check = checked_from(
            r#"{"contract": 1, "measures": [
              {"measure": "hazard_half_an_inverse", "verdict": "passed", "findings": [
                {"file": "src/a.rs", "item": "f"}, {"file": "src/b.rs", "item": "g"}]}]}"#,
        );
        let found = read_hazards(&check).unwrap();
        assert_eq!(found.get("src/a.rs#hazard_half_an_inverse"), Some(1));
        assert_eq!(found.get("src/b.rs#hazard_half_an_inverse"), Some(1));
    }

    #[test]
    fn an_advisory_hazard_is_not_debt_and_one_without_a_severity_still_is() {
        let check = checked_from(
            r#"{"contract": 1, "measures": [
              {"measure": "hazard_shell_splice", "verdict": "passed", "findings": [
                {"file": "tests/a.rs", "item": "f", "severity": "note"},
                {"file": "src/a.rs", "item": "g", "severity": "deny"},
                {"file": "src/a.rs", "item": "h", "severity": "warn"},
                {"file": "src/b.rs", "item": "k"}]}]}"#,
        );
        let series = read_hazards(&check).unwrap();
        assert_eq!(series.get("tests/a.rs#hazard_shell_splice"), None);
        assert_eq!(series.get("src/a.rs#hazard_shell_splice"), Some(2));
        assert_eq!(series.get("src/b.rs#hazard_shell_splice"), Some(1));
    }

    #[test]
    fn two_hazards_of_one_lens_in_one_file_are_counted_twice() {
        let check = checked_from(
            r#"{"contract": 1, "measures": [
              {"measure": "hazard_flag_never_read", "verdict": "passed", "findings": [
                {"file": "src/a.rs", "item": "f"}, {"file": "src/a.rs", "item": "g"}]}]}"#,
        );
        assert_eq!(
            read_hazards(&check)
                .unwrap()
                .get("src/a.rs#hazard_flag_never_read"),
            Some(2)
        );
    }

    /// `slop` owns comment length, so a long-comment-block finding counts in neither `hazards` nor
    /// `lenses`, and every other lens counts as before. Mutant: drop the exclusion in `counted`.
    #[test]
    fn a_long_comment_block_counts_in_neither_gate_since_slop_owns_comment_length() {
        let check = checked_from(
            r#"{"contract": 1, "measures": [
              {"measure": "hazard_long_comment_block", "verdict": "passed",
               "findings": [{"file": "src/a.rs", "item": "f"}]},
              {"measure": "hazard_flag_never_read", "verdict": "passed",
               "findings": [{"file": "src/a.rs", "item": "g"}]}]}"#,
        );
        let mut hazards = Series::new();
        hazards.set("src/a.rs#hazard_flag_never_read", 1);
        assert_eq!(read_hazards(&check).unwrap(), hazards);
        let mut lenses = Series::new();
        lenses.set("hazard_flag_never_read", 1);
        assert_eq!(read_lenses(&check).unwrap(), lenses);
    }

    /// The report on a record of `rows`, and what `chock baseline` and `--lower` then write, for a
    /// response that runs the left-out lens. It stands in for outpost, so no tool is looked for.
    fn ruled_on(gate: Gate, rows: &[(&str, u64)]) -> (crate::run::report::GateReport, [Series; 2]) {
        let gate = Gate {
            reads: None,
            ..gate
        };
        let mut held = crate::run::baseline::Baseline::empty("0.1.0");
        held.set(
            gate.name,
            Series(rows.iter().map(|(k, n)| ((*k).to_string(), *n)).collect()),
        );
        let ctx = Ctx::for_root(std::path::PathBuf::from("/nowhere"), held.clone());
        let check = checked_from(
            r#"{"contract": 1, "measures": [
              {"measure": "hazard_long_comment_block", "verdict": "passed",
               "findings": [{"file": "src/a.rs", "item": "f"}]},
              {"measure": "hazard_flag_never_read", "verdict": "passed",
               "findings": [{"file": "src/a.rs", "item": "g"}]}]}"#,
        );
        assert!(ctx.checked.set(Ok(check)).is_ok());
        let report = crate::run::run_one(&gate, &ctx);
        let written = [Keep::Record, Keep::Lower].map(|keep| {
            let mut record = held.clone();
            let now = crate::run::measured(&gate, &ctx).unwrap().series;
            record.keep(gate.name, "hazard(s)", now, keep);
            record.gate(gate.name)
        });
        (report, written)
    }

    /// An older chock wrote a row for the lens left out now. No upgrade may ask for a new record,
    /// so a run ignores that row at any count and the next record drops it.
    #[test]
    fn a_record_row_for_a_lens_left_out_is_ignored_and_the_next_record_drops_it() {
        let kept = Series([("hazard_flag_never_read".to_string(), 1)].into());
        for count in [0, 4] {
            let rows = [
                ("hazard_flag_never_read", 1),
                ("hazard_long_comment_block", count),
            ];
            let (report, written) = ruled_on(LENSES, &rows);
            let why = report.cannot_run_reason.clone();
            assert_eq!(report.verdict, crate::run::report::Verdict::Pass, "{why:?}");
            assert_eq!(Finding::rendered(&report.findings), Vec::<String>::new());
            assert_eq!(written, [kept.clone(), kept.clone()]);
        }
        let rows = [
            ("src/a.rs#hazard_flag_never_read", 1),
            ("src/b.rs#hazard_long_comment_block", 2),
        ];
        let (report, written) = ruled_on(HAZARDS, &rows);
        assert_eq!(report.verdict, crate::run::report::Verdict::Pass);
        assert_eq!(report.baseline, Some(1));
        let kept = Series([("src/a.rs#hazard_flag_never_read".to_string(), 1)].into());
        assert_eq!(written, [kept.clone(), kept]);
    }

    /// Only a lens the gate leaves out is ignored: any other row gone is a check that stopped.
    #[test]
    fn a_record_row_for_any_other_lens_gone_still_stopped_measuring() {
        let rows = [("hazard_flag_never_read", 1), ("hazard_retired", 0)];
        let (report, _) = ruled_on(LENSES, &rows);
        assert_eq!(report.verdict, crate::run::report::Verdict::Tripped);
        assert_eq!(
            Finding::rendered(&report.findings),
            ["hazard_retired: not measured this run; the baseline records 0 hazard(s)"]
        );
        assert!(!leaves_out(HAZARDS.name, "hazard_long_comment_block"));
        assert!(!leaves_out("measures", "hazard_long_comment_block"));
    }

    #[test]
    fn a_lens_that_found_nothing_contributes_no_key_to_the_hazards() {
        let check = checked_from(
            r#"{"contract": 1, "measures": [
              {"measure": "hazard_half_an_inverse", "verdict": "passed", "findings": []}]}"#,
        );
        assert_eq!(read_hazards(&check).unwrap(), Series::new());
    }

    #[test]
    fn shipped_code_only_tests_reach_is_carried_with_its_size() {
        let found = keyed(&[unreached("src/a.rs", "helper", 21, SHIPPED)], &never).unwrap();
        assert_eq!(found.get("src/a.rs#helper"), Some(21));
    }

    /// The entry point comes before the shipped entity.
    #[test]
    fn an_entry_point_is_stepped_over_rather_than_ending_the_read() {
        let found = [
            unreached("src/a.rs", "proof", 15, SHIPPED),
            unreached("src/b.rs", "shipped", 7, SHIPPED),
        ];
        let series = keyed(&found, &|_, name| Ok(name == "proof")).unwrap();
        assert_eq!(series.get("src/b.rs#shipped"), Some(7));
        assert_eq!(series.get("src/a.rs#proof"), None);
    }

    #[test]
    fn two_entities_sharing_a_name_are_held_at_the_larger_of_them() {
        let found = keyed(
            &[
                unreached("src/a.rs", "parse", 4, SHIPPED),
                unreached("src/a.rs", "parse", 12, SHIPPED),
            ],
            &never,
        )
        .unwrap();
        assert_eq!(found.get("src/a.rs#parse"), Some(12));
    }

    #[test]
    fn an_entity_in_a_language_chock_cannot_corroborate_is_not_reported() {
        let found = [unreached(
            "outpost-python/python/outpost/data_frame.py",
            "read",
            12,
            SHIPPED,
        )];
        let series = keyed(&found, &|path, _| {
            Ok(std::path::Path::new(path)
                .extension()
                .is_none_or(|ext| ext != "rs"))
        })
        .unwrap();
        assert_eq!(series, Series::new());
    }

    #[test]
    fn a_probe_that_could_not_answer_stops_the_gate() {
        let found = [unreached("src/a.rs", "helper", 21, SHIPPED)];
        let err = keyed(&found, &|path, _| Err(format!("cannot read {path}"))).unwrap_err();
        assert_eq!(err, "cannot read src/a.rs");
    }

    #[test]
    fn an_index_that_read_nothing_is_not_a_tree_everything_is_reached_in() {
        let err = read_unreferenced(&said(r#"{"files_indexed":0,"found":[]}"#), &nowhere_ctx())
            .unwrap_err();
        assert_eq!(err, "outpost read no files, so no reference ran");
    }

    /// Outpost resolves references, not attributes, so it reports a kani harness or a test as
    /// unreached.
    #[test]
    fn an_entry_point_is_not_code_nothing_reaches() {
        let found = [unreached("src/version.rs", "a_proof", 15, SHIPPED)];
        assert_eq!(keyed(&found, &|_, _| Ok(true)).unwrap(), Series::new());
        assert_eq!(
            keyed(&found, &|_, _| Ok(false))
                .unwrap()
                .get("src/version.rs#a_proof"),
            Some(15)
        );
    }

    #[test]
    fn a_tree_outpost_refused_stops_either_gate() {
        assert!(super::super::checked(&refused()).is_err());
        assert!(read_unreferenced(&refused(), &nowhere_ctx()).is_err());
    }

    #[test]
    fn a_contract_this_chock_does_not_read_is_refused() {
        let ahead = said(r#"{"contract": 2, "measures": []}"#);
        assert_eq!(
            super::super::checked(&ahead).unwrap_err(),
            "outpost speaks contract 2 and this chock reads 1; upgrade chock"
        );
    }

    #[test]
    fn output_in_a_shape_chock_does_not_know_stops_either_gate() {
        let unreadable = said("not json");
        for (err, what) in [
            (super::super::checked(&unreadable).unwrap_err(), "check"),
            (
                read_unreferenced(&unreadable, &nowhere_ctx()).unwrap_err(),
                "measure",
            ),
        ] {
            assert!(
                err.starts_with(&format!("outpost printed a {what} chock cannot read")),
                "{err}"
            );
        }
    }
}
