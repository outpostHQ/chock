//! `chock edited`: what the commit would refuse in one file, checked on each write without a build.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use crate::gates::metrics::{bigfiles, complexity, nesting, prodlines};
use crate::gates::rules::line_number;
use crate::gates::{source, tools};
use crate::project::release::Release;
use crate::run::report::Finding;

/// Everything in this file the commit would refuse. A Rust file that does not parse is one finding.
#[must_use]
pub fn faults(path: &str, src: &str, rules: &Rules) -> Vec<Finding> {
    let mut found = rules.past("slop", &crate::slop::skipped, blocks(path, src));
    let phrases = crate::gates::text::phrases::found(path, src, &rules.forbidden);
    let skipped = |part: &str| crate::project::SKIPPED.contains(&part);
    found.extend(rules.past("phrases", &skipped, phrases));
    // The remaining rules read a Rust syntax tree.
    if !path.ends_with(RUST) {
        return found;
    }
    // Judged as the `source` gate does: shipped unless `not_shipped`, unread if never compiled.
    let delivery = if rules.unshipped {
        source::Delivery::Unshipped
    } else {
        source::Delivery::Shipped
    };
    match source::judged(path, src, delivery, rules.promise) {
        Ok(suppressions) => found.extend(rules.past("source", &|_| rules.uncompiled, suppressions)),
        Err(why) => return vec![Finding::at(path, &format!("does not parse: {why}"))],
    }
    let seams = crate::gates::rules::seams::found(path, src, &rules.seams);
    found.extend(rules.past("seams", &not_production, seams));
    // Counted as the `bigfiles` gate counts: the lines outside the file's test modules.
    let lines = prodlines::split(src).map_or(0, |(kept, _)| kept.matches('\n').count());
    let held = usize::try_from(rules.held("bigfiles", &rules.shown)).unwrap_or(usize::MAX);
    let told = format!("{lines} production lines, over {}", bigfiles::BUDGET);
    let big = (lines > held.max(bigfiles::BUDGET)).then(|| Finding::at(path, &told));
    found.extend(big.filter(|_| rules.speaks("bigfiles", &not_production)));
    found.extend(too_complicated(path, src, rules));
    found.extend(too_deep(path, src, rules));
    found
}

/// What the commit accepts in one file: the gates switched on, the baseline's levels and the
/// phrases that apply. The default is no project, where every rule applies.
#[derive(Debug, Default)]
pub struct Rules {
    /// The forbidden phrases that apply to this file.
    pub forbidden: Vec<crate::project::config::Forbidden>,
    /// The path seams whose `only` does not name this file.
    pub seams: Vec<crate::project::config::Seam>,
    shown: String,
    config: Option<crate::project::config::Config>,
    baseline: Option<crate::run::baseline::Baseline>,
    unshipped: bool,
    uncompiled: bool,
    /// The `rust-version` of the crate that holds the file.
    promise: Option<Release>,
}

impl Rules {
    /// Whether `gate` is on and walks into this file; `skips` is the gate's own directory filter.
    fn speaks(&self, gate: &str, skips: &dyn Fn(&str) -> bool) -> bool {
        let walked_into =
            || !self.shown.split('/').any(skips) && !crate::project::in_build_dir(&self.shown);
        self.config.as_ref().is_none_or(|config| config.is_on(gate)) && walked_into()
    }

    /// An edited file is always one the change touches, so `clean_when_touched` holds it to zero.
    fn held(&self, gate: &str, key: &str) -> u64 {
        let listed = |config: &crate::project::config::Config| {
            config
                .clean_when_touched
                .iter()
                .flatten()
                .any(|name| name == gate)
        };
        if self.config.as_ref().is_some_and(listed) {
            return 0;
        }
        self.baseline
            .as_ref()
            .and_then(|recorded| recorded.gate(gate).get(key))
            .unwrap_or(0)
    }

    /// A per-function score past the gate's limit and past what the baseline holds for it.
    fn over(
        &self,
        gate: &str,
        skips: &dyn Fn(&str) -> bool,
        name: &str,
        score: u64,
        limit: u64,
    ) -> bool {
        score > limit
            && score > self.held(gate, &format!("{}#{name}", self.shown))
            && self.speaks(gate, skips)
    }

    /// The findings of each key whose count exceeds what the baseline holds. Such a key reports all
    /// of them, since the new one cannot be told apart.
    fn past(&self, gate: &str, skips: &dyn Fn(&str) -> bool, found: Vec<Finding>) -> Vec<Finding> {
        if !self.speaks(gate, skips) {
            return Vec::new();
        }
        let key = |finding: &Finding| match &finding.item {
            Some(item) => format!("{}#{item}", self.shown),
            None => self.shown.clone(),
        };
        let mut counts = BTreeMap::<String, u64>::new();
        for finding in &found {
            let count = counts.entry(key(finding)).or_default();
            *count = count.saturating_add(1);
        }
        found
            .into_iter()
            .filter(|finding| {
                let at = key(finding);
                counts.get(&at).copied().unwrap_or(0) > self.held(gate, &at)
            })
            .collect()
    }
}

