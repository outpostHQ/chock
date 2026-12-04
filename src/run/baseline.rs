//! One baseline for every gate. Each gate fails on a regression, never on debt already there,
//! so a project can switch it on.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::project::document::{self, Versioned};

/// The on-disk shape. Bumped only by adding a field; a file declaring a higher version is refused
/// rather than half-read. See `document::parse`.
pub const SCHEMA: u32 = 1;

/// Where the baseline lives, from the root of the tree.
pub const FILE: &str = ".chock/baseline.json";

/// Ratchets whose count depends on the system that measured it: each system builds its own binary
/// and runs only its own `cfg` code. Off Linux, each keeps its record under `<gate>@<system>`.
const PER_SYSTEM: [&str; 4] = ["binsize", "bsize", "coverage", "mutest"];

/// The name a gate's record is kept under on `system`. Linux keeps the plain name, as every record
/// did before each system kept its own.
fn kept_as(gate: &str, system: &str) -> String {
    if PER_SYSTEM.contains(&gate) && system != "linux" {
        format!("{gate}@{system}")
    } else {
        gate.to_string()
    }
}

/// The file a key names: the part before `#`, or the whole key.
#[must_use]
pub fn file_of(key: &str) -> &str {
    key.split_once('#').map_or(key, |(file, _)| file)
}

/// The name this system keeps the gate's record under.
#[must_use]
pub fn kept_here(gate: &str) -> String {
    kept_as(gate, std::env::consts::OS)
}

/// What a key names, which decides what an unrecognised one means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keys {
    /// Measures of an open set, counted where they fired. A key the run lacks is a count that fell
    /// to zero; a key the baseline lacks fails above zero, as an item does.
    Measures,
    /// Measures of a set the gate enumerates in full, zero rows included. A row the baseline holds
    /// and a run does not is a check that stopped happening, so it fails.
    Census,
    /// Items in the tree, such as a file or a function. A key the baseline lacks is new debt and
    /// fails, unless it measures zero.
    Items,
    /// Items whose number moves with every change, such as a binary's bytes. A key fails past the
    /// larger of `basis_points` of its record and `floor`; only a new baseline moves the record.
    Sizes {
        /// How far past its record a key may grow, in hundredths of a percent.
        basis_points: u64,
        /// The least a key may grow past its record, however small the record.
        floor: u64,
    },
}

impl Keys {
    /// The most a key recorded at `was` may measure and still be no worse.
    #[must_use]
    pub fn allowed(self, was: u64) -> u64 {
        match self {
            Self::Sizes {
                basis_points,
                floor,
            } => was.saturating_add((was.saturating_mul(basis_points) / 10_000).max(floor)),
            Self::Measures | Self::Census | Self::Items => was,
        }
    }
}

/// One gate's numbers, lower always better. A `BTreeMap` so the file is sorted and diffs are small.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Series(pub BTreeMap<String, u64>);

fn schema_url() -> String {
    document::schema_url("baseline", SCHEMA)
}

impl Series {
    /// A series with no rows.
    #[must_use]
    pub fn new() -> Self {
        Self(BTreeMap::new())
    }

    /// A series that holds each of `rows`; a key named twice keeps its last value.
    #[must_use]
    pub fn of(rows: &[(&str, u64)]) -> Self {
        Self(
            rows.iter()
                .map(|(key, value)| ((*key).to_string(), *value))
                .collect(),
        )
    }

    /// The sum of every row.
    #[must_use]
    pub fn summed(&self) -> u64 {
        self.0.values().sum()
    }

    /// Sets the row of `key` to `value`.
    pub fn set(&mut self, key: &str, value: u64) {
        self.0.insert(key.to_string(), value);
    }

    /// Adds one to the row of `key`; a key with no row gets the row 1.
    pub fn add_one(&mut self, key: &str) {
        let row = self.0.entry(key.to_string()).or_default();
        *row = row.saturating_add(1);
    }

    /// How many times each key comes in `keys`.
    #[must_use]
    pub fn counted<K: AsRef<str>>(keys: impl IntoIterator<Item = K>) -> Self {
        let mut series = Self::new();
        for key in keys {
            series.add_one(key.as_ref());
        }
        series
    }

