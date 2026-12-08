//! Which files a local `mutest` run mutates. A change to Rust source alone mutates only those
//! files and keeps the record for the rest; CI and a recorded baseline mutate the whole crate.

use crate::gates::tools::miri::Part;
use crate::project::config::Unmutated;
use crate::run::baseline::Series;
use crate::run::report::Finding;
use crate::run::{Ctx, Measurement};

/// The `.rs` files `--mutate` names, each a Rust source mutest mutates, or on a local run with a
/// record those a change to Rust source alone touched; `None` mutates the whole crate.
pub(super) fn of(ctx: &Ctx) -> Result<Option<Vec<String>>, String> {
    let named = by_name(ctx)?;
    if let Some(part) = ctx.scope.part {
        return kept(ctx).and_then(|files| parted(ctx, files, part).map(Some));
    }
    Ok(chosen(ctx, named).map(|files| {
        let kept = files.into_iter();
        kept.filter(|file| !left_out(&ctx.not_mutated, file))
            .map(str::to_string)
            .collect()
    }))
}

/// The files `--mutate` names; else `None`, the whole crate, for CI, `--whole` or a run with no
/// record; else those a change to Rust source alone touched.
fn chosen<'c>(ctx: &'c Ctx, named: &'c [String]) -> Option<Vec<&'c str>> {
    if !named.is_empty() {
        Some(named.iter().map(String::as_str).collect())
    } else if ctx.ci || ctx.whole || !ctx.baseline.has(crate::gates::tools::MUTEST.name) {
        None
    } else {
        ctx.changed().ok().and_then(narrowed)
    }
}

/// The `.rs` files `--mutate` names, or an error for the first that is no Rust source mutest
/// mutates here.
fn by_name(ctx: &Ctx) -> Result<&[String], String> {
    let source = |file: &&String| mutable(file) && ctx.root.join(file.as_str()).is_file();
    match ctx.scope.mutate.iter().find(|file| !source(file)) {
        Some(file) => Err(format!(
            "`--mutate` names {file}, which is no Rust source mutest mutates here"
        )),
        None => Ok(&ctx.scope.mutate),
    }
}

/// The flag for a run of the whole crate: none, or where the project leaves files unmutated, each
/// other Rust source by name, since mutest's filters only name what to mutate.
pub(super) fn whole(ctx: &Ctx) -> Result<Option<String>, String> {
    if ctx.not_mutated.is_empty() {
        return Ok(None);
    }
    let files = kept(ctx)?;
    Ok((!files.is_empty()).then(|| filter(&files)))
}

/// Every Rust source mutest mutates, less the files the project leaves unmutated, each a path
/// mutest's filter can spell.
fn kept(ctx: &Ctx) -> Result<Vec<String>, String> {
    let sources = sources(ctx)?;
    for named in &ctx.not_mutated {
        let path = &named.path;
        if named.why.trim().is_empty() {
            return Err(format!("`not_mutated` leaves out {path} with no `why`"));
        }
        if !sources.contains(path) {
            return Err(format!(
                "`not_mutated` leaves out {path}, which is no Rust source mutest mutates here"
            ));
        }
    }
    let files: Vec<String> = sources
        .into_iter()
        .filter(|file| !left_out(&ctx.not_mutated, file))
        .collect();
    if let Some(file) = files.iter().find(|file| file.contains([':', ','])) {
        return Err(format!(
            "mutest's filter cannot name {file}, so chock cannot leave out the files in \
             `not_mutated` or split the crate into parts"
        ));
    }
    Ok(files)
}

/// The files of `part`, by the time this system's record holds for each, else by its lines.
fn parted(ctx: &Ctx, files: Vec<String>, part: Part) -> Result<Vec<String>, String> {
    let lines = |file: &String| {
        let text = std::fs::read_to_string(ctx.root.join(file)).unwrap_or_default();
        u64::try_from(text.lines().count()).unwrap_or(u64::MAX)
    };
    let name = crate::gates::tools::MUTEST.name;
    let record = crate::run::parts::recorded(&ctx.root, name, crate::run::parts::system(None));
    let sized = files.into_iter().map(|file| (lines(&file), file)).collect();
    record.map(|record| crate::run::parts::of(sized, &record, part))
}