/// The project an edited file belongs to: the nearest crate above it set up for chock, else its
/// own nearest `Cargo.toml`.
#[must_use]
pub fn project_of(path: &str) -> Option<std::path::PathBuf> {
    project_with(&absolute(path), &|path| path.is_file())
}

/// Whether the project is set up for chock, so a commit there runs its gates.
#[must_use]
pub fn adopted(root: &std::path::Path) -> bool {
    root.join(crate::project::config::FILE).is_file()
}

/// The `rust-version` of the crate that holds `shown`, read by hand from the nearest manifest above
/// it: a hook cannot wait for `cargo metadata`. A member that inherits it reads the root's.
fn promise_near(root: &std::path::Path, shown: &str) -> Option<Release> {
    let manifest = |dir: &std::path::Path| {
        std::fs::read_to_string(root.join(dir).join(crate::project::MANIFEST)).ok()
    };
    let mut dir = std::path::Path::new(shown).parent();
    while let Some(folder) = dir {
        if let Some(text) = manifest(folder) {
            let inherited = || {
                let root = manifest(std::path::Path::new(""))?;
                inherits(&text)
                    .then(|| tools::rust_version(&root))
                    .flatten()
            };
            let promise = tools::rust_version(&text).or_else(inherited)?;
            return Release::parse(&promise);
        }
        dir = folder.parent();
    }
    None
}

/// Whether a member's manifest takes `rust-version` from `[workspace.package]`, in either spelling.
fn inherits(manifest: &str) -> bool {
    manifest.lines().any(|line| {
        let line: String = line.chars().filter(|c| !c.is_whitespace()).collect();
        line.starts_with("rust-version.workspace=true")
            || line.starts_with("rust-version={workspace=true")
    })
}

/// The editor's path, made absolute against chock's working directory.
fn absolute(path: &str) -> std::path::PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| std::path::PathBuf::from(path))
}

/// `project_of`, with the existence test injected so it can be tested inside another project.
fn project_with(
    file: &std::path::Path,
    exists: &dyn Fn(&std::path::Path) -> bool,
) -> Option<std::path::PathBuf> {
    let set_up = |manifest: &std::path::Path| {
        exists(manifest)
            && manifest
                .parent()
                .is_some_and(|dir| exists(&dir.join(crate::project::config::FILE)))
    };
    let dir = file.parent()?;
    crate::project::find_with(dir, &set_up).or_else(|| crate::project::find_with(dir, exists))
}

/// The rules for one edited file. Best effort: an unreadable config or baseline is ignored here,
/// and the commit's gates refuse it.
#[must_use]
pub fn rules_for(root: Option<&std::path::Path>, path: &str) -> Rules {
    let Some(root) = root else {
        return Rules::default();
    };
    let config = crate::project::document::read::<crate::project::config::Config>(root)
        .ok()
        .flatten();
    let shown = crate::project::relative(root, &absolute(path));
    let listed = config
        .as_ref()
        .and_then(|set| set.forbidden.clone())
        .unwrap_or_default();
    let not_shipped = config
        .as_ref()
        .and_then(|set| set.not_shipped.clone())
        .unwrap_or_default();
    let seams = config
        .as_ref()
        .and_then(|set| set.seams.clone())
        .unwrap_or_default();
    Rules {
        forbidden: crate::gates::text::phrases::applying(&listed, &shown),
        seams: crate::gates::rules::seams::applying(&seams, &shown),
        baseline: crate::project::document::read::<crate::run::baseline::Baseline>(root)
            .ok()
            .flatten(),
        unshipped: !crate::project::ships(&shown, &not_shipped),
        uncompiled: source::unread(root, &shown),
        promise: promise_near(root, &shown),
        config,
        shown,
    }
}

/// Comment blocks as `slop` counts them, which passes over a file marked exempt.
fn blocks(path: &str, src: &str) -> Vec<Finding> {
    if crate::slop::is_exempt(src) {
        return Vec::new();
    }
    comments(path, src)
}

/// The files `nesting` never reads: test directories, fixtures, and a `tests.rs` of its own.
fn not_production(part: &str) -> bool {
    prodlines::skip_dir(part) || prodlines::is_test_file(part)
}

/// Findings as the editor is shown them, one to a line.
#[must_use]
pub fn told(found: &[Finding]) -> String {
    found.iter().fold(String::new(), |mut out, finding| {
        let _ = writeln!(out, "  {}", finding.render());
        out
    })
}

/// The findings as the one report `--json` prints; `edited` names the hook, not a registry gate.
#[must_use]
pub fn report(found: &[Finding]) -> crate::run::report::GateReport {
    let verdict = if found.is_empty() {
        crate::run::report::Verdict::Pass
    } else {
        crate::run::report::Verdict::Tripped
    };
    let mut report = crate::run::report::GateReport::new("edited", verdict, "chock edited <path>");
    report.findings = found.to_vec();
    report
}

const RUST: &str = ".rs";

/// Comment blocks over the limit, in any language chock knows markers for.
fn comments(path: &str, src: &str) -> Vec<Finding> {
    let Some(marks) = crate::slop::markers_for(path) else {
        return Vec::new();
    };
    crate::slop::over_length_blocks(src, marks)
        .into_iter()
        .map(|(line, length)| {
            Finding::at(
                path,
                &format!(
                    "comment block of {length} lines, over {}",
                    crate::slop::MAX_BLOCK
                ),
            )
            .line(line_number(line))
        })
        .collect()
}