    /// The row of `key`, if the series has one.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<u64> {
        self.0.get(key).copied()
    }

    /// Whether the series has no rows.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// How many rows the series has.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// What recording this measurement over a held one writes down. Raises and adds, never lowers: a
    /// lower number is a *tighter* ratchet, and tightening a key nobody named fails elsewhere.
    #[must_use]
    pub fn kept_higher(mut self, held: &Self) -> Self {
        for (key, was) in &held.0 {
            if self.get(key).is_some_and(|now| now < *was) {
                self.set(key, *was);
            }
        }
        self
    }

    /// The record `held` lowered to this measurement wherever it went down, without the keys this
    /// run no longer finds: what a passing run locks in. `None` when nothing went down.
    #[must_use]
    pub fn tightened(&self, held: &Self, keys: Keys) -> Option<Self> {
        let mut out = held.clone();
        for (key, &was) in &held.0 {
            match self.get(key) {
                Some(now) => out.set(key, now.min(was)),
                // A key a run no longer produces is a fix to drop. A census row that stops
                // arriving is a check that stopped, which the comparison fails instead.
                None if !matches!(keys, Keys::Census) => {
                    out.0.remove(key);
                }
                None => {}
            }
        }
        // An item that moved to another file takes its record to the new key.
        out.0.extend(self.carried(held, keys));
        (out != *held).then_some(out)
    }

    /// The record each moved item takes to its new key: the lower of its number and the old key's.
    fn carried(&self, held: &Self, keys: Keys) -> Vec<(String, u64)> {
        let record = |(new, old): (String, String)| {
            let now = self.get(&new)?.min(held.get(&old)?);
            Some((new, now))
        };
        self.moved(held, keys)
            .into_iter()
            .filter_map(record)
            .collect()
    }

    /// Each item key the record lacks, with the one record key of that item this run no longer
    /// measures: a function that moved file. A name that two keys share pairs none.
    #[must_use]
    pub fn moved(&self, baseline: &Self, keys: Keys) -> BTreeMap<String, String> {
        if !matches!(keys, Keys::Items) {
            return BTreeMap::new();
        }
        let arrived = by_item(self.0.keys().filter(|key| !baseline.0.contains_key(*key)));
        let left = by_item(baseline.0.keys().filter(|key| !self.0.contains_key(*key)));
        let paired = |(item, new): (&str, Vec<&str>)| match (
            new.as_slice(),
            left.get(item).map(Vec::as_slice),
        ) {
            ([new], Some([old])) => Some((new.to_string(), old.to_string())),
            _ => None,
        };
        let mut moved = BTreeMap::new();
        moved.extend(arrived.into_iter().filter_map(paired));
        moved
    }

    /// Every key this run measured, held at zero: the record a strict gate is compared against.
    #[must_use]
    pub fn zeroed(&self) -> Self {
        let mut zeroed = self.0.clone();
        for count in zeroed.values_mut() {
            *count = 0;
        }
        Self(zeroed)
    }

    /// Every key that got worse, plus every key the baseline never saw carrying a number above
    /// zero. No kind of key lets a count the record lacks pass.
    #[must_use]
    pub fn regressions(&self, baseline: &Self, keys: Keys) -> Vec<Change> {
        let moved = self.moved(baseline, keys);
        let held = |key: &String| baseline.get(moved.get(key).unwrap_or(key));
        self.0
            .iter()
            .filter_map(|(key, &now)| match held(key) {
                Some(was) if now > keys.allowed(was) => Some(Change::grew(key, was, now)),
                Some(_) => None,
                // A new key at zero is no worse than its absence, so an upstream tool's new metric
                // fails a commit only when it counts something.
                None => (now > 0).then(|| Change::added(key, now)),
            })
            .collect()
    }

    /// Keys this run measured at zero that the baseline does not carry: checking that grew and
    /// found nothing. One above zero is a regression already.
    #[must_use]
    pub fn new_at_zero(&self, baseline: &Self) -> Vec<String> {
        self.0
            .iter()
            .filter(|(key, now)| **now == 0 && !baseline.0.contains_key(*key))
            .map(|(key, _)| key.clone())
            .collect()
    }

    /// Keys the baseline carries that this run did not produce. Under [`Keys::Census`] that is a
    /// check that stopped happening, which no number in the series can report.
    #[must_use]
    pub fn stopped_measuring(&self, baseline: &Self) -> Vec<String> {
        baseline
            .0
            .keys()
            .filter(|key| !self.0.contains_key(*key))
            .cloned()
            .collect()
    }
}

/// The keys that name an item after `#`, grouped by that name.
fn by_item<'a>(keys: impl Iterator<Item = &'a String>) -> BTreeMap<&'a str, Vec<&'a str>> {
    let mut out: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for key in keys {
        if let Some((_, item)) = key.split_once('#') {
            out.entry(item).or_default().push(key);
        }
    }
    out
}

/// A key that moved the wrong way.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "change", rename_all = "lowercase")]
pub enum Change {
    /// Known to the baseline and higher than it.
    Grew {
        /// The key that grew.
        key: String,
        /// The key's number in the baseline.
        was: u64,
        /// The key's number in this run.
        now: u64,
    },
    /// Not in the baseline at all, and above zero.
    New {
        /// The key the baseline never saw.
        key: String,
        /// The key's number in this run.
        now: u64,
    },
}

impl Change {
    /// A regression in a key the baseline holds, with both numbers for the report.
    #[must_use]
    pub fn grew(key: &str, was: u64, now: u64) -> Self {
        let key = key.to_string();
        Self::Grew { key, was, now }
    }

    /// The key the baseline never saw, at `now`.
    #[must_use]
    pub fn added(key: &str, now: u64) -> Self {
        let key = key.to_string();
        Self::New { key, now }
    }

    /// The key that moved.
    #[must_use]
    pub fn key(&self) -> &str {
        match self {
            Self::Grew { key, .. } | Self::New { key, .. } => key,
        }
    }

    /// The key's number in this run.
    #[must_use]
    pub fn now(&self) -> u64 {
        match self {
            Self::Grew { now, .. } | Self::New { now, .. } => *now,
        }
    }
}

/// How `chock baseline` keeps a measurement: it raises the record, or lowers it with `--lower`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keep {
    /// The record goes up to the measurement and never goes down.
    Record,
    /// The record goes down to the measurement and never goes up, from `--lower`.
    Lower,
}

/// The committed file. It carries no date: git records when a baseline moved, and a self-reported
/// one is a second copy that can disagree with the commit that wrote it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Baseline {
    /// Recomputed on every write and never read back, so an older chock's URL never carries over.
    #[serde(rename = "$schema", skip_deserializing, default = "schema_url")]
    pub schema_url: String,
    /// The schema of the file, which `SCHEMA` must match.
    pub version: u32,
    /// The chock that wrote the file, which decides the keys a later chock waits for.
    pub chock: String,
    /// Each gate's record, by the name `kept_as` gives it.
    pub gates: BTreeMap<String, Series>,
    /// What each gate counted when recorded. A unit change keeps the keys, so only this field shows
    /// it. Older files lack it, which is not a mismatch.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub units: BTreeMap<String, String>,
}

