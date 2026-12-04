//! Reading Outpost's JSON output: whether the command ran, and whether chock knows the shape.

pub mod boundaries;
pub mod duplicates;
pub mod intel;
pub mod measures;
pub mod padding;
pub mod scan;
pub mod wrappers;

use serde::de::DeserializeOwned;

use crate::exec;

/// Parse Outpost's JSON; a failed command or an unknown shape is an error, never an empty answer.
/// Outpost exits non-zero on findings, so only output that does not parse asks how it exited.
/// # Errors
/// A failed command, a partial output, or a shape chock does not know.
pub fn read<T: DeserializeOwned>(out: &exec::Output, what: &str) -> Result<T, String> {
    if out.truncated {
        return Err(format!(
            "outpost printed more than chock keeps, so its {what} would be partial"
        ));
    }
    serde_json::from_str(&out.stdout).map_err(|e| {
        if out.success() {
            format!("outpost printed a {what} chock cannot read: {e}")
        } else {
            format!(
                "outpost could not {what} this tree: {}",
                out.why_it_failed()
            )
        }
    })
}

/// Run `outpost` in the root. Every gate goes through here, so a missing binary reads the same.
/// # Errors
/// An `outpost` that cannot start, such as one not on PATH.
pub fn spawn(root: &std::path::Path, args: &[&str]) -> Result<exec::Output, String> {
    exec::run("outpost", args, root).map_err(|e| format!("{e} — this gate needs `outpost` on PATH"))
}

/// The output contract this chock reads; a newer one is refused, since a field may change meaning.
pub const CONTRACT: u32 = 1;

/// One `outpost check --json` shared by every gate in a run, so the tree is read once.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct Check {
    /// The output contract Outpost wrote, checked against `CONTRACT`.
    pub contract: u32,
    /// Each measure Outpost took of the tree.
    #[serde(default)]
    pub measures: Vec<Measure>,
    /// Regions Outpost's grammar could not model, each as `path:line` or a bare path.
    #[serde(default)]
    pub read_around: Vec<String>,
    /// The bar a `relative` measure was judged against; `None` from an outpost too old to say.
    pub bar: Option<Bar>,
}

/// The density padding findings are measured against: a pinned value, or the tree's own median.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct Bar {
    /// The median density of the tree's entities.
    pub tree_median: f64,
    /// How many entities the median was taken over.
    pub population: u64,
    /// Whether the bar is pinned, so it does not move with the tree.
    pub pinned: bool,
}

/// One measure in a check: its verdict and what it found.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct Measure {
    /// The measure's name, such as `padding`.
    pub measure: String,
    /// Outpost's verdict; `cannot_run` means the measure did not run.
    pub verdict: String,
    /// Why the measure could not run, when Outpost says.
    pub cannot_run_reason: Option<String>,
    /// Outpost's own total, which a census reads because a measure at zero has no findings.
    pub measured: Option<u64>,
    /// Each place the measure flags.
    #[serde(default)]
    pub findings: Vec<Finding>,
    /// Whether this was judged against a tree-wide statistic, so a verdict can move with unrelated
    /// edits unless that statistic is pinned.
    #[serde(default)]
    pub relative: bool,
    /// Set on a grouping measure reported although the tree's modularity is under Outpost's floor.
    #[serde(default)]
    pub below_modularity_floor: bool,
    /// The tree's modularity, carried beside such a measure.
    pub modularity: Option<f64>,
}

/// One place a measure flags.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct Finding {
    /// The file, from the root.
    pub file: String,
    /// The item in the file, such as a function, when the measure names one.
    pub item: Option<String>,
    /// The size this finding counts, such as excess lines; `None` for a measure of occurrences.
    pub measured: Option<u64>,
    /// A hazard's `note`, `warn` or `deny`. When absent, the finding counts as debt.
    pub severity: Option<String>,
    /// The line of the place, counted from 1.
    pub line: Option<u32>,
    /// What Outpost says about the place.
    pub message: Option<String>,
}

impl Finding {
    /// A `note` is advice, such as a loop in a test fixture; only `warn` and `deny` are debt.
    #[must_use]
    pub fn advisory(&self) -> bool {
        self.severity.as_deref() == Some("note")
    }