fn too_complicated(path: &str, src: &str, rules: &Rules) -> Vec<Finding> {
    let limit = u64::from(complexity::HARD_TO_FOLLOW);
    let found = complexity::functions(src, path).into_iter().flatten();
    found
        .filter(|one| {
            let score = u64::from(one.score);
            rules.over("complexity", &complexity::skipped, &one.name, score, limit)
        })
        .map(|one| {
            Finding::at(
                path,
                &format!(
                    "{}: {} cognitive, over {}",
                    one.name,
                    one.score,
                    complexity::HARD_TO_FOLLOW
                ),
            )
            .line(one.line)
        })
        .collect()
}

fn too_deep(path: &str, src: &str, rules: &Rules) -> Vec<Finding> {
    let found = nesting::depths(src).into_iter().flatten();
    found
        .filter(|(name, depth)| {
            let past = u64::from(depth.saturating_sub(nesting::SHALLOW));
            rules.over("nesting", &not_production, name, past, 0)
        })
        .map(|(name, depth)| {
            Finding::at(
                path,
                &format!("{name}: nested {depth} deep, over {}", nesting::SHALLOW),
            )
        })
        .collect()
}

/// Where each hook firing is recorded, so `doctor` can tell a silent hook from a clean tree.
pub const HEARTBEAT: &str = ".chock/last-edit";

/// Records a firing, whole or not at all, and says a failure. The file holds the time, since
/// rewriting an empty file leaves its mtime alone.
#[expect(clippy::print_stderr, reason = "the hook tells the user on stderr")]
pub fn note_firing(root: &std::path::Path) {
    let now = firing_at(std::time::SystemTime::now());
    let written = std::path::absolute(root.join(HEARTBEAT)).and_then(|path| {
        let made = path.parent().map_or(Ok(()), std::fs::create_dir_all);
        made.and_then(|()| crate::project::document::write(&path, &now))
    });
    if let Err(why) = written {
        eprintln!("chock: cannot write {HEARTBEAT}: {why}");
    }
}

/// The firing time, as seconds since the epoch.
fn firing_at(now: std::time::SystemTime) -> String {
    let since = now
        .duration_since(std::time::UNIX_EPOCH)
        .map_or_default(|gone| gone.as_secs());
    format!("{since}\n")
}

/// How long since the hook last answered, or `None` if it never has. An empty heartbeat is the
/// mark `note_wiring` left, not a firing.
#[must_use]
pub fn since_firing(root: &std::path::Path) -> Option<std::time::Duration> {
    let about = std::fs::metadata(root.join(HEARTBEAT)).ok()?;
    if about.len() == 0 {
        return None;
    }
    about.modified().ok()?.elapsed().ok()
}

/// Marks the hook as wired with an empty heartbeat, unless one is there. Its time is when
/// `chock init --local` wired the hook.
/// # Errors
/// When the heartbeat or its directory cannot be written.
pub fn note_wiring(root: &std::path::Path) -> std::io::Result<()> {
    let path = root.join(HEARTBEAT);
    std::fs::create_dir_all(path.parent().unwrap_or(root))?;
    std::fs::File::options()
        .write(true)
        .create_new(true)
        .open(&path)
        .map(drop)
        .or_else(|e| {
            (e.kind() == std::io::ErrorKind::AlreadyExists)
                .then_some(())
                .ok_or(e)
        })
}

/// Whether the hook is wired, has never answered, and no tracked file it reads changed after the
/// wiring. A new clone is such a tree, and its silence is no fault yet.
#[must_use]
pub fn awaiting_edit(root: &std::path::Path) -> bool {
    let Some(wired) = std::fs::metadata(root.join(HEARTBEAT))
        .ok()
        .filter(|about| about.len() == 0)
        .and_then(|about| about.modified().ok())
    else {
        return false;
    };
    let holder = crate::project::vcs::live_holder(root);
    crate::project::vcs::tracked(root, holder).is_ok_and(|tracked| {
        !tracked
            .iter()
            .filter(|file| crate::slop::markers_for(file).is_some())
            .any(|file| {
                std::fs::metadata(root.join(file))
                    .and_then(|about| about.modified())
                    .is_ok_and(|at| at > wired)
            })
    })
}

/// The file an editor hook says was written, from the tool's JSON or a bare path. `None` for a file
/// chock has no rules for.
/// # Errors
/// When the hook named no file.
pub fn edited_path(stdin: &str) -> Result<Option<String>, String> {
    // A hook wired wrongly would otherwise pass every edit.
    let path = named_path(stdin).ok_or_else(|| misconfigured(stdin))?;
    Ok(crate::slop::markers_for(&path).is_some().then_some(path))
}

/// The path in an editor's tool JSON, or a bare path. A bare path holds no whitespace, so a line of
/// prose is not read as one.
fn named_path(stdin: &str) -> Option<String> {
    let text = stdin.trim();
    if text.starts_with('{') {
        return serde_json::from_str::<Call>(text)
            .ok()
            .and_then(|call| call.tool_input.file_path);
    }
    (!text.is_empty() && !text.contains(char::is_whitespace)).then(|| text.to_string())
}