impl Versioned for Baseline {
    const SCHEMA: u32 = SCHEMA;
    const FILE: &'static str = FILE;
    const IS: &'static str = "a chock baseline";
}

impl Baseline {
    /// The root's record, or an empty one where none reads.
    #[must_use]
    pub fn of(root: &Path) -> Self {
        document::read(root)
            .ok()
            .flatten()
            .unwrap_or_else(|| Self::empty(env!("CARGO_PKG_VERSION")))
    }

    /// A baseline with no records, written by `chock_version`.
    #[must_use]
    pub fn empty(chock_version: &str) -> Self {
        Self {
            schema_url: schema_url(),
            version: SCHEMA,
            chock: chock_version.to_string(),
            gates: BTreeMap::new(),
            units: BTreeMap::new(),
        }
    }

    /// What this gate counted when recorded, or `None` for an older baseline that kept no units.
    #[must_use]
    pub fn unit(&self, name: &str) -> Option<&str> {
        self.units.get(name).map(String::as_str)
    }

    /// Write this measurement down as the gate's new record, raising and never lowering. The unit goes
    /// beside it, so a later run can tell a gate that counts something else from a tree that got worse.
    pub fn record(&mut self, name: &str, unit: &str, series: Series) {
        // A record in another unit measures a different thing, so it is replaced, not raised.
        let held = if self.unit(name).is_some_and(|was| was != unit) {
            Series::new()
        } else {
            self.gate(name)
        };
        self.set(name, series.kept_higher(&held));
        self.units.insert(name.to_string(), unit.to_string());
    }

    /// The chock a write by `running` names in this record. It keeps the older one while a recorded
    /// gate that `measured` leaves out still lacks the first record of a key a later chock counts.
    #[must_use]
    pub fn stamp(&self, running: &str, measured: &[String]) -> String {
        let waits = |name: &String| {
            let gate = name.split_once('@').map_or(name.as_str(), |(gate, _)| gate);
            !measured.contains(name) && crate::gates::counts_after(gate, &self.chock)
        };
        if self.gates.keys().any(waits) {
            self.chock.clone()
        } else {
            running.to_string()
        }
    }

    /// `record` for `chock baseline`, or `lower` for `chock baseline --lower`.
    pub fn keep(&mut self, name: &str, unit: &str, series: Series, keep: Keep) {
        match keep {
            Keep::Lower => self.lower(name, &series),
            Keep::Record => self.record(name, unit, series),
        }
    }

    /// What `chock baseline --keys` writes: only the `named` keys change, each to this measurement
    /// or out where it is gone, and none goes up.
    /// # Errors
    /// Names each key that would go up, or the unit the record holds when it is another.
    pub fn write_keys(
        &mut self,
        name: &str,
        unit: &str,
        series: &Series,
        named: &[&str],
    ) -> Result<(), Vec<String>> {
        if let Some(held) = self.unit(name).filter(|held| *held != unit) {
            return Err(vec![format!(
                "the record counts {held} and the gate counts {unit} now, so record the whole gate"
            )]);
        }
        let mut out = self.gate(name);
        let mut raised = Vec::new();
        for key in named {
            match (series.get(key), out.get(key)) {
                (Some(now), Some(was)) if now > was => raised.push(format!("{key}: {was} → {now}")),
                (Some(now), _) => out.set(key, now),
                (None, _) => {
                    out.0.remove(*key);
                }
            }
        }
        if !raised.is_empty() {
            return Err(raised);
        }
        self.set(name, out);
        self.units.insert(name.to_string(), unit.to_string());
        Ok(())
    }

    /// What `chock baseline --lower` writes: each held key brought down to this measurement where it
    /// went down, and dropped where it is gone. It never raises a key and never adds one.
    pub fn lower(&mut self, name: &str, series: &Series) {
        if let Some(tighter) = series.tightened(&self.gate(name), Keys::Items) {
            self.set(name, tighter);
        }
    }

    /// The series for `gate`, or an empty one. A gate with no baseline yet is not an error here:
    /// the caller decides whether that means "record me" or "cannot run".
    #[must_use]
    pub fn gate(&self, name: &str) -> Series {
        self.recorded(name).cloned().unwrap_or_default()
    }

    /// The series recorded for `gate`, or `None` where it has none yet.
    /// The record of gate `name` on this system, if it has one.
    #[must_use]
    pub fn recorded(&self, name: &str) -> Option<&Series> {
        self.gates.get(&kept_here(name))
    }

    /// Whether gate `name` has a record on this system.
    #[must_use]
    pub fn has(&self, name: &str) -> bool {
        self.gates.contains_key(&kept_here(name))
    }

    /// Replaces the record of gate `name` on this system with `series`.
    pub fn set(&mut self, name: &str, series: Series) {
        self.gates.insert(kept_here(name), series);
    }

