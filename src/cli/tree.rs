//! The commands that read a tree or a program chock does not own: no config and no record.

use std::path::PathBuf;
use std::process::ExitCode;

use super::args::split_json;
use super::{VERSION, cannot_run, emit, sweep, usage};
use crate::gates::metrics::lean::report;
use crate::run::report::{Format, Verdict};
use crate::run::{Ctx, baseline::Baseline};
use crate::{copies, oracle, serve, slop};

/// Why a command stopped with no exit code of its own: its words were wrong, or it could not read.
enum Stop {
    Usage(String),
    CannotRun(String),
}

impl From<String> for Stop {
    fn from(why: String) -> Self {
        Self::CannotRun(why)
    }
}

impl Stop {
    /// The exit of the command `name` that stopped.
    fn exit(self, name: &str) -> ExitCode {
        match self {
            Self::Usage(why) => usage(&why, Some(name)),
            Self::CannotRun(why) => cannot_run(&format!("{name}: {why}")),
        }
    }
}

/// Runs the command `name`, which `parse` already knows.
pub(super) fn reads(name: &str, args: &[&str]) -> ExitCode {
    let (rest, format) = split_json(args);
    let done = match name {
        "lean" => lean(&rest, format),
        "oracle" => compare(&rest, format),
        "sweep" | "moved" => proof(name, &rest, format),
        _ => texts(name, &rest, format),
    };
    done.map_or_else(|stop| stop.exit(name), ExitCode::from)
}

/// The commands that read only the text of the files: `copies`, `mcp`, `lsp` and `slop`.
fn texts(name: &str, rest: &[&str], format: Format) -> Result<u8, Stop> {
    match name {
        "copies" => copied(rest, format),
        "mcp" | "lsp" => served(name, rest),
        _ => long_comments(rest, format),
    }
}

/// The directory a command named, or the one chock was started in.
fn dir_or_here(named: Option<&str>) -> Result<PathBuf, String> {
    let dir = match named {
        Some(dir) => PathBuf::from(dir),
        None => crate::project::current_dir()?,
    };
    // outpost: ignore[path-is-dir-follows-symlinks] a link the user names is its directory.
    if dir.is_dir() {
        Ok(dir)
    } else {
        Err(format!("{} is not a directory", dir.display()))
    }
}

/// The one path `rest` may name; naming more is refused with `refusal`.
fn at_most_one<'a>(rest: &[&'a str], refusal: String) -> Result<Option<&'a str>, Stop> {
    (rest.len() < 2)
        .then(|| rest.first().copied())
        .ok_or(Stop::Usage(refusal))
}

/// A report on stdout, as JSON or as text for a person.
fn shown(format: Format, as_json: &str, as_text: &str) {
    if format == Format::Json {
        emit(&format!("{as_json}\n"));
    } else {
        emit(as_text);
    }
}

fn long_comments(rest: &[&str], format: Format) -> Result<u8, Stop> {
    let root = at_most_one(rest, "slop takes at most one path".to_string()).and_then(|path| {
        dir_or_here(path)
            .map_err(|why| Stop::from(format!("{why}; `chock edited PATH` checks one file")))
    })?;
    let hits = slop::scan(&root)?;
    let as_json = slop::render_json(&hits, &root, VERSION);
    shown(format, &as_json, &slop::render(&hits, &root));
    Ok(hits.first().map_or(0, |_| Verdict::Tripped.code()))
}

/// `chock lean`: a report and never a verdict, so it exits zero unless a file did not read.
fn lean(rest: &[&str], format: Format) -> Result<u8, Stop> {
    let (asked, path) = report::asked(rest).map_err(Stop::Usage)?;
    let root = dir_or_here(path)
        .map_err(|why| format!("{why}; lean reads a tree, and `--json` has a row for each file"))?;
    let ctx = Ctx::for_root(root, Baseline::empty(VERSION));
    let found = report::survey(&ctx, asked, VERSION)?;
    let json = serde_json::to_string_pretty(&found).unwrap_or_default();
    shown(format, &json, &found.render());
    found.whole().map_err(Stop::CannotRun)
}

/// `chock copies`: a report, and a verdict only where a part of the lines is too much.
fn copied(rest: &[&str], format: Format) -> Result<u8, Stop> {
    let asked = copies::Asked::read(rest).map_err(Stop::Usage)?;
    let root = dir_or_here(asked.dir)?;
    let found = copies::answer(&root, &asked, typed)?;
    shown(format, &found.json(), &found.text());
    let over = found.is_over(asked.max_percent);
    Ok(if over { Verdict::Tripped.code() } else { 0 })
}

/// `chock mcp` and `chock lsp`: a server on stdin and stdout, until the client leaves.
fn served(name: &str, rest: &[&str]) -> Result<u8, Stop> {
    // `lsp --with PROGRAM ARG...` puts another server behind chock's: the rest is its command.
    let at = rest
        .iter()
        .position(|word| *word == "--with" && name == "lsp");
    let (rest, with) = rest.split_at(at.unwrap_or(rest.len()));
    let root = dir_or_here(at_most_one(
        rest,
        format!("{name} takes at most one directory"),
    )?)?;
    // The bridge reads stdin on a thread of its own, so it is locked only here.
    let input = || std::io::stdin().lock();
    let mut output = std::io::stdout().lock();
    if name == "mcp" {
        serve::mcp(&root, &mut input(), &mut output)?;
        return Ok(0);
    }
    let whole = std::path::absolute(&root);
    let whole = whole.map_err(|why| format!("cannot read {}: {why}", root.display()))?;
    match with.get(1..) {
        Some(behind) => serve::bridged(whole, behind, &mut output)?,
        None => serve::lsp(whole, &mut input(), &mut output)?,
    }
    Ok(0)
}

/// What stdin holds.
fn typed() -> Result<String, String> {
    let mut text = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut text)
        .map_err(|why| format!("cannot read the code from stdin: {why}"))?;
    Ok(text)
}

fn compare(rest: &[&str], format: Format) -> Result<u8, Stop> {
    let asked = oracle::asked(rest).map_err(Stop::Usage)?;
    let found = oracle::run(&asked)?;
    shown(format, &found.render_json(VERSION), &found.render());
    Ok(found.code())
}

/// `chock sweep` and `chock moved`: a report for a person, tripped when code changed or was lost.
fn proof(name: &str, rest: &[&str], format: Format) -> Result<u8, Stop> {
    if format == Format::Json {
        return Err(Stop::Usage(format!("{name} has no `--json` report")));
    }
    let (rev, paths) = sweep::asked(name, rest).map_err(Stop::Usage)?;
    let here = dir_or_here(None)?;
    let (report, tripped) = match name {
        "moved" => sweep::moved(&here, rev, paths)?,
        _ => sweep::sweep(&here, rev, paths)?,
    };
    emit(&report);
    Ok(if tripped { Verdict::Tripped.code() } else { 0 })
}