fn misconfigured(stdin: &str) -> String {
    let said = stdin.trim().lines().next().unwrap_or("nothing");
    format!(
        "the hook named no file to check. chock reads an editor's tool JSON with a \
         `tool_input.file_path`, or a bare path, and was given: {said}"
    )
}

/// The tool call a host sends, in `snake_case` (Claude Code) or `camelCase` (Copilot CLI).
#[derive(serde::Deserialize)]
struct Call {
    #[serde(default, alias = "toolInput")]
    tool_input: Input,
}

#[derive(serde::Deserialize, Default)]
struct Input {
    #[serde(default, alias = "filePath")]
    file_path: Option<String>,
}

/// For a passing gate that keys whole files, the lines behind each count the baseline holds, so
/// `explain` can name them.
#[must_use]
pub fn behind_held(
    root: &std::path::Path,
    report: &crate::run::report::GateReport,
) -> Vec<Finding> {
    let gate = report.gate.as_str();
    if !report.findings.is_empty() {
        return Vec::new();
    }
    let Ok(Some(baseline)) = crate::project::document::read::<crate::run::baseline::Baseline>(root)
    else {
        return Vec::new();
    };
    let exists = |cited: &str| crate::gates::text::citations::anywhere(root, cited);
    baseline
        .gate(gate)
        .0
        .keys()
        .filter_map(|key| Some((key, std::fs::read_to_string(root.join(key)).ok()?)))
        .flat_map(|(key, src)| occurrences(gate, key, &src, &exists))
        .collect()
}