    /// The key a series holds this finding under: its file and item, so it survives edits above.
    #[must_use]
    pub fn key(&self) -> String {
        match &self.item {
            Some(item) => format!("{}#{item}", self.file),
            None => self.file.clone(),
        }
    }

    /// Whether only tests build the place this finding is at, as `tested` knows the tree.
    #[must_use]
    pub fn in_tests(&self, tested: Tested<'_>) -> bool {
        let line = self
            .line
            .map_or(0, |line| usize::try_from(line).unwrap_or(usize::MAX));
        tested(&self.file, line)
    }

    /// This finding as chock reports one under `measure`, with Outpost's file, line and message.
    #[must_use]
    pub fn site(&self, measure: &str) -> crate::run::report::Finding {
        let said = self.message.as_deref().unwrap_or("outpost gave no detail");
        let at = crate::run::report::Finding::at(&self.file, said).item(measure);
        self.line
            .into_iter()
            .fold(at, crate::run::report::Finding::line)
    }
}

/// Findings as a ratchet series, keyed by file and item so a key survives edits above it. Each
/// value is the largest `measured` at that key, or one.
#[must_use]
pub fn series(findings: &[&Finding]) -> crate::run::baseline::Series {
    let mut series = crate::run::baseline::Series::new();
    for found in findings {
        let key = found.key();
        let worst = series
            .get(&key)
            .unwrap_or(0)
            .max(found.measured.unwrap_or(1));
        series.set(&key, worst);
    }
    series
}

/// The side of a measure that holds what Outpost cannot place in shipped code or in test code, such
/// as a module this machine does not build, or a language it has no analyzer for.
pub const UNKNOWN: &str = "unknown";

/// The files an Outpost answer lists under `unknown`: those it could not read.
#[derive(Default, serde::Deserialize)]
struct Unanswered {
    #[serde(default)]
    unknown: Vec<Unread>,
}

/// Files the reference graph has no answer for, and why.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct Unread {
    #[serde(default)]
    language: Option<String>,
    #[serde(default)]
    why: String,
    #[serde(default)]
    files: u64,
}

/// What Outpost says of a file this machine does not build, such as a module for another system.
const NOT_BUILT: &str = "the index holds no such file";

/// How Outpost ends the reason for files that a nested workspace's index reads instead.
const ANSWERED_ELSEWHERE: &str = "answers its files";

/// Whether the graph answers for the Rust this machine builds.
/// # Errors
/// Outpost read none of some Rust files for a reason of its own, so a zero would say nothing.
pub fn answered(unread: &[Unread]) -> Result<(), String> {
    let elsewhere = |why: &str| why == NOT_BUILT || why.ends_with(ANSWERED_ELSEWHERE);
    let stops =
        |unread: &&Unread| unread.language.as_deref() == Some("rust") && !elsewhere(&unread.why);
    unread.iter().find(stops).map_or(Ok(()), |unread| {
        let (files, why) = (unread.files, &unread.why);
        Err(format!(
            "outpost could not read {files} Rust file(s): {why}"
        ))
    })
}

/// Whether only tests build a line of a file: the file and its 1-based line, or 0 for the file.
pub type Tested<'a> = &'a dyn Fn(&str, usize) -> bool;

impl Check {
    /// Every measure whose name `wanted` accepts; the caller decides whether none is an error.
    pub fn measures(&self, wanted: &dyn Fn(&str) -> bool) -> Vec<&Measure> {
        self.measures
            .iter()
            .filter(|held| wanted(&held.measure))
            .collect()
    }

    /// The named measure, or an error if Outpost no longer reports it or it could not run.
    /// # Errors
    /// A measure that Outpost no longer reports or that could not run.
    pub fn measure(&self, name: &str) -> Result<&Measure, String> {
        self.measures
            .iter()
            .find(|held| held.measure == name)
            .ok_or_else(|| format!("outpost no longer reports `{name}`, so nothing measured it"))?
            .ran()
    }