    /// Each key of file `old` renamed to `new`, in the record of each gate `names` lists (all when
    /// empty), on every system: how many moved. A key `new` already holds stops it, unchanged.
    /// # Errors
    /// The text names the key that `new` already holds; nothing moves then.
    pub fn moved_file(&mut self, names: &[&str], old: &str, new: &str) -> Result<usize, String> {
        let chosen = |kept: &str| {
            let gate = kept.split_once('@').map_or(kept, |(gate, _)| gate);
            names.is_empty() || names.contains(&gate)
        };
        let renamed = |key: &str| match key.strip_prefix(old) {
            Some("") => Some(new.to_string()),
            Some(rest) if rest.starts_with('#') => Some(format!("{new}{rest}")),
            _ => None,
        };
        let mut gates = self.gates.clone();
        let mut moved = 0_usize;
        for (kept, series) in gates.iter_mut().filter(|(kept, _)| chosen(kept)) {
            let count = renamed_keys(series, &renamed)
                .map_err(|to| format!("the record of {kept} already holds {to}"))?;
            moved = moved.saturating_add(count);
        }
        self.gates = gates;
        Ok(moved)
    }
}

/// Each key of `series` that `renamed` gives a new name, under that name: how many moved, or the
/// new name that a key of the series already holds, which leaves the series in no known state.
fn renamed_keys(
    series: &mut Series,
    renamed: &dyn Fn(&str) -> Option<String>,
) -> Result<usize, String> {
    let (mut now, mut to_move) = (BTreeMap::new(), Vec::new());
    for (key, value) in std::mem::take(&mut series.0) {
        match renamed(&key) {
            Some(to) => to_move.push((to, value)),
            None => drop(now.insert(key, value)),
        }
    }
    let moved = to_move.len();
    for (to, value) in to_move {
        if now.contains_key(&to) {
            return Err(to);
        }
        now.insert(to, value);
    }
    series.0 = now;
    Ok(moved)
}

/// A JSON report with every path under `root` relative to it, `/` between its parts. cargo-crap
/// reports absolute paths, and a record that holds them matches on no other machine.
#[must_use]
pub fn relativize(report: &str, root: &Path) -> String {
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(report) else {
        return report.to_string();
    };
    relative_in(&mut value, root);
    format!("{value:#}")
}

/// Read as JSON and not as text, since JSON writes each `\` of a Windows path twice.
fn relative_in(value: &mut serde_json::Value, root: &Path) {
    if let serde_json::Value::String(text) = value
        && Path::new(text.as_str()).starts_with(root)
    {
        *text = crate::project::relative(root, Path::new(text.as_str()));
    }
    (value.as_array_mut().into_iter().flatten()).for_each(|item| relative_in(item, root));
    if let Some(fields) = value.as_object_mut() {
        (fields.values_mut()).for_each(|field| relative_in(field, root));
    }
}

/// What a passing ratchet holds. A pass prints no findings, so this names the items behind the
/// number; an unreadable baseline says so.
#[must_use]
pub fn held(baseline: &Result<Option<Baseline>, String>, name: &str) -> Vec<String> {
    match baseline {
        Ok(Some(baseline)) => baseline
            .gate(name)
            .0
            .iter()
            .map(|(key, count)| format!("held      {key}: {count}"))
            .collect(),
        Ok(None) => Vec::new(),
        Err(why) => vec![format!(
            "cannot read the baseline to show what it holds: {why}"
        )],
    }
}

/// The same, for the baseline recorded under `root`.
#[must_use]
pub fn held_at(root: &Path, name: &str) -> Vec<String> {
    own_held(root, name).unwrap_or_else(|| {
        let shared = document::read::<Baseline>(root).map_err(|e| e.to_string());
        held(&shared, name)
    })
}

/// Each change and each file in the work tree under the root that the commit in progress leaves
/// out. The files that chock writes, its records among them, do not count.
#[must_use]
pub fn left_out(root: &Path) -> Vec<String> {
    let crap = crate::gates::coverage::crap::baseline();
    let own: Vec<&str> = crate::setup::init::IGNORES
        .into_iter()
        .chain([FILE, crap.as_str()])
        .chain([
            crate::run::verdicts::committed::FILE,
            crate::run::verdicts::committed::ATTRIBUTES,
        ])
        .collect();
    crate::project::vcs::leaves_out(root, &own)
}

