//! The ratchet of measured gates: the first record of a measure, and the lock-in of a lowered one.

use super::compare::{compared, placed};
use super::{
    Ctx, Gate, Kind, Measurement, held_against, newly_measured, numbered, rekeyed, takes_first,
    touched,
};
use crate::run::baseline::{Keys, Series};
use crate::run::report::{Finding, GateReport, Verdict};
use std::cell::OnceCell;
use std::path::Path;

/// What a first record says beside its number. An annotated ratchet names each site past its
/// record, and with none every site is past it, so only its notes, which name no file, stay.
fn first_notes(gate: &Gate, findings: Vec<Finding>) -> Vec<Finding> {
    let sited = matches!(gate.kind, Kind::AnnotatedRatchet { .. });
    findings
        .into_iter()
        .filter(|found| !sited || found.file.is_empty())
        .collect()
}

/// What a measured gate rules with: the gate, the run, how its rows are keyed, and their unit.
#[derive(Clone, Copy)]
pub(super) struct Ruling<'a> {
    pub(super) gate: &'a Gate,
    pub(super) ctx: &'a Ctx,
    pub(super) keys: Keys,
    pub(super) unit: &'a str,
}

impl Ruling<'_> {
    /// The verdict on `read` against the gate's record, or the reason it cannot rule.
    pub(super) fn measured(self, read: Measurement) -> Result<GateReport, String> {
        portable(&read.series)?;
        if takes_first(self.gate, self.ctx) {
            return self.first_record(read);
        }
        let Self {
            gate,
            ctx,
            keys,
            unit,
        } = self;
        let now = read.series;
        let total = now.summed();
        let was = held_against(gate, ctx, &now);
        let added = newly_measured(gate, ctx, &now, &was);
        let mut against = was.clone();
        against.0.extend(added.0.clone());
        let packages = OnceCell::new();
        let holds = |key: &str| held(&ctx.root, key, &packages);
        let regroup = regrouped(gate, &now, &against, keys, &holds);
        let recount = recounted(ctx.baseline.unit(gate.name), unit);
        if let Some(reason) = regroup.or(recount) {
            return Err(reason);
        }
        let (verdict, findings) = compared(&now, &against, keys, gate.name, unit, &read.details);
        let mut report = numbered(gate, verdict, total, against.summed(), unit);
        report.findings = findings;
        report.findings.extend(read.findings);
        touched(&mut report, gate, ctx, &now, &against, keys, &read.details)?;
        lock_in(&mut report, gate, ctx, now.tightened(&was, keys), &was);
        report.new_measures = added;
        Ok(report)
    }

    /// A gate's first local run: what it measured is its record from here on, written whatever
    /// the verdict. A file the change touched is still held to zero where the project asks that.
    fn first_record(self, read: Measurement) -> Result<GateReport, String> {
        let now = read.series;
        let total = now.summed();
        let mut report = numbered(self.gate, Verdict::Pass, total, total, self.unit);
        report.findings = first_notes(self.gate, read.findings);
        let (gate, ctx, keys) = (self.gate, self.ctx, self.keys);
        touched(&mut report, gate, ctx, &now, &now, keys, &read.details)?;
        report.tightened = Some(now);
        Ok(report)
    }
}

/// Whether the tree holds `key` as a file or names a package of its workspace, as `sort` keys do.
pub(super) fn held(root: &Path, key: &str, packages: &OnceCell<Vec<String>>) -> bool {
    let names = || packages.get_or_init(|| package_names(root));
    root.join(key).is_file() || names().iter().any(|name| name == key)
}

/// The names of the workspace's own packages and of their directories, which `cargo sort` names
/// them by; none where the tree has no manifest of its own or cargo cannot say.
fn package_names(root: &Path) -> Vec<String> {
    let cargo = root.join("Cargo.toml").is_file();
    let read = cargo.then(|| crate::project::workspace::Metadata::of(root).unwrap_or_default());
    let read = read.unwrap_or_default();
    let dir = |path: &str| Some(Path::new(path).parent()?.file_name()?.to_str()?.into());
    let named =
        crate::gates::cargo::members(&read).map(|p| [Some(p.name.clone()), dir(&p.manifest_path)]);
    named.flatten().flatten().collect()
}

/// A reader that re-keys makes every old key absent and every new one look like new debt.
fn regrouped(
    gate: &Gate,
    now: &Series,
    was: &Series,
    keys: Keys,
    holds: &dyn Fn(&str) -> bool,
) -> Option<String> {
    let debt = matches!(gate.kind, Kind::Debt { .. });
    rekeyed(now, was, keys, holds).filter(|_| !debt)
}

/// A gate that changes what it counts keeps its keys, so only the unit tells the numbers apart.
fn recounted(held: Option<&str>, unit: &str) -> Option<String> {
    let before = held.filter(|before| *before != unit)?;
    Some(format!(
        "this run counts {unit} where the record holds {before}, so the numbers are not \
         comparable — re-record with `chock baseline <gate>`"
    ))
}

/// A passing gate whose record went down keeps the lower number for the run to write. CI writes
/// nothing, so there each gain the committed record is missing fails the gate instead.
fn lock_in(report: &mut GateReport, gate: &Gate, ctx: &Ctx, tighter: Option<Series>, was: &Series) {
    let passed = report.verdict == Verdict::Pass;
    let Some(tighter) = tighter.filter(|_| passed && crate::gates::settles_anywhere(gate.name))
    else {
        return;
    };
    if !ctx.ci {
        report.tightened = Some(tighter);
        return;
    }
    report.verdict = Verdict::Tripped;
    report.exit_code = Verdict::Tripped.code();
    let unit = report.unit.clone().unwrap_or_default();
    report.findings.extend(unrecorded(&tighter, was, &unit));
}

/// Each key whose committed record is above what this run measured, where an editor can open it.
fn unrecorded(tighter: &Series, was: &Series, unit: &str) -> Vec<Finding> {
    was.0
        .iter()
        .filter(|(key, held)| tighter.get(key) != Some(**held))
        .map(|(key, held)| {
            let now = tighter.get(key).unwrap_or_default();
            let said = format!(
                "{now} {unit} where the record holds {held}: a commit through the pre-commit hook \
                 lowers the record, or `chock baseline --lower`, and the change has to commit it"
            );
            placed(key, &said).numbers(now, Some(*held))
        })
        .collect()
}

/// Whether a baseline may carry these keys. Asked where a record is written as well as where one is
/// read, because a first run refuses before it measures and never reaches the comparison.
/// # Errors
/// The text names the first key that holds a path outside the project.
pub fn portable(series: &Series) -> Result<(), String> {
    match crate::project::unportable(series.0.keys().map(String::as_str)) {
        None => Ok(()),
        Some(key) => Err(format!(
            "measured `{key}`, which is not inside this project — a baseline is committed and read \
             elsewhere, so it cannot be keyed by one machine's paths"
        )),
    }
}