    /// What measure `name` finds in code that ships: all of its production side, and each finding
    /// of the other `sides` that `ships` does not show to be test code.
    /// # Errors
    /// A side that Outpost does not report or that could not run, so code it cannot place never
    /// reads as clean.
    pub fn shipped(
        &self,
        name: &str,
        sides: &[&str],
        ships: &dyn Fn(&Finding) -> bool,
    ) -> Result<Vec<&Finding>, String> {
        let side = |side: &str| self.measure(&format!("{name}_{side}"));
        let mut found: Vec<&Finding> = side("production")?.findings.iter().collect();
        for other in sides {
            found.extend(side(other)?.findings.iter().filter(|found| ships(found)));
        }
        Ok(found)
    }

    /// `now` with `notes`, then the non-advisory sites of each measure whose count rose past its
    /// record `was`, so a rise names where to look.
    #[must_use]
    pub fn with_sites(
        &self,
        now: crate::run::baseline::Series,
        was: &crate::run::baseline::Series,
        mut notes: Vec<crate::run::report::Finding>,
    ) -> crate::run::Measurement {
        let rose = now
            .0
            .iter()
            .filter(|(name, count)| **count > was.get(name).unwrap_or(0));
        notes.extend(
            rose.filter_map(|(name, _)| self.measure(name).ok())
                .flat_map(|held| {
                    let sites = held.findings.iter().filter(|found| !found.advisory());
                    sites.map(|found| found.site(&held.measure))
                }),
        );
        crate::run::Measurement::of(now, notes)
    }
}

impl Measure {
    /// This measure, or an error carrying Outpost's reason if it could not run.
    /// # Errors
    /// A measure with the `cannot_run` verdict.
    pub fn ran(&self) -> Result<&Self, String> {
        match self.verdict.as_str() {
            "cannot_run" => Err(format!(
                "outpost could not measure `{}`: {}",
                self.measure,
                self.cannot_run_reason
                    .as_deref()
                    .unwrap_or("no reason given")
            )),
            _ => Ok(self),
        }
    }
}

