//! `chock edited`: the rules that read one file, for an editor's hook or a person.

use std::process::ExitCode;

use super::args::split_json;
use super::{VERSION, cannot_run, emit_to, usage};
use crate::run::report::{Format, Verdict};

/// Checks single files for an edit hook. No baseline and no build: each rule reads only the file.
pub(super) fn run_edited(args: &[&str]) -> ExitCode {
    let (rest, format) = split_json(args);
    let paths = match named(&rest, &mut std::io::stdin()) {
        Ok(paths) if paths.is_empty() => return ExitCode::SUCCESS,
        Ok(paths) => paths,
        Err(code) => return code,
    };
    let caller = if rest.first() == Some(&"--hook") {
        Caller::EditorHook
    } else {
        Caller::Person
    };
    let mut found = Vec::new();
    for path in &paths {
        let root = crate::edited::project_of(path);
        // A hook skips a file outside an adopted project; a call by hand checks it.
        if caller == Caller::EditorHook && !root.as_deref().is_some_and(crate::edited::adopted) {
            continue;
        }
        // Record each firing, so `doctor` can tell "never fired" from "found nothing".
        if let Some(root) = root.as_deref().filter(|root| crate::edited::adopted(root)) {
            crate::edited::note_firing(root);
        }
        let rules = crate::edited::rules_for(root.as_deref(), path);
        // Bytes that are not text, such as a font, hold nothing a rule reads, as in the gates.
        match crate::gates::source::readable(std::path::Path::new(path), path) {
            Ok(src) => found.extend(
                src.iter()
                    .flat_map(|src| crate::edited::faults(path, src, &rules)),
            ),
            // A file the hook named and chock cannot open is the hook's problem, not the file's.
            Err(why) => return cannot_run(&format!("cannot read {why}")),
        }
    }
    answered(&found, format, caller, &mut std::io::stdout().lock())
}

/// Who called `chock edited`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Caller {
    /// The editor's hook, which reads only stderr and exit code 2.
    EditorHook,
    /// A person, or a script that reads stdout.
    Person,
}

/// A hook's findings go to stderr with exit 2, the only output Claude Code gives the model.
#[expect(clippy::print_stderr, reason = "the CLI tells the user on stderr")]
fn answered(
    found: &[crate::run::report::Finding],
    format: Format,
    caller: Caller,
    out: &mut impl std::io::Write,
) -> ExitCode {
    if format == Format::Json {
        let report = crate::run::report::Run::new(VERSION, vec![crate::edited::report(found)]);
        emit_to(out, &format!("{}\n", report.render_json()));
    } else if caller == Caller::EditorHook && !found.is_empty() {
        eprint!("{}", crate::edited::told(found));
        return ExitCode::from(2);
    } else {
        emit_to(out, &crate::edited::told(found));
    }
    if found.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(Verdict::Tripped.code())
    }
}

/// The files to read. `--hook` reads the editor's tool JSON from stdin, so a hook needs no `jq`.
fn named(rest: &[&str], stdin: &mut impl std::io::Read) -> Result<Vec<String>, ExitCode> {
    if rest.first() != Some(&"--hook") {
        return match rest {
            [] => Err(usage(
                "edited takes one or more paths, or --hook",
                Some("edited"),
            )),
            paths => Ok(paths.iter().map(|p| (*p).to_string()).collect()),
        };
    }
    let mut tool_json = String::new();
    if stdin.read_to_string(&mut tool_json).is_err() {
        return Err(cannot_run("cannot read the hook's JSON from stdin"));
    }
    // A write chock has no rule for is not a failure of the write; a hook that named no file is.
    match crate::edited::edited_path(&tool_json) {
        Ok(path) => Ok(path.into_iter().collect()),
        Err(why) => Err(cannot_run(&why)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::report::Finding;

    /// A hook stops with exit 2 when its stdin cannot be read or names no file.
    #[test]
    fn a_hook_reads_the_file_to_check_from_stdin_or_cannot_run() {
        let unread = &mut crate::testdir::Refusing::with(std::io::ErrorKind::InvalidData);
        assert_eq!(named(&[], &mut "".as_bytes()), Err(ExitCode::from(2)));
        assert_eq!(named(&["--hook"], unread), Err(ExitCode::from(2)));
        assert_eq!(
            named(&["--hook"], &mut "{}".as_bytes()),
            Err(ExitCode::from(2))
        );
        let call = r#"{"tool_name":"Edit","tool_input":{"file_path":"src/a.rs"}}"#;
        assert_eq!(
            named(&["--hook"], &mut call.as_bytes()),
            Ok(vec!["src/a.rs".to_string()])
        );
    }

    /// Exit 2 with the findings on stderr is the only answer an editor's hook hands the agent. A
    /// person gets them on stdout, as text or as the JSON of one gate, with exit 1.
    #[test]
    fn a_finding_reaches_the_editor_hook_with_exit_2_and_a_person_on_stdout() {
        let found = [Finding::at("src/a.rs", "a comment block of 3 lines")];
        let answer = |format, caller| {
            let mut out = Vec::new();
            let code = answered(&found, format, caller, &mut out);
            (code, String::from_utf8(out).unwrap())
        };
        assert_eq!(
            answer(Format::Text, Caller::EditorHook),
            (ExitCode::from(2), String::new())
        );
        let (code, text) = answer(Format::Text, Caller::Person);
        assert_eq!(
            (code, text.contains("src/a.rs")),
            (ExitCode::from(1), true),
            "{text}"
        );
        let (code, json) = answer(Format::Json, Caller::Person);
        let read: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(code, ExitCode::from(1));
        assert_eq!(
            read.pointer("/gates/0/findings/0/file").unwrap(),
            "src/a.rs",
            "{json}"
        );
    }
}