fn left_out(named: &[Unmutated], file: &str) -> bool {
    named.iter().any(|it| it.path == file)
}

/// Every Rust source mutest can mutate, from the root.
fn sources(ctx: &Ctx) -> Result<Vec<String>, String> {
    let files = crate::gates::metrics::prodlines::rust_files(ctx)?.into_iter();
    Ok(files
        .map(|(shown, _)| shown)
        .filter(|shown| mutable(shown))
        .collect())
}

/// A `.rs` file under a `src` directory and in no `tests` one.
fn mutable(path: &str) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    let rust = std::path::Path::new(path)
        .extension()
        .is_some_and(|ext| ext == "rs");
    rust && parts.contains(&"src") && !parts.contains(&"tests")
}

/// The changed `.rs` files under `src`, or `None` for a change that can move a survivor anywhere: a
/// test, a manifest, the toolchain, data the source reads, or a path the filter cannot spell.
fn narrowed(changed: &[String]) -> Option<Vec<&str>> {
    let mut files = Vec::new();
    for path in changed {
        let parts: Vec<&str> = path.split('/').collect();
        if mutable(path) {
            files.push(path.as_str());
        } else if !reaches_no_mutation(path, &parts) {
            return None;
        }
    }
    files
        .iter()
        .all(|file| !file.contains([':', ',']))
        .then_some(files)
}

/// Prose and the repository's own records: no build reads them.
fn reaches_no_mutation(path: &str, parts: &[&str]) -> bool {
    let in_dir = |dir: &str| parts.first() == Some(&dir);
    std::path::Path::new(path)
        .extension()
        .is_some_and(|ext| ext == "md")
        || in_dir(".github")
        || (in_dir(".chock") && path != crate::project::config::FILE)
}

/// mutest's spelling of a mutation filter for each file.
pub(super) fn filter(files: &[String]) -> String {
    let each: Vec<String> = files.iter().map(|file| format!("file:{file}")).collect();
    format!("--filter-mutations={}", each.join(","))
}

/// The record as it stands, for a change that touched no Rust source.
pub(super) fn unchanged(was: Series) -> Measurement {
    Measurement::of(was, vec![note(0)])
}

/// What the run of `files` alone measured, set in the record. Where that run left the verdict to
/// the whole crate, what `whole` measures.
pub(super) fn widened(
    only: Option<Measurement>,
    was: &Series,
    files: &[String],
    whole: impl FnOnce() -> Result<Measurement, String>,
) -> Result<Measurement, String> {
    match only {
        // The record for each file outside `files`, and what this run measured inside them.
        Some(measured) => {
            let mut series = Series::new();
            series.0.extend(
                was.0
                    .iter()
                    .filter(|(key, _)| {
                        // The file in a `file#operator` key.
                        let named = key.rsplit_once('#').map_or(key.as_str(), |(file, _)| file);
                        !files.iter().any(|file| file == named)
                    })
                    .map(|(key, count)| (key.clone(), *count)),
            );
            series.0.extend(measured.series.0);
            let mut findings = measured.findings;
            findings.push(note(files.len()));
            Ok(Measurement::of(series, findings))
        }
        None => whole().map(|mut measured| {
            measured.findings.push(widening(files.len()));
            measured
        }),
    }
}

fn note(files: usize) -> Finding {
    local(&format!(
        "mutated only {files} Rust file(s), from this change, `--mutate` or \
         `--mutest-partition`; every other file keeps its record"
    ))
}

fn widening(files: usize) -> Finding {
    local(&format!(
        "mutated the whole crate, as CI does: the {files} Rust file(s) alone \
         gave more timeouts than the limit allows"
    ))
}

/// A note on what a local run mutated.
fn local(text: &str) -> Finding {
    Finding::at("", text).item("local run")
}