/// The run's one `outpost check --json`, started by whichever gate asks first and held on `Ctx`.
/// # Errors
/// An `outpost check` that cannot run or that chock cannot read.
pub fn once(ctx: &crate::run::Ctx) -> Result<&Check, String> {
    ctx.checked
        .get_or_init(|| {
            // Outpost reports the grouping rows `boundaries` reads even below modularity 0.3.
            checked(&spawn(&ctx.root, &["check", "--json"])?)
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// What `read` makes of the run's check, given which lines only tests build.
/// # Errors
/// A check that cannot run, a tree that cannot be walked, or what `read` refuses.
pub fn judged<T>(
    ctx: &crate::run::Ctx,
    read: impl FnOnce(&Check, Tested<'_>) -> Result<T, String>,
) -> Result<T, String> {
    let code = crate::gates::metrics::prodlines::TestCode::of(ctx)?;
    read(once(ctx)?, &|file, line| code.holds(file, line))
}

/// Read one `outpost check --json`, refusing a contract this chock does not know.
/// # Errors
/// Output that does not parse, or a contract newer than `CONTRACT`.
pub fn checked(out: &exec::Output) -> Result<Check, String> {
    let read: Check = read(out, "check")?;
    if read.contract > CONTRACT {
        return Err(format!(
            "outpost speaks contract {} and this chock reads {CONTRACT}; upgrade chock",
            read.contract
        ));
    }
    Ok(read)
}

/// The check Outpost printed as `json`, for a test.
#[cfg(test)]
pub(crate) fn checked_from(json: &str) -> Check {
    checked(&exec::Output::of(Some(0), json, "")).unwrap()
}

/// The check Outpost printed with `rows` as its measures, for a test.
#[cfg(test)]
pub(crate) fn checked_with(rows: &str) -> Check {
    checked_from(&format!(r#"{{"contract": 1, "measures": [{rows}]}}"#))
}

/// A tree where no line is test code, for a test.
#[cfg(test)]
pub(crate) fn untested(_: &str, _: usize) -> bool {
    false
}

/// The error a gate gives when Outpost read no files, which is not the same as a clean tree.
pub fn nothing_read(what: &str) -> String {
    format!("outpost read no files, so no {what} ran")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(serde::Deserialize, PartialEq, Debug)]
    struct Counted {
        files: u64,
    }

    fn said(stdout: &str, code: i32) -> exec::Output {
        exec::Output::of(Some(code), stdout, "not a repository")
    }

    #[test]
    fn a_finding_with_no_item_and_no_number_is_keyed_by_its_file_and_counted_as_one() {
        let check = checked(&said(
            r#"{"contract": 1, "measures": [
              {"measure": "scattered_imports_production", "verdict": "passed", "findings": [
                {"file": "src/gates/crap.rs", "line": 15, "item": null, "measured": null},
                {"file": "src/init.rs", "line": 564}]}]}"#,
            0,
        ))
        .unwrap();
        let found = &check
            .measure("scattered_imports_production")
            .unwrap()
            .findings;
        let series = series(&found.iter().collect::<Vec<_>>());
        assert_eq!(series.get("src/gates/crap.rs"), Some(1));
        assert_eq!(series.get("src/init.rs"), Some(1));
    }

    /// The contract: a graph that could not read some Rust is no graph that found nothing in it. A
    /// file this machine does not build and a language with no analyzer stop nothing.
    #[test]
    fn rust_the_graph_could_not_read_stops_the_gates_that_read_it() {
        let unread = |language: &str, why: &str| {
            let text = format!(r#"[{{"language": {language}, "why": "{why}", "files": 105}}]"#);
            let unread: Vec<Unread> = serde_json::from_str(&text).unwrap();
            answered(&unread)
        };
        let why = "`cargo metadata` failed: no such package";
        assert_eq!(
            unread("\"rust\"", why).unwrap_err(),
            "outpost could not read 105 Rust file(s): `cargo metadata` failed: no such package"
        );
        assert_eq!(unread("\"rust\"", NOT_BUILT), Ok(()));
        // A nested workspace's own index reads the member that the outer one names.
        let nested = "a/b/Cargo.toml is a member of Cargo.toml, but the index of a/Cargo.toml, read \
                      later, holds it as a dependency only and answers its files";
        assert_eq!(unread("\"rust\"", nested), Ok(()));
        assert_eq!(unread("\"python\"", why), Ok(()));
        assert_eq!(unread("null", "no analyzer reads this language"), Ok(()));
        assert_eq!(answered(&[]), Ok(()));
    }

    /// A side Outpost has not answered for is an error; the production side is never placed again.
    #[test]
    fn what_ships_is_the_production_side_and_what_is_not_test_code_of_the_others() {
        let row = |side: &str, file: &str| {
            format!(
                r#"{{"measure": "m_{side}", "verdict": "passed", "findings": [{{"file": "{file}", "line": 3}}]}}"#
            )
        };
        let check = checked(&said(
            &format!(
                r#"{{"contract": 1, "measures": [{}, {}]}}"#,
                row("production", "a.rs"),
                row("unknown", "b.rs")
            ),
            0,
        ))
        .unwrap();
        let files = |sides: &[&str], ships: &dyn Fn(&Finding) -> bool| {
            let found = check.shipped("m", sides, ships)?;
            Ok::<_, String>(found.iter().map(|one| one.file.clone()).collect::<Vec<_>>())
        };
        assert_eq!(files(&[UNKNOWN], &|_| true).unwrap(), ["a.rs", "b.rs"]);
        assert_eq!(files(&[UNKNOWN], &|_| false).unwrap(), ["a.rs"]);
        assert_eq!(files(&[], &|_| true).unwrap(), ["a.rs"]);
        let why = files(&["mixed", UNKNOWN], &|_| true).unwrap_err();
        assert!(why.contains("`m_mixed`"), "{why}");
    }

    #[test]
    fn a_finding_is_placed_by_its_file_and_line() {
        let finding = |line: &str| -> Finding {
            serde_json::from_str(&format!(r#"{{"file": "a.rs"{line}}}"#)).unwrap()
        };
        let placed = |found: &Finding| {
            let seen = std::cell::RefCell::new(Vec::new());
            let said = found.in_tests(&|file, line| {
                seen.borrow_mut().push((file.to_string(), line));
                line == 7
            });
            (said, seen.into_inner())
        };
        let place = |line: usize| vec![("a.rs".to_string(), line)];
        assert_eq!(placed(&finding(", \"line\": 7")), (true, place(7)));
        assert_eq!(placed(&finding(", \"line\": 8")), (false, place(8)));
        assert_eq!(placed(&finding("")), (false, place(0)));
    }

    /// A `note` finding is advisory and names no site either.
    #[test]
    fn a_measure_past_its_record_names_its_sites_and_one_at_it_names_none() {
        let check = checked(&said(
            r#"{"contract": 1, "measures": [
              {"measure": "hazard_loop", "verdict": "passed", "findings": [
                {"file": "src/a.rs", "line": 7, "message": "sync_all in a loop", "severity": "warn"},
                {"file": "src/t.rs", "line": 9, "severity": "note"}]},
              {"measure": "mixed", "verdict": "passed", "findings": [{"file": "crates/p/src"}]},
              {"measure": "held", "verdict": "passed", "findings": [{"file": "src/b.rs"}]}]}"#,
            0,
        ))
        .unwrap();
        let series = crate::run::baseline::Series::of;
        let now = series(&[("hazard_loop", 1), ("mixed", 9), ("held", 1)]);
        let was = series(&[("mixed", 7), ("held", 1)]);
        let told = crate::run::report::Finding::rendered(
            &check.with_sites(now, &was, Vec::new()).findings,
        );
        assert_eq!(
            told,
            [
                "src/a.rs:7: hazard_loop: sync_all in a loop",
                "crates/p/src: mixed: outpost gave no detail",
            ]
        );
    }

    #[test]
    fn a_shape_chock_knows_is_read_whatever_the_command_exited_with() {
        for code in [0, 1] {
            let got: Counted = read(&said(r#"{"files":51}"#, code), "measure").unwrap();
            assert_eq!(got, Counted { files: 51 }, "{code}");
        }
    }

    /// Nothing readable and a non-zero code is still the command failing, with the reason it gave.
    #[test]
    fn a_command_that_failed_carries_the_reason_it_gave() {
        for (code, verb, said_as) in [
            (
                2,
                "measure",
                "outpost could not measure this tree: not a repository",
            ),
            (
                1,
                "scan",
                "outpost could not scan this tree: not a repository",
            ),
        ] {
            assert_eq!(read::<Counted>(&said("", code), verb).unwrap_err(), said_as);
        }
    }

    #[test]
    fn a_shape_chock_does_not_know_names_the_command_that_printed_it() {
        let err = read::<Counted>(&said("not json", 0), "measure").unwrap_err();
        assert!(
            err.starts_with("outpost printed a measure chock cannot read"),
            "{err}"
        );
    }

    #[test]
    fn output_cut_at_the_capture_cap_is_refused_though_its_head_reads() {
        let mut cut = said(r#"{"files":51}"#, 0);
        cut.truncated = true;
        let err = read::<Counted>(&cut, "measure").unwrap_err();
        assert_eq!(
            err,
            "outpost printed more than chock keeps, so its measure would be partial"
        );
    }

    /// A missing root fails the spawn as a missing binary does, in each gate and in the one check.
    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn an_outpost_that_could_not_start_says_the_gate_needs_it_on_path() {
        let nowhere = &crate::testdir::make("outpost-missing").join("missing");
        let err = spawn(nowhere, &["check"]).unwrap_err();
        assert!(err.starts_with("could not start outpost: "), "{err}");
        assert!(
            err.ends_with(" — this gate needs `outpost` on PATH"),
            "{err}"
        );
        let ctx = crate::run::Ctx::at(nowhere);
        let crate::run::Kind::Binary(unread) = intel::UNREAD.kind else {
            panic!("`unread` judges without a number");
        };
        let gates = [scan::GATE, wrappers::GATE, intel::UNREFERENCED];
        let errors = gates.map(|gate| crate::run::measured(&gate, &ctx).unwrap_err());
        for err in errors.into_iter().chain([unread(&ctx).unwrap_err()]) {
            assert!(err.contains("this gate needs `outpost` on PATH"), "{err}");
        }
    }

    #[test]
    fn nothing_read_names_what_did_not_run() {
        assert_eq!(
            nothing_read("lens"),
            "outpost read no files, so no lens ran"
        );
    }
}