/// What a check that keeps its own record holds there. `None` for a check on the shared baseline.
fn own_held(root: &Path, name: &str) -> Option<Vec<String>> {
    let own = match crate::gates::own_debt(root, name) {
        Ok(own) => own?,
        Err(why) => return Some(held(&Err(why), name)),
    };
    let items = own.items.iter();
    Some(
        items
            .map(|item| format!("held      {}: {}", item.key, item.count))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rows of a series, as a table of cases writes them.
    type Rows<'a> = &'a [(&'a str, u64)];

    #[test]
    fn each_key_counts_once_for_each_time_it_comes() {
        let series = Series::counted(["b", "a", "b"]);
        assert_eq!(
            series.0,
            BTreeMap::from([("a".to_string(), 1), ("b".to_string(), 2)])
        );
        assert!(Series::counted(Vec::<String>::new()).is_empty());
        let mut more = series;
        more.add_one("a");
        assert_eq!(more.get("a"), Some(2));
    }

    #[test]
    fn a_count_that_depends_on_the_system_is_kept_per_system_and_linux_keeps_the_plain_name() {
        assert_eq!(kept_as("coverage", "windows"), "coverage@windows");
        assert_eq!(kept_as("mutest", "macos"), "mutest@macos");
        assert_eq!(kept_as("coverage", "linux"), "coverage");
        assert_eq!(kept_as("slop", "windows"), "slop");
        let mut baseline = Baseline::default();
        baseline.set("coverage", Series::of(&[("src/a.rs", 2)]));
        assert!(baseline.gates.contains_key(&kept_here("coverage")));
        assert_eq!(baseline.gate("coverage"), Series::of(&[("src/a.rs", 2)]));
    }

    /// A lower number measured on one machine would fail a run on another that measures higher.
    #[test]
    fn a_moved_file_takes_its_keys_on_every_system_and_never_one_the_record_holds() {
        let mut held = Baseline::empty("0.1.0");
        held.set("slop", Series::of(&[("src/a.rs", 9), ("src/ab.rs", 2)]));
        held.gates.insert(
            "nesting@windows".to_string(),
            Series::of(&[("src/a.rs#f", 3)]),
        );
        held.set("typos", Series::of(&[("src/a.rs", 1)]));
        assert_eq!(
            held.moved_file(&["slop", "nesting"], "src/a.rs", "src/b.rs"),
            Ok(2)
        );
        let slop = Series::of(&[("src/ab.rs", 2), ("src/b.rs", 9)]);
        assert_eq!(held.gate("slop"), slop);
        let nesting = held.gates.get("nesting@windows");
        assert_eq!(nesting, Some(&Series::of(&[("src/b.rs#f", 3)])));
        assert_eq!(held.gate("typos"), Series::of(&[("src/a.rs", 1)]));
        held.set("typos", Series::of(&[("src/b.rs", 1), ("src/c.rs", 4)]));
        let was = held.clone();
        let refused = held.moved_file(&[], "src/b.rs", "src/c.rs");
        assert_eq!(
            refused,
            Err("the record of typos already holds src/c.rs".to_string())
        );
        assert_eq!(held, was);
        assert_eq!(held.moved_file(&[], "src/none.rs", "src/d.rs"), Ok(0));
        held.set("typos", Series::of(&[("src/a.rs", 1), ("src/c.rs", 4)]));
        assert_eq!(held.moved_file(&["typos"], "src/c.rs", "src/e.rs"), Ok(1));
        let typos = Series::of(&[("src/a.rs", 1), ("src/e.rs", 4)]);
        assert_eq!(held.gate("typos"), typos);
    }

    /// Recording raises and adds, never lowers: a key gone is a fix, not debt. A gate that re-keys
    /// keeps only its new keys, and one key in common is the same gate.
    #[test]
    fn recording_raises_and_adds_a_key_and_never_lowers_one() {
        let cases: [[Rows<'_>; 3]; 4] = [
            [
                &[("kept/high.rs", 20), ("gone.rs", 5)],
                &[("kept/high.rs", 9), ("new.rs", 3)],
                &[("kept/high.rs", 20), ("new.rs", 3)],
            ],
            [
                &[("src/a.rs", 7)],
                &[("src/a.rs#one_test", 4)],
                &[("src/a.rs#one_test", 4)],
            ],
            [
                &[("src/a.rs", 7), ("src/b.rs", 2)],
                &[("src/a.rs", 1)],
                &[("src/a.rs", 7)],
            ],
            [&[("src/a.rs", 4)], &[("src/a.rs", 11)], &[("src/a.rs", 11)]],
        ];
        for [held, now, kept] in cases {
            let out = Series::of(now).kept_higher(&Series::of(held));
            assert_eq!(out, Series::of(kept), "{now:?} over {held:?}");
        }
    }

    /// A moved file's keys: the new one comes in as measured, the old one goes, the rest stay.
    #[test]
    fn writing_named_keys_changes_only_them_and_never_raises_one() {
        let mut held = Baseline::empty("0.1.0");
        let first = [
            ("old.rs#f", 5),
            ("low.rs#g", 4),
            ("same.rs#h", 2),
            ("other.rs#i", 9),
        ];
        held.record("probe", "line(s)", Series::of(&first));
        let now = [
            ("new.rs#f", 5),
            ("low.rs#g", 3),
            ("same.rs#h", 2),
            ("other.rs#i", 1),
            ("unnamed.rs#j", 7),
        ];
        let named = [
            "new.rs#f",
            "old.rs#f",
            "low.rs#g",
            "same.rs#h",
            "absent.rs#k",
        ];
        held.write_keys("probe", "line(s)", &Series::of(&now), &named)
            .unwrap();
        let kept = [
            ("low.rs#g", 3),
            ("new.rs#f", 5),
            ("other.rs#i", 9),
            ("same.rs#h", 2),
        ];
        assert_eq!(held.gate("probe"), Series::of(&kept));
        let grew = Series::of(&[("low.rs#g", 4), ("other.rs#i", 10), ("new.rs#f", 6)]);
        let refused = held.write_keys("probe", "line(s)", &grew, &["low.rs#g", "new.rs#f"]);
        assert_eq!(refused.unwrap_err(), ["low.rs#g: 3 → 4", "new.rs#f: 5 → 6"]);
        assert_eq!(
            held.gate("probe"),
            Series::of(&kept),
            "a refusal writes nothing"
        );
        let other = held.write_keys("probe", "file(s)", &grew, &["other.rs#i"]);
        let said = other.unwrap_err().into_iter().next().unwrap();
        assert!(said.contains("counts line(s) and the gate counts file(s)"));
        let mut fresh = Baseline::empty("0.1.0");
        fresh
            .write_keys("probe", "file(s)", &grew, &["new.rs#f"])
            .unwrap();
        assert_eq!(fresh.gate("probe"), Series::of(&[("new.rs#f", 6)]));
        assert_eq!(fresh.unit("probe"), Some("file(s)"));
    }

    /// A record in its own unit is raised. One in another unit is recorded fresh: `boundaries` once
    /// turned a share of a directory into a count of its files, and only the unit showed it.
    #[test]
    fn recording_empty_or_disjoint_keys_keeps_exactly_the_measured_shape() {
        let cases: [([Rows<'_>; 3], &str); 7] = [
            ([&[], &[], &[]], "item(s)"),
            ([&[], &[("", 0)], &[("", 0)]], "item(s)"),
            ([&[("retired", 7)], &[], &[]], "item(s)"),
            (
                [
                    &[("old-a", 7), ("old-b", 0)],
                    &[("new-a", 4), ("new-b", 0)],
                    &[("new-a", 4), ("new-b", 0)],
                ],
                "item(s)",
            ),
            (
                [
                    &[("", 7), ("retired", 9)],
                    &[("", 0), ("added", 3)],
                    &[("", 7), ("added", 3)],
                ],
                "item(s)",
            ),
            (
                [&[("src/a.rs", 9)], &[("src/a.rs", 4)], &[("src/a.rs", 9)]],
                "item(s)",
            ),
            (
                [&[("src", 60)], &[("src", 21)], &[("src", 21)]],
                "file(s) off one concern",
            ),
        ];
        for ([held, measured, expected], unit) in cases {
            let mut baseline = Baseline::empty("0.1.0");
            baseline.record("probe", "item(s)", Series::of(held));
            assert_eq!(baseline.gate("probe"), Series::of(held));
            baseline.record("probe", unit, Series::of(measured));
            assert_eq!(baseline.gate("probe"), Series::of(expected), "{measured:?}");
            assert!(baseline.has("probe"), "an empty record is still a record");
            assert_eq!(baseline.unit("probe"), Some(unit));
        }
    }

    /// Asserts what `judge` makes of each case under `keys`: what a run measured, and its record.
    fn judged<T: PartialEq + std::fmt::Debug>(
        judge: fn(&Series, &Series, Keys) -> T,
        keys: Keys,
        cases: &[(Rows<'_>, Rows<'_>, T)],
    ) {
        for (now, was, want) in cases {
            let found = judge(&Series::of(now), &Series::of(was), keys);
            assert_eq!(&found, want, "{now:?} over {was:?} by {keys:?}");
        }
    }

    /// A passing run lowers the record where it went down and never raises it. An item it no
    /// longer finds leaves the record, and one that moved file takes it along; a census row stays.
    #[test]
    fn a_record_is_lowered_where_the_run_went_down_and_never_raised_where_it_went_up() {
        let held = [("src/a.rs", 5), ("src/b.rs", 2), ("src/c.rs", 4)];
        let went = [("src/a.rs", 3), ("src/b.rs", 7), ("src/c.rs", 4)];
        let lowered = Some(Series::of(&[
            ("src/a.rs", 3),
            ("src/b.rs", 2),
            ("src/c.rs", 4),
        ]));
        let gone = [("src/a.rs", 5), ("src/gone.rs", 2)];
        let serve = [("src/a.rs#serve", 52), ("src/a.rs#keep", 3)];
        let moved = [("src/a/serve.rs#serve", 50), ("src/a.rs#keep", 3)];
        let kept = Some(Series::of(&[("src/a.rs", 5)]));
        let along = Some(Series::of(&moved));
        let cases = [
            (&went[..], &held[..], lowered),
            (&held, &held, None),
            (&[("src/a.rs", 5)], &gone, kept.clone()),
            (&moved, &serve, along),
        ];
        judged(Series::tightened, Keys::Items, &cases);
        judged(
            Series::tightened,
            Keys::Measures,
            &[(&[("src/a.rs", 5)], &gone, kept)],
        );
        judged(
            Series::tightened,
            Keys::Census,
            &[(&[("src/a.rs", 5)], &gone, None)],
        );
    }

    #[test]
    fn lowering_a_record_by_hand_never_raises_a_key_nor_adds_one() {
        let mut record = Baseline::empty("0.1.0");
        record.set(
            "coverage",
            Series::of(&[("src/a.rs", 9), ("src/b.rs", 4), ("src/gone.rs", 1)]),
        );
        let measured = Series::of(&[("src/a.rs", 6), ("src/b.rs", 8), ("src/new.rs", 3)]);
        record.lower("coverage", &measured);
        assert_eq!(
            record.gate("coverage"),
            Series::of(&[("src/a.rs", 6), ("src/b.rs", 4)])
        );
        let before = record.clone();
        record.lower("coverage", &Series::of(&[("src/a.rs", 6), ("src/b.rs", 4)]));
        assert_eq!(record, before, "nothing went down, so nothing was written");
    }

    #[test]
    fn a_zeroed_record_holds_every_key_the_run_measured_at_zero() {
        let now = Series::of(&[("src/a.rs", 5), ("src/b.rs", 0)]);
        assert_eq!(
            now.zeroed(),
            Series::of(&[("src/a.rs", 0), ("src/b.rs", 0)])
        );
        let found = now.regressions(&now.zeroed(), Keys::Measures);
        assert_eq!(found, [Change::grew("src/a.rs", 0, 5)]);
    }

    /// A number that grew is a regression under every kind of key, and each one is reported; a
    /// size only past its tolerance. One that held or shrank never is.
    #[test]
    fn a_number_that_grew_is_a_regression_under_either_policy() {
        let sizes = Keys::Sizes {
            basis_points: 100,
            floor: 1_000,
        };
        for keys in [Keys::Items, Keys::Measures] {
            let grew = vec![Change::grew("a", 3, 5)];
            judged(
                Series::regressions,
                keys,
                &[(&[("a", 5)], &[("a", 3)], grew)],
            );
        }
        let shrank = (&[("a", 3), ("b", 1)][..], &[("a", 3), ("b", 9)][..], vec![]);
        judged(Series::regressions, Keys::Items, &[shrank]);
        let each = vec![Change::grew("a", 1, 5), Change::grew("b", 1, 5)];
        let ones = [("a", 1), ("b", 1), ("c", 1)];
        let grown = (&[("a", 5), ("b", 5), ("c", 1)][..], &ones[..], each);
        judged(Series::regressions, Keys::Measures, &[grown]);
        let tool = [("tool", 50_000)];
        let past = vec![Change::grew("tool", 50_000, 51_001)];
        let cases = [
            (&[("tool", 51_000)][..], &tool[..], vec![]),
            (&[("tool", 51_001)], &tool, past),
            (&[("fresh", 900)], &[], vec![Change::added("fresh", 900)]),
        ];
        judged(Series::regressions, sizes, &cases);
        assert_eq!(
            sizes.allowed(1_000_000),
            1_010_000,
            "the share over the floor"
        );
        assert_eq!(Keys::Items.allowed(1_000_000), 1_000_000);
    }

    /// A key the record lacks fails above zero under every kind of key. At zero it is no new debt:
    /// an optional tool adding a metric must not fail a commit for reporting none of it.
    #[test]
    fn an_unknown_key_above_zero_fails_under_every_kind_of_key() {
        for keys in [Keys::Items, Keys::Measures, Keys::Census] {
            let new = vec![Change::added("src/new.rs", 1200)];
            judged(
                Series::regressions,
                keys,
                &[(&[("src/new.rs", 1200)], &[], new)],
            );
        }
        let counted = [("counted", 2), ("held", 0), ("quiet", 0)];
        let census = [("half-an-inverse", 0), ("interpolated-command", 3)];
        let cases = [
            (
                &counted[..],
                &[("held", 0)][..],
                vec![Change::added("counted", 2)],
            ),
            (&[("interpolated-command", 3)], &census, vec![]),
        ];
        judged(Series::regressions, Keys::Census, &cases);
        let cases = [
            (&[("k", 0)][..], &[][..], vec![]),
            (&[("k", 1)], &[], vec![Change::added("k", 1)]),
        ];
        judged(Series::regressions, Keys::Items, &cases);
    }

    /// seed split `serve_zones` out of `source.rs`: its record goes along, and may not grow. While
    /// the old key is measured, or two keys share the name, the name elsewhere is a new function.
    #[test]
    fn an_item_that_moved_file_keeps_its_record_and_may_not_grow() {
        let was = [("src/a.rs#serve", 52), ("src/a.rs#keep", 3)];
        let moved = [("src/a/serve.rs#serve", 50), ("src/a.rs#keep", 3)];
        let grown = [("src/a/serve.rs#serve", 53), ("src/a.rs#keep", 3)];
        let over = vec![Change::grew("src/a/serve.rs#serve", 52, 53)];
        let copied = [("src/b.rs#serve", 9), ("src/a.rs#serve", 52)];
        let split = [("src/b.rs#serve", 9), ("src/c.rs#serve", 9)];
        let both = vec![
            Change::added("src/b.rs#serve", 9),
            Change::added("src/c.rs#serve", 9),
        ];
        let bare = vec![Change::added("src/b.rs", 4)];
        let cases = [
            (&moved[..], &was[..], vec![]),
            (&grown, &was, over),
            (&copied, &was, vec![Change::added("src/b.rs#serve", 9)]),
            (&split, &was, both),
            (&[("src/b.rs", 4)], &[("src/a.rs", 4)], bare),
        ];
        judged(Series::regressions, Keys::Items, &cases);
        let new = vec![Change::added("src/a/serve.rs#serve", 50)];
        judged(Series::regressions, Keys::Measures, &[(&moved, &was, new)]);
    }

    /// A key only the run holds at zero is new at zero; each key only the record holds stopped
    /// being measured. The two directions of a missing key are not the same question.
    #[test]
    fn a_key_the_baseline_holds_that_this_run_no_longer_produced_is_reported() {
        let census = [("half-an-inverse", 0), ("interpolated-command", 3)];
        let counted = [("counted", 2), ("held", 0), ("quiet", 0)];
        let kept = [("kept", 1), ("retired", 2)];
        let three = [("a", 1), ("b", 2), ("c", 3)];
        let cases: [(Rows<'_>, Rows<'_>, &[&str], &[&str]); 6] = [
            (
                &[("interpolated-command", 3)],
                &census,
                &[],
                &["half-an-inverse"],
            ),
            (
                &[("added", 0), ("kept", 1)],
                &kept,
                &["added"],
                &["retired"],
            ),
            (&[("b", 2)], &three, &[], &["a", "c"]),
            (&[("a", 1), ("b", 2)], &[("a", 1)], &[], &[]),
            (&[("src/new.rs", 1200)], &[], &[], &[]),
            (&counted, &[("held", 0)], &["quiet"], &[]),
        ];
        for (now, was, at_zero, stopped) in cases {
            let (now, was) = (Series::of(now), Series::of(was));
            assert_eq!(now.new_at_zero(&was), at_zero, "{now:?} over {was:?}");
            assert_eq!(now.stopped_measuring(&was), stopped, "{now:?} over {was:?}");
        }
    }

    #[test]
    fn a_baseline_round_trips_through_its_file_format() {
        let mut base = Baseline::empty("0.1.0");
        base.set("bigfiles", Series::of(&[("src/init.rs", 888)]));
        let text = document::render(&base);
        assert_eq!(document::parse::<Baseline>(&text, "t").unwrap(), base);
    }

    #[test]
    fn the_rendered_file_is_sorted_and_ends_in_a_newline() {
        let mut base = Baseline::empty("0.1.0");
        base.set("g", Series::of(&[("z", 1), ("a", 2)]));
        let text = document::render(&base);
        assert!(text.ends_with("}\n"));
        assert!(text.find("\"a\"") < text.find("\"z\""));
    }

    #[test]
    fn a_gate_with_no_baseline_reads_as_an_empty_series_not_an_error() {
        let base = Baseline::empty("0.1.0");
        assert!(base.gate("never-recorded").is_empty());
        assert!(!base.has("never-recorded"));
    }

    #[test]
    fn a_file_from_a_newer_chock_is_refused_rather_than_half_read() {
        let text = r#"{"version":99,"chock":"9.0.0","gates":{}}"#;
        document::assert_newer::<Baseline>(text, "b.json", 99);
    }

    #[test]
    fn text_that_is_not_a_baseline_names_the_file_it_came_from() {
        let err = document::parse::<Baseline>("not json", "b.json").unwrap_err();
        assert!(matches!(err, document::Error::Unparsable { path, .. } if path == "b.json"));
    }

    /// A missing baseline file is absence rather than failure.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_written_baseline_reads_back_from_its_project_root() {
        let dir = crate::testdir::make("baseline-roundtrip");
        assert_eq!(document::read::<Baseline>(&dir), Ok(None));
        let mut base = Baseline::empty("0.1.0");
        base.set("slop", Series::of(&[("src/a.rs", 3)]));
        crate::testdir::scratch::put(&dir, FILE, &document::render(&base));
        assert_eq!(document::read::<Baseline>(&dir), Ok(Some(base)));
    }

    /// `relativize` read back as JSON, so no test depends on how the text is laid out.
    fn relative(report: &str, root: &Path) -> serde_json::Value {
        serde_json::from_str(&relativize(report, root)).unwrap()
    }

    /// A root written with a trailing slash gives the same answer.
    #[test]
    fn a_path_under_the_root_loses_the_root() {
        for root in ["/w/proj", "/w/proj/"] {
            assert_eq!(
                relative(r#"{"file": "/w/proj/src/a.rs"}"#, Path::new(root)),
                serde_json::json!({"file": "src/a.rs"})
            );
        }
    }

    #[test]
    fn every_entry_is_rewritten_not_only_the_first() {
        assert_eq!(
            relative(
                r#"[{"file": "/w/p/a.rs"},{"at": ["/w/p/b.rs"], "line": 4}]"#,
                Path::new("/w/p")
            ),
            serde_json::json!([{"file": "a.rs"}, {"at": ["b.rs"], "line": 4}])
        );
    }

    /// `/w/projects` starts with the text `/w/proj` and is not under it. A `\` outside the root
    /// stays a `\`.
    #[test]
    fn a_path_outside_the_root_is_left_alone() {
        let outside =
            r#"{"file": "/elsewhere/a.rs", "near": "/w/projects/a.rs", "far": "D:\\x\\a.rs"}"#;
        let same: serde_json::Value = serde_json::from_str(outside).unwrap();
        assert_eq!(relative(outside, Path::new("/w/proj")), same);
    }

    /// On Windows this path holds `\`, which the report writes as `\\`.
    #[test]
    fn a_path_in_this_systems_own_form_loses_the_root() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("proj");
        let file = root.join("src").join("a.rs").display().to_string();
        let report = serde_json::json!({"file": file});
        assert_eq!(
            relative(&report.to_string(), &root),
            serde_json::json!({"file": "src/a.rs"})
        );
    }

    #[test]
    fn a_report_that_is_not_json_is_left_as_it_is() {
        let text = "error: /w/proj/src/a.rs";
        assert_eq!(relativize(text, Path::new("/w/proj")), text);
    }

    #[test]
    fn a_passing_ratchet_names_every_item_its_baseline_holds() {
        let holding = || {
            let mut baseline = Baseline::empty("0.1.0");
            baseline.record(
                "dupdeps",
                "duplicate crate build(s)",
                Series::of(&[("syn", 2), ("proc-macro2", 2)]),
            );
            Ok(Some(baseline))
        };
        assert_eq!(
            held(&holding(), "dupdeps"),
            ["held      proc-macro2: 2", "held      syn: 2"]
        );
        assert_eq!(held(&holding(), "slop"), Vec::<String>::new());
        assert_eq!(held(&Ok(None), "dupdeps"), Vec::<String>::new());
        assert_eq!(
            held(&Err("line 1: expected value".into()), "dupdeps"),
            ["cannot read the baseline to show what it holds: line 1: expected value"]
        );
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_gate_that_keeps_its_own_record_names_what_that_record_holds() {
        let (dir, file) = crate::testdir::crap_record("held-own-record");
        assert_eq!(held_at(&dir, "crap"), ["held      src/a.rs: parse: 42"]);
        assert_eq!(held_at(&dir, "dupdeps"), Vec::<String>::new());
        std::fs::write(&file, "not json").unwrap();
        let told = held_at(&dir, "crap").join("\n");
        assert!(
            told.starts_with("cannot read the baseline to show what it holds: "),
            "{told}"
        );
    }
}