/// A context at `root` whose mutest record is `was`, if any, where `changed` moved.
#[cfg(test)]
pub(super) fn changed_at(
    root: std::path::PathBuf,
    was: Option<Series>,
    changed: Vec<String>,
) -> Ctx {
    let mut baseline = crate::run::baseline::Baseline::empty("0.1.0");
    if let Some(was) = was {
        baseline.set(crate::gates::tools::MUTEST.name, was);
    }
    Ctx {
        changed: std::sync::Arc::new(std::sync::OnceLock::from(Ok(changed))),
        ..Ctx::for_root(root, baseline)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gates::testing::assert_rendered;

    fn paths(all: &[&str]) -> Vec<String> {
        all.iter().map(ToString::to_string).collect()
    }

    /// A partition mutates its part of every source, less the files the project leaves out.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_partition_mutates_its_part_of_every_source_the_project_mutates() {
        let lines = |n: usize| "fn f() {}\n".repeat(n);
        let root = crate::testdir::tree(
            "mutest-partition",
            &[
                ("src/a.rs", &lines(30)),
                ("src/b.rs", &lines(20)),
                ("src/c.rs", &lines(10)),
                ("tests/t.rs", &lines(50)),
            ],
        );
        let mut ctx = Ctx::at(&root);
        ctx.not_mutated = vec![unmutated("src/b.rs", "generated")];
        let part = |index| {
            let mut ctx = ctx.clone();
            ctx.scope.part = Some(Part { index, of: 2 });
            of(&ctx)
        };
        assert_eq!(part(1), Ok(Some(paths(&["src/a.rs"]))));
        assert_eq!(part(2), Ok(Some(paths(&["src/c.rs"]))));
        // A record where the short file takes longer turns the cut around. Mutant: lines alone.
        let times = r#"{"src/a.rs": 10, "src/c.rs": 1000}"#;
        let record = format!(r#"{{"mutest": {{"{}": {times}}}}}"#, std::env::consts::OS);
        crate::testdir::put(&root, &[(crate::run::parts::FILE, &record)]);
        assert_eq!(part(1), Ok(Some(paths(&["src/c.rs"]))));
        assert_eq!(part(2), Ok(Some(paths(&["src/a.rs"]))));
    }

    #[test]
    fn a_change_to_source_alone_mutates_only_the_files_it_touched() {
        let changed = paths(&[
            "src/a.rs",
            "crates/b/src/c.rs",
            "README.md",
            ".chock/baseline.json",
        ]);
        assert_eq!(
            narrowed(&changed),
            Some(vec!["src/a.rs", "crates/b/src/c.rs"])
        );
        assert_eq!(narrowed(&paths(&["docs/notes.md"])), Some(Vec::new()));
    }

    #[test]
    fn a_change_that_can_move_any_survivor_mutates_the_whole_crate() {
        for touched in [
            "tests/cli.rs",
            "src/tests/a.rs",
            "build.rs",
            "Cargo.toml",
            "Cargo.lock",
            "rust-toolchain.toml",
            ".cargo/config.toml",
            ".chock/config.json",
            "data/quality-bar.json",
            "src/a:b.rs",
            "src/a,b.rs",
        ] {
            assert_eq!(narrowed(&paths(&["src/a.rs", touched])), None, "{touched}");
        }
    }

    /// CI, a whole run and a run without a record each mutate the whole crate on their own.
    #[test]
    fn ci_a_whole_run_or_a_missing_record_each_mutate_the_whole_crate() {
        let ctx = |in_ci: bool, whole: bool, recorded: bool| {
            let was = recorded.then(|| Series::of(&[("src/a.rs#eq_op_invert", 1)]));
            let root = std::path::PathBuf::from(".");
            Ctx {
                ci: in_ci,
                whole,
                ..changed_at(root, was, paths(&["src/a.rs"]))
            }
        };
        assert_eq!(of(&ctx(false, false, true)), Ok(Some(paths(&["src/a.rs"]))));
        for (in_ci, whole, recorded) in [
            (true, false, true),
            (false, true, true),
            (false, false, false),
        ] {
            assert_eq!(
                of(&ctx(in_ci, whole, recorded)),
                Ok(None),
                "{in_ci} {whole} {recorded}"
            );
        }
    }

    fn unmutated(path: &str, why: &str) -> Unmutated {
        Unmutated {
            path: path.into(),
            why: why.into(),
        }
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_file_left_unmutated_is_named_out_of_the_whole_crate_and_out_of_a_change() {
        let root = crate::testdir::tree(
            "mutest-not-mutated",
            &[
                ("src/lib.rs", ""),
                ("src/generated.rs", ""),
                ("src/a,b.rs", ""),
                ("crates/b/src/c.rs", ""),
                ("tests/cli.rs", ""),
                ("README.md", ""),
            ],
        );
        let changed = paths(&["src/generated.rs", "src/lib.rs"]);
        let mut ctx = changed_at(root.to_path_buf(), Some(Series::of(&[])), changed);
        assert_eq!(whole(&ctx), Ok(None));
        assert_eq!(
            of(&ctx),
            Ok(Some(paths(&["src/generated.rs", "src/lib.rs"])))
        );
        ctx.not_mutated = vec![unmutated("src/generated.rs", "written by build.rs")];
        let comma = "mutest's filter cannot name src/a,b.rs, so chock cannot leave out the files \
                     in `not_mutated` or split the crate into parts";
        assert_eq!(whole(&ctx), Err(comma.to_string()));
        assert_eq!(of(&ctx), Ok(Some(paths(&["src/lib.rs"]))));
        ctx.scope.mutate = paths(&["crates/b/src/c.rs", "src/generated.rs"]);
        assert_eq!(of(&ctx), Ok(Some(paths(&["crates/b/src/c.rs"]))));
        ctx.scope.mutate = paths(&["src/gone.rs"]);
        let gone = "`--mutate` names src/gone.rs, which is no Rust source mutest mutates here";
        assert_eq!(of(&ctx), Err(gone.to_string()));
        ctx.scope.mutate = paths(&["tests/cli.rs"]);
        assert!(of(&ctx).is_err());
        ctx.scope.mutate = Vec::new();
        ctx.not_mutated
            .push(unmutated("src/a,b.rs", "a name the filter cannot spell"));
        let named = "--filter-mutations=file:crates/b/src/c.rs,file:src/lib.rs";
        assert_eq!(whole(&ctx), Ok(Some(named.to_string())));
        ctx.not_mutated = vec![unmutated("src/generated.rs", " ")];
        let bare = "`not_mutated` leaves out src/generated.rs with no `why`";
        assert_eq!(whole(&ctx), Err(bare.to_string()));
        ctx.not_mutated = vec![unmutated("tests/cli.rs", "a test")];
        let absent = "`not_mutated` leaves out tests/cli.rs, which is no Rust source mutest \
                      mutates here";
        assert_eq!(whole(&ctx), Err(absent.to_string()));
    }

    #[test]
    fn each_file_is_one_filter_in_one_flag() {
        assert_eq!(
            filter(&paths(&["src/a.rs", "src/b.rs"])),
            "--filter-mutations=file:src/a.rs,file:src/b.rs"
        );
    }

    /// The files mutated alone take the new counts and the rest keep the record; files that
    /// cannot be judged alone give way to the whole crate.
    #[test]
    fn files_that_cannot_be_judged_alone_give_way_to_the_whole_crate() {
        let kept = ("src/a.rs#eq_op_invert", 2);
        let was = Series::of(&[kept]);
        let files = paths(&["src/b.rs", "src/c.rs"]);
        let measuring = |key: &str| Measurement::of(Series::of(&[(key, 1)]), Vec::new());
        let all = || Ok(measuring("src/z.rs#eq_op_invert"));
        let negated = Series::of(&[kept, ("src/b.rs#bool_expr_negate", 1)]);
        let cases = [
            (&negated, paths(&["src/b.rs"]), 1),
            (&was, files.clone(), 2),
        ];
        for (record, mutated, count) in cases {
            let only = Some(measuring("src/b.rs#eq_op_invert"));
            let alone = widened(only, record, &mutated, all).unwrap();
            let merged = Series::of(&[kept, ("src/b.rs#eq_op_invert", 1)]);
            assert_eq!(alone.series, merged, "{mutated:?}");
            assert_eq!(alone.findings, [note(count)], "{mutated:?}");
            assert_eq!(unchanged(record.clone()).series, *record);
        }
        let whole = widened(None, &was, &files, all).unwrap();
        assert_eq!(whole.series, Series::of(&[("src/z.rs#eq_op_invert", 1)]));
        assert_rendered(
            &whole.findings,
            &[
                "local run: mutated the whole crate, as CI does: the 2 Rust file(s) alone gave \
               more timeouts than the limit allows",
            ],
        );
        let refused = widened(None, &was, &files, || Err("mutest gave up".to_string()));
        assert_eq!(
            refused.map(|read| read.series),
            Err("mutest gave up".to_string())
        );
    }
}