/// Each occurrence a file-keyed gate counts in one file, ignoring the baseline.
fn occurrences(gate: &str, path: &str, src: &str, exists: &dyn Fn(&str) -> bool) -> Vec<Finding> {
    match gate {
        "slop" => blocks(path, src),
        "citations" => crate::gates::text::citations::missing(src, exists)
            .into_iter()
            .map(|(line, cited)| {
                Finding::at(
                    path,
                    &format!("names `{cited}`, which is not in the repository"),
                )
                .line(line_number(line))
            })
            .collect(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rendered(path: &str, src: &str) -> Vec<String> {
        faults(path, src, &Rules::default())
            .iter()
            .map(Finding::render)
            .collect()
    }

    const HELD: &str = "/// See `docs/gone.md` and `src/here.rs`.\nfn f() {}\n// a\n// b\n// c\n";

    #[test]
    fn a_count_held_for_a_whole_file_is_traced_to_each_of_its_lines() {
        let exists = |cited: &str| cited == "src/here.rs";
        let traced = |gate: &str| -> Vec<String> {
            Finding::rendered(&occurrences(gate, "src/a.rs", HELD, &exists))
        };
        assert_eq!(
            traced("citations"),
            ["src/a.rs:1: names `docs/gone.md`, which is not in the repository"]
        );
        assert_eq!(
            traced("slop"),
            ["src/a.rs:3: comment block of 3 lines, over 2"]
        );
        assert_eq!(traced("complexity"), Vec::<String>::new());
        let exempt = format!("// slop-ok-file: generated\n{HELD}");
        assert_eq!(occurrences("slop", "src/a.rs", &exempt, &exists), []);
        let branchy = format!("fn f(a: bool) {{\n{}}}\n", "if a { g(); }\n".repeat(16));
        let complex = "src/a.rs:1: f: 16 cognitive, over 15".to_string();
        assert!(rendered("src/a.rs", &branchy).contains(&complex));
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_file_takes_the_promise_of_the_nearest_manifest_or_the_one_its_member_inherits() {
        let dir = crate::testdir::make("edited-promise");
        let files = [
            (
                "Cargo.toml",
                "[workspace.package]\nrust-version = \"1.70\"\n",
            ),
            ("own/Cargo.toml", "[package]\nrust-version = \"1.85.1\"\n"),
            (
                "taken/Cargo.toml",
                "[package]\nrust-version = { workspace = true }\n",
            ),
            ("none/Cargo.toml", "[package]\nname = \"none\"\n"),
        ];
        for (path, text) in files {
            std::fs::create_dir_all(dir.join(path).parent().unwrap()).unwrap();
            std::fs::write(dir.join(path), text).unwrap();
        }
        let near = |shown| promise_near(&dir, shown).map(|release| release.to_string());
        assert_eq!(near("own/src/deep/a.rs").as_deref(), Some("1.85"));
        assert_eq!(near("taken/src/a.rs").as_deref(), Some("1.70"));
        assert_eq!(near("none/src/a.rs"), None);
        assert_eq!(near("build.rs").as_deref(), Some("1.70"));
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn explain_reads_the_held_files_from_the_baseline() {
        let dir = crate::testdir::make("edited-behind-held");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/a.rs"), HELD).unwrap();
        put_record(
            &dir,
            &holding(&[("slop", "src/a.rs", 1), ("slop", "src/gone.rs", 1)]),
        );
        let mut passed = crate::run::report::GateReport::new(
            "slop",
            crate::run::report::Verdict::Pass,
            "chock run slop",
        );
        let traced = Finding::rendered(&behind_held(&dir, &passed));
        assert_eq!(traced, ["src/a.rs:3: comment block of 3 lines, over 2"]);
        put_record(&dir, &holding(&[("citations", "src/a.rs", 2)]));
        let cited = crate::run::report::GateReport::new("citations", passed.verdict, "");
        let missing = "src/a.rs:1: names `src/here.rs`, which is not in the repository";
        assert!(Finding::rendered(&behind_held(&dir, &cited)).contains(&missing.to_string()));
        assert_eq!(behind_held(&dir.join("nowhere"), &passed), Vec::new());
        passed.findings = vec![Finding::at("src/a.rs", "tripped")];
        assert_eq!(
            behind_held(&dir, &passed),
            Vec::new(),
            "its own findings say where"
        );
    }

    fn holding(levels: &[(&str, &str, u64)]) -> crate::run::baseline::Baseline {
        let mut recorded = crate::run::baseline::Baseline::empty("0.1.0");
        for (gate, key, level) in levels {
            let mut series = recorded.gate(gate);
            series.set(key, *level);
            recorded.set(gate, series);
        }
        recorded
    }

    fn at(shown: &str, gates: &[&str], baseline: crate::run::baseline::Baseline) -> Rules {
        Rules {
            shown: shown.to_string(),
            config: Some(crate::project::config::Config::of(gates.iter().copied())),
            baseline: Some(baseline),
            ..Rules::default()
        }
    }

    const NOWHERE: fn(&str) -> bool = |_| false;

    #[test]
    fn a_file_is_told_once_it_is_past_the_budget_and_past_what_the_baseline_holds() {
        let big = "\n".repeat(bigfiles::BUDGET);
        let told = |shown: &str, gates: &[&str], level: u64| {
            let rules = at(shown, gates, holding(&[("bigfiles", shown, level)]));
            Finding::rendered(&faults(shown, &big, &rules))
        };
        let over = ["src/big.rs: 1001 production lines, over 1000"];
        assert_eq!(told("src/big.rs", &["bigfiles"], 1000), over);
        assert_eq!(told("src/big.rs", &["bigfiles"], 1001), [""; 0]);
        assert_eq!(told("src/big.rs", &["slop"], 0), [""; 0]);
        assert_eq!(told("tests/big.rs", &["bigfiles"], 0), [""; 0]);
        assert_eq!(rendered("src/big.rs", &big), over);
        assert_eq!(rendered("src/big.rs", big.get(1..).unwrap()), [""; 0]);
    }

    #[test]
    fn a_score_is_told_only_past_what_the_baseline_holds_for_that_function() {
        let rules = at(
            "src/lib.rs",
            &["complexity"],
            holding(&[("complexity", "src/lib.rs#tangled", 19)]),
        );
        let told = |name: &str, score: u64| rules.over("complexity", &NOWHERE, name, score, 15);
        assert_eq!(
            [
                told("tangled", 19),
                told("tangled", 20),
                told("fresh", 15),
                told("fresh", 16)
            ],
            [false, true, false, true]
        );
        assert!(
            !rules.over("nesting", &NOWHERE, "fresh", 9, 0),
            "nesting is off"
        );
        assert!(
            Rules::default().over("nesting", &NOWHERE, "fresh", 1, 0),
            "no project"
        );
    }

    #[test]
    fn a_gate_is_silent_about_a_file_its_own_walk_never_reaches() {
        let told = |shown: &str, gate: &str, skips: &dyn Fn(&str) -> bool| {
            at(shown, &[gate], crate::run::baseline::Baseline::default())
                .over(gate, skips, "f", 99, 0)
        };
        assert_eq!(
            [
                told("tests/cli.rs", "complexity", &complexity::skipped),
                told("benches/b.rs", "complexity", &complexity::skipped),
                told("src/lib.rs", "complexity", &complexity::skipped),
                told("tests/cli.rs", "nesting", &not_production),
                told("src/tests.rs", "nesting", &not_production),
                told("src/lib.rs", "nesting", &not_production),
            ],
            [false, false, true, false, false, true]
        );
    }

    /// The rules of `src/lib.rs` with `slop` and `phrases` on, each holding one finding there.
    fn held_lib() -> Rules {
        let held = holding(&[("slop", "src/lib.rs", 1), ("phrases", "src/lib.rs#a", 1)]);
        at("src/lib.rs", &["slop", "phrases"], held)
    }

    #[test]
    fn a_counted_key_reports_all_of_its_own_once_past_what_is_held() {
        let rules = held_lib();
        let block = |line: u32| Finding::at("src/lib.rs", "comment block").line(line);
        let phrase = |text: &str| Finding::at("src/lib.rs", "no").item(text);
        let cases = [
            ("slop", vec![block(1)], Vec::new()),
            ("slop", vec![block(1), block(9)], vec![block(1), block(9)]),
            ("phrases", vec![phrase("a"), phrase("b")], vec![phrase("b")]),
            (
                "phrases",
                vec![phrase("a"), phrase("a")],
                vec![phrase("a"), phrase("a")],
            ),
            ("source", vec![phrase("a")], Vec::new()),
        ];
        for (gate, found, past) in cases {
            let told = format!("{gate}: {found:?}");
            assert_eq!(rules.past(gate, &NOWHERE, found), past, "{told}");
        }
        assert_eq!(
            rules.past("slop", &|part| part == "src", vec![block(1), block(9)]),
            Vec::new()
        );
    }

    #[test]
    fn a_gate_held_clean_where_touched_reports_what_the_baseline_holds() {
        let mut rules = held_lib();
        rules.config.as_mut().unwrap().clean_when_touched = Some(vec!["slop".to_string()]);
        let block = Finding::at("src/lib.rs", "comment block").line(1);
        let phrase = Finding::at("src/lib.rs", "no").item("a");
        assert_eq!(rules.past("slop", &NOWHERE, vec![block.clone()]), [block]);
        assert_eq!(rules.past("phrases", &NOWHERE, vec![phrase]), Vec::new());
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn the_editor_hears_only_what_the_commit_would_refuse() {
        let dir = crate::testdir::make("edited-held");
        let file = dir.join("src/a.rs").to_string_lossy().into_owned();
        let src = "fn f() {\n if a {\n  if b {\n   if c {\n    if d {\n     g();\n}}}}}\n";
        configured(&dir, &["nesting"], |_| ());
        let told = || -> Vec<String> {
            let rules = rules_for(Some(&dir), &file);
            Finding::rendered(&faults(&file, src, &rules))
        };
        assert_eq!(
            told(),
            [format!("{file}: f: nested 5 deep, over 4")],
            "nothing is held yet"
        );
        put_record(&dir, &holding(&[("nesting", "src/a.rs#f", 1)]));
        assert_eq!(
            told(),
            Vec::<String>::new(),
            "the baseline holds this depth"
        );
        configured(&dir, &["slop"], |_| ());
        std::fs::remove_file(dir.join(crate::run::baseline::FILE)).unwrap();
        assert_eq!(told(), Vec::<String>::new(), "nesting is switched off");
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn the_source_rule_reads_a_file_as_its_gate_does() {
        let dir = crate::testdir::make("edited-source");
        for manifest in ["Cargo.toml", "fuzz/Cargo.toml", "tests/fix/Cargo.toml"] {
            let path = dir.join(manifest);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "[package]\nname = \"x\"\n").unwrap();
        }
        configured(&dir, &["source"], |config| {
            config.not_shipped = Some(vec!["fuzz".to_string()]);
        });
        let told = |shown: &str, src: &str| -> Vec<String> {
            let file = dir.join(shown).to_string_lossy().into_owned();
            let rules = rules_for(Some(&dir), &file);
            faults(&file, src, &rules)
                .iter()
                .filter_map(|finding| finding.item.clone())
                .collect()
        };
        let panics =
            "#[allow(clippy::expect_used, reason = \"a fuzz target panics\")]\nfn f() {}\n";
        let unreasoned = "#[allow(dead_code)]\nfn f() {}\n";
        assert_eq!(
            [
                told("src/lib.rs", panics),
                told("fuzz/src/lib.rs", panics),
                told("src/lib.rs", unreasoned),
                told("fixtures/density.rs", unreasoned),
                told("tests/fix/src/lib.rs", unreasoned),
                told("fuzz/src/lib.rs", unreasoned),
            ],
            [
                vec!["safety_lint_allowed_in_shipped_code".to_string()],
                Vec::new(),
                vec!["unreasoned_allow_attribute".to_string()],
                Vec::new(),
                Vec::new(),
                vec!["unreasoned_allow_attribute".to_string()],
            ]
        );
    }

    /// The editor hears about a refused phrase in any language chock reads, not only in Rust.
    #[test]
    fn a_forbidden_phrase_is_reported_as_the_file_is_written() {
        let listed = [crate::project::config::Forbidden {
            text: "legacy shim".to_string(),
            why: "delete it or name what it does".to_string(),
            ..crate::project::config::Forbidden::default()
        }];
        for (path, src) in [
            ("src/lib.rs", "// a Legacy Shim\n"),
            ("Cargo.toml", "# a Legacy Shim\n"),
        ] {
            let rules = Rules {
                forbidden: listed.to_vec(),
                ..Rules::default()
            };
            assert_eq!(
                Finding::rendered(&faults(path, src, &rules)),
                [format!(
                    "{path}:1: legacy shim: delete it or name what it does"
                )],
                "{path}"
            );
        }
    }

    /// The editor names the file by its absolute path; `except` is written from the project root.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn phrases_come_from_the_project_config_less_those_it_allows_in_that_file() {
        let dir = crate::testdir::make("edited-forbidden");
        let phrases = |root: Option<&std::path::Path>, path: &str| rules_for(root, path).forbidden;
        assert_eq!(phrases(None, "src/lib.rs"), Vec::new());
        assert_eq!(phrases(Some(&dir), &under(&dir, "src/lib.rs")), Vec::new());
        let listed = vec![crate::project::config::Forbidden {
            text: "§".to_string(),
            why: "cite the file".to_string(),
            except: vec!["plans/**".to_string()],
            ..crate::project::config::Forbidden::default()
        }];
        configured(&dir, &["phrases"], |config| {
            config.forbidden = Some(listed.clone());
        });
        assert_eq!(phrases(Some(&dir), &under(&dir, "src/lib.rs")), listed);
        assert_eq!(
            phrases(Some(&dir), &under(&dir, "plans/083.md")),
            Vec::new()
        );
    }

    /// A seam whose `only` names the file does not apply there; one that does not is reported.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_path_used_past_its_seam_is_reported_as_the_file_is_written() {
        let dir = crate::testdir::make("edited-seams");
        let seam = crate::project::config::Seam {
            path: Some("iroh".to_string()),
            only: vec!["src/net/**".to_string()],
            why: "one module talks to the network".to_string(),
            ..crate::project::config::Seam::default()
        };
        configured(&dir, &["seams"], |config| {
            config.seams = Some(vec![seam.clone()]);
        });
        let src = "use iroh::Endpoint;\n";
        let faults_in = |path: &str| {
            let found = faults(
                &under(&dir, path),
                src,
                &rules_for(Some(&dir), &under(&dir, path)),
            );
            found.iter().map(|found| found.line).collect::<Vec<_>>()
        };
        assert_eq!(faults_in("src/lib.rs"), [Some(1)]);
        assert_eq!(faults_in("src/net/api.rs"), Vec::<Option<u32>>::new());
        assert_eq!(faults_in("tests/end.rs"), Vec::<Option<u32>>::new());
        configured(&dir, &[], |config| config.seams = Some(vec![seam.clone()]));
        assert!(faults_in("src/lib.rs").is_empty(), "the gate is off");
    }

    /// The absolute path of `path` under `dir`, as an editor names it.
    fn under(dir: &std::path::Path, path: &str) -> String {
        dir.join(path).to_string_lossy().into_owned()
    }

    /// Writes `held` as the record of `dir`.
    fn put_record(dir: &std::path::Path, held: &crate::run::baseline::Baseline) {
        let path = dir.join(crate::run::baseline::FILE);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, crate::project::document::render(held)).unwrap();
    }

    fn configured(
        dir: &std::path::Path,
        gates: &[&str],
        shape: impl FnOnce(&mut crate::project::config::Config),
    ) {
        let mut config = crate::project::config::Config::of(gates.iter().copied());
        shape(&mut config);
        let path = dir.join(crate::project::config::FILE);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, serde_json::to_string(&config).unwrap()).unwrap();
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn an_edited_file_answers_to_the_project_it_sits_in_not_the_session() {
        let tree = [
            "/r/Cargo.toml",
            "/r/crates/set/Cargo.toml",
            "/r/crates/set/.chock/config.json",
            "/r/crates/set/member/Cargo.toml",
        ];
        let project = |file: &str| {
            project_with(std::path::Path::new(file), &|path| {
                tree.iter().any(|held| std::path::Path::new(held) == path)
            })
        };
        let expected = |dir: &str| Some(std::path::PathBuf::from(dir));
        assert_eq!(project("/r/crates/set/src/a.rs"), expected("/r/crates/set"));
        assert_eq!(
            project("/r/crates/set/member/src/a.rs"),
            expected("/r/crates/set"),
            "a workspace member answers to the root chock was set up in"
        );
        assert_eq!(
            project("/r/src/a.rs"),
            expected("/r"),
            "not set up: its own crate"
        );
        assert_eq!(project("/elsewhere/a.rs"), None);
        assert_eq!(project("/"), None);
        let dir = crate::testdir::make("edited-project");
        configured(&dir, &["slop"], |_| ());
        std::fs::write(dir.join("Cargo.toml"), "[package]\n").unwrap();
        let file = dir.join("src/a.rs").to_string_lossy().into_owned();
        assert_eq!(project_of(&file), Some(dir.to_path_buf()));
    }

    #[test]
    fn findings_are_told_one_to_a_line() {
        let found = faults(
            "src/lib.rs",
            "// one\n// two\n// three\n",
            &Rules::default(),
        );
        let first = found.first().unwrap().render();
        assert_eq!(told(&found), format!("  {first}\n"));
        assert_eq!(told(&[]), "");
    }

    #[test]
    fn the_report_trips_exactly_when_the_file_had_something_to_say() {
        let clean = report(&[]);
        assert_eq!(
            (clean.gate.as_str(), clean.verdict, clean.findings),
            ("edited", crate::run::report::Verdict::Pass, Vec::new())
        );
        let found = faults(
            "src/lib.rs",
            "// one\n// two\n// three\n",
            &Rules::default(),
        );
        let tripped = report(&found);
        assert_eq!(
            (tripped.verdict, tripped.rerun.as_str(), tripped.findings),
            (
                crate::run::report::Verdict::Tripped,
                "chock edited <path>",
                found
            )
        );
    }

    /// A file changed at the very time of the wiring is no edit after it; one changed later is.
    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn a_hook_init_wired_waits_for_the_first_edit_before_it_is_silent() {
        let root = crate::testdir::repo("edited-wired", &[("src/a.rs", "fn a() {}\n")]);
        assert!(!awaiting_edit(&root), "nothing wired");
        note_wiring(&root).unwrap();
        assert_eq!(since_firing(&root), None);
        let wired = std::fs::metadata(root.join(HEARTBEAT))
            .unwrap()
            .modified()
            .unwrap();
        let set = |at: std::time::SystemTime| {
            let file = std::fs::File::options()
                .write(true)
                .open(root.join("src/a.rs"));
            file.unwrap().set_modified(at).unwrap();
        };
        set(wired);
        assert!(awaiting_edit(&root));
        set(wired + std::time::Duration::from_secs(60));
        assert!(!awaiting_edit(&root), "an edit came after the wiring");
        note_firing(&root);
        note_wiring(&root).unwrap();
        assert!(since_firing(&root).is_some(), "a firing stays");
    }

    #[test]
    #[cfg_attr(
        all(miri, target_os = "macos"),
        ignore = "Miri cannot set a file's time on macOS"
    )]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_second_firing_moves_the_record_the_first_one_left() {
        let blocked = crate::testdir::tree("edited-no-heartbeat", &[(".chock", "")]);
        note_firing(&blocked);
        assert!(since_firing(&blocked).is_none(), "{blocked:?}");
        let dir = crate::testdir::make("edited-heartbeat");
        note_firing(&dir);
        let first = std::fs::read_to_string(dir.join(HEARTBEAT)).unwrap();

        // Backdated, so the test need not sleep.
        let path = dir.join(HEARTBEAT);
        let long_ago =
            std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(long_ago)
            .unwrap();
        assert!(since_firing(&dir).unwrap() > std::time::Duration::from_hours(1));

        note_firing(&dir);
        assert!(
            since_firing(&dir).unwrap() < std::time::Duration::from_secs(60),
            "the second firing left the record where the first one put it"
        );
        assert_ne!(
            std::fs::read_to_string(&path).unwrap(),
            first.replace(|c: char| c.is_ascii_digit(), "x"),
            "the contents carry the time, so two firings differ"
        );
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_tree_whose_hook_never_fired_reports_no_firing_at_all() {
        let dir = crate::testdir::make("edited-no-heartbeat");
        assert_eq!(since_firing(&dir), None);
    }

    /// The file is read from the tool's JSON in either spelling of its fields, or from a bare path
    /// piped by any editor; a write chock has no rule for names no file and is no failure.
    #[test]
    fn the_file_a_hook_names_is_read_out_of_its_json_or_its_bare_path() {
        let snake = r#"{"tool_name":"Edit","tool_input":{"file_path":"src/a.rs"}}"#;
        let camel = r#"{"toolName":"Edit","toolInput":{"filePath":"src/a.rs"}}"#;
        let image = r#"{"tool_name":"Write","tool_input":{"file_path":"logo.png"}}"#;
        for (said, want) in [
            (snake, Some("src/a.rs")),
            (camel, Some("src/a.rs")),
            ("src/a.rs\n", Some("src/a.rs")),
            (image, None),
        ] {
            assert_eq!(edited_path(said), Ok(want.map(str::to_string)), "{said}");
        }
    }

    #[test]
    fn a_hook_that_named_no_file_is_refused_rather_than_passing_every_edit() {
        for said in [
            r#"{"tool_name":"Bash"}"#,
            r#"{"tool_input":{"command":"ls"}}"#,
            "not a path at all",
            "",
        ] {
            let err = edited_path(said).unwrap_err();
            assert!(
                err.starts_with("the hook named no file to check"),
                "{said}: {err}"
            );
        }
        // A refusal quotes what the hook said.
        let err = edited_path(r#"{"tool_name":"Bash"}"#).unwrap_err();
        assert!(err.ends_with(r#"was given: {"tool_name":"Bash"}"#), "{err}");
    }

    #[test]
    fn a_file_with_nothing_wrong_in_it_says_nothing() {
        assert_eq!(
            rendered("src/a.rs", "/// One line.\nfn f() -> u8 {\n    1\n}\n"),
            Vec::<String>::new()
        );
    }

    /// The usual cause: an item inserted between a doc comment and its item merges two blocks.
    #[test]
    fn a_comment_block_over_the_limit_is_reported_at_its_first_line() {
        let src = "/// One.\n/// Two.\n/// Three.\nfn f() {}\n";
        assert_eq!(
            rendered("src/a.rs", src),
            ["src/a.rs:1: comment block of 3 lines, over 2"]
        );
    }

    #[test]
    fn a_function_nested_past_the_limit_is_named_with_its_depth() {
        let src = "fn f() {\n if a {\n  if b {\n   if c {\n    if d {\n     g();\n}}}}}\n";
        let found = rendered("src/a.rs", src);
        assert!(
            found.iter().any(|f| f.contains("nested 5 deep")),
            "{found:?}"
        );
    }

    #[test]
    fn a_file_that_does_not_parse_is_its_own_finding() {
        assert_eq!(
            rendered("src/a.rs", "fn f( {\n"),
            ["src/a.rs: does not parse: line 1: cannot parse string into token stream"]
        );
    }

    #[test]
    fn a_file_in_a_language_chock_does_not_know_is_left_alone() {
        assert_eq!(
            rendered("notes.txt", "some text\nmore text\n"),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_comment_block_in_a_manifest_is_read_with_its_own_marker() {
        let src = "# One.\n# Two.\n# Three.\n[package]\n";
        assert_eq!(
            rendered("Cargo.toml", src),
            ["Cargo.toml:1: comment block of 3 lines, over 2"]
        );
    }
}
