//! What `init` sets up for coding agents: an editor hook that runs chock on every edit, and a
//! contract file saying how to read its answers.

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use crate::setup::init::{Error, held_or_empty, install_file, unwritable};

/// Adds chock's hook to `.claude/settings.json`, merged into any settings already there.
/// # Errors
/// When the heartbeat or the settings file cannot be written.
pub fn install_editor_hook(root: &Path) -> Result<String, Error> {
    let heartbeat = root.join(crate::edited::HEARTBEAT);
    crate::edited::note_wiring(root).map_err(|e| unwritable(&heartbeat, &e))?;
    let dir = root.join(".claude");
    let path = dir.join("settings.json");
    let merged = match planned(&path) {
        Hook::Already => return Ok(String::new()),
        Hook::Unreadable => {
            return Ok(
                "  note      .claude/settings.json is not JSON chock can read, so the editor \
                 hook was not added\n"
                    .to_string(),
            );
        }
        Hook::Merged(merged) => merged,
    };
    fs::create_dir_all(&dir).map_err(|e| unwritable(&dir, &e))?;
    crate::project::document::write(&path, &merged).map_err(|e| unwritable(&path, &e))?;
    Ok("  editor    .claude/settings.json runs chock on every edit\n  note      an editor session \
        already open may not fire it until it reloads\n"
        .to_string())
}

/// The outcome of adding the editor hook.
enum Hook {
    Merged(String),
    Already,
    Unreadable,
}

/// What the hook runs. `--hook` reads the editor's own JSON from stdin, so this needs no `jq`.
pub const ON_EDIT: &str = "chock edited --hook";

/// The outcome for the settings file at `path`. Only a missing file reads as empty, so an
/// unreadable one is never overwritten.
fn planned(path: &Path) -> Hook {
    match held_or_empty(path) {
        Ok(existing) => merge_editor_hook(&existing),
        Err(_) => Hook::Unreadable,
    }
}

/// Adds the `PostToolUse` entry to the settings text; settings it cannot read are left alone.
fn merge_editor_hook(existing: &str) -> Hook {
    if existing.contains(ON_EDIT) {
        return Hook::Already;
    }
    let mut settings: serde_json::Value = if existing.trim().is_empty() {
        serde_json::json!({})
    } else {
        match serde_json::from_str(existing) {
            Ok(parsed) => parsed,
            Err(_) => return Hook::Unreadable,
        }
    };
    let entry = serde_json::json!({
        "matcher": "Write|Edit",
        "hooks": [{ "type": "command", "command": ON_EDIT }],
    });
    let on_write = settings
        .as_object_mut()
        .map(|root| root.entry("hooks").or_insert_with(|| serde_json::json!({})))
        .and_then(serde_json::Value::as_object_mut)
        .map(|hooks| {
            hooks
                .entry("PostToolUse")
                .or_insert_with(|| serde_json::json!([]))
        })
        .and_then(serde_json::Value::as_array_mut);
    let Some(on_write) = on_write else {
        return Hook::Unreadable;
    };
    on_write.push(entry);
    // A JSON value always prints, so `Unreadable` here is only the type's other answer.
    serde_json::to_string_pretty(&settings)
        .map_or(Hook::Unreadable, |text| Hook::Merged(format!("{text}\n")))
}

/// How agents should call and read chock. Host instruction files point here instead of copying it.
const AGENT_FILE: &str = ".chock/agents.md";

const AGENT_CONTRACT: &str = include_str!("../../docs/agents.md");

/// The instruction files agent hosts read. Only those the project already has gain the pointer.
const HOST_FILES: [&str; 5] = [
    "AGENTS.md",
    "CLAUDE.md",
    "GEMINI.md",
    ".github/copilot-instructions.md",
    ".cursor/rules/chock.mdc",
];

/// The line added to each host file.
fn pointer() -> String {
    format!("Quality gates: read {AGENT_FILE} before running or reading chock.")
}

/// Whether a host file lacks the pointer. Matches the path, not the line, so a reworded one counts.
fn needs_pointer(held: &str) -> bool {
    !held.contains(AGENT_FILE)
}

/// The contract file's line of the report. A contract chock wrote is replaced by this version's;
/// any other file under that name, and a symlink, is kept as `install_file` keeps it.
fn refreshed(root: &Path) -> Result<String, Error> {
    let path = root.join(AGENT_FILE);
    let held = held_or_empty(&path)?;
    // A held contract is one chock wrote when it opens with the heading chock's contract has.
    let is_chocks = held.lines().next() == AGENT_CONTRACT.lines().next();
    if held == AGENT_CONTRACT || !is_chocks || path.is_symlink() {
        return Ok(install_file(root, AGENT_FILE, AGENT_CONTRACT)?.to_string());
    }
    crate::project::document::write(&path, AGENT_CONTRACT).map_err(|e| unwritable(&path, &e))?;
    Ok(format!("  updated   {AGENT_FILE} to this version of chock"))
}

/// Writes the agent contract and appends a pointer to it in each host file the project has.
/// # Errors
/// When the contract cannot be read or written, or a host file cannot be written.
pub fn write_agent_contract(root: &Path) -> Result<String, Error> {
    let mut report = format!("{}\n", refreshed(root)?);
    let mut pointed = Vec::new();
    for name in HOST_FILES {
        let path = root.join(name);
        let Ok(held) = fs::read_to_string(&path) else {
            continue;
        };
        if !needs_pointer(&held) {
            continue;
        }
        let parted = if held.ends_with('\n') { "" } else { "\n" };
        let grown = format!("{held}{parted}\n{}\n", pointer());
        crate::project::document::write(&path, &grown).map_err(|e| unwritable(&path, &e))?;
        pointed.push(name);
    }
    if !pointed.is_empty() {
        let _ = writeln!(
            report,
            "  agent     {} point at {AGENT_FILE}",
            pointed.join(", ")
        );
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn merged(existing: &str) -> String {
        match merge_editor_hook(existing) {
            Hook::Merged(text) => text,
            Hook::Already => panic!("the hook was already there"),
            Hook::Unreadable => panic!("the settings could not be read"),
        }
    }

    /// This repository keeps the contract `chock init --local` writes, so a clone of it stays clean.
    #[test]
    fn this_repository_holds_the_contract_this_chock_writes() {
        assert_eq!(
            include_str!("../../.chock/agents.md"),
            AGENT_CONTRACT,
            "copy docs/agents.md to .chock/agents.md"
        );
    }

    #[test]
    fn the_editor_hook_is_added_to_settings_that_were_not_there() {
        let written = merged("");
        assert!(written.contains(ON_EDIT), "{written}");
        assert!(written.contains("Write|Edit"), "{written}");
    }

    #[test]
    fn settings_that_are_already_there_keep_what_they_hold() {
        let theirs = r#"{"model":"opus","hooks":{"PostToolUse":[{"matcher":"Bash","hooks":[]}]}}"#;
        let written = merged(theirs);
        assert!(written.contains("\"model\""), "{written}");
        assert!(written.contains("\"Bash\""), "{written}");
        assert!(written.contains(ON_EDIT), "{written}");
    }

    #[test]
    fn running_init_twice_adds_the_hook_once() {
        let once = merged("");
        assert!(matches!(merge_editor_hook(&once), Hook::Already));
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn settings_chock_cannot_read_are_left_untouched_and_reported() {
        for unreadable in ["{not json", "[1]", r#"{"hooks":{"PostToolUse":{}}}"#] {
            let read = merge_editor_hook(unreadable);
            assert!(matches!(read, Hook::Unreadable), "{unreadable}");
        }
        let settings = [(".claude/settings.json", "{not json")];
        let dir = crate::testdir::tree("init-editor-unreadable", &settings);
        let said = install_editor_hook(&dir).unwrap();
        assert!(said.contains("not JSON chock can read"), "{said}");
        assert_eq!(text(&dir, ".claude/settings.json"), "{not json");
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn settings_that_are_not_utf8_are_left_byte_for_byte_and_absent_ones_are_created() {
        let dir = crate::testdir::tree("init-editor-not-utf8", &[(".claude/settings.json", "")]);
        let path = dir.join(".claude/settings.json");
        let theirs = [b'{', 0xff, b'}'];
        fs::write(&path, theirs).unwrap();
        let said = install_editor_hook(&dir).unwrap();
        assert!(said.contains("not JSON chock can read"), "{said}");
        assert_eq!(fs::read(&path).unwrap(), theirs);
        fs::remove_file(&path).unwrap();
        install_editor_hook(&dir).unwrap();
        let written = text(&dir, ".claude/settings.json");
        assert!(written.contains(ON_EDIT), "{written}");
        let heard = fs::read(dir.join(crate::edited::HEARTBEAT)).unwrap();
        assert!(heard.is_empty(), "wired, and no edit answered yet");
    }

    /// A tree that holds `files` once the agent contract is written into it, and what that said.
    fn contracted(name: &str, files: &[(&str, &str)]) -> (crate::testdir::Scratch, String) {
        let dir = crate::testdir::tree(name, files);
        let report = write_agent_contract(&dir).unwrap();
        (dir, report)
    }

    /// The text of the file `name` under `dir`.
    fn text(dir: &Path, name: &str) -> String {
        fs::read_to_string(dir.join(name)).unwrap()
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn the_contract_an_agent_needs_is_written_where_it_will_be_read() {
        let held = text(&contracted("init-agents", &[]).0, AGENT_FILE);
        assert!(held.contains("`cannot_run` is not a pass"), "{held}");
        assert!(
            held.contains("Never move a baseline to make a gate pass"),
            "{held}"
        );
    }

    /// A host file the project keeps gets the pointer once, on its own line after exactly one
    /// blank line, whether or not it ended in a newline. One it does not keep is not created.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_host_file_the_project_keeps_gains_the_pointer_once_on_its_own_line() {
        for (host, before) in [
            ("CLAUDE.md", "# house rules\n"),
            ("CLAUDE.md", "# house rules"),
            ("AGENTS.md", "# house rules\n"),
        ] {
            let (dir, _) = contracted("init-agents-pointer", &[(host, before)]);
            let once = text(&dir, host);
            assert!(once.starts_with("# house rules\n"), "{once}");
            assert!(once.contains(AGENT_FILE), "{once}");
            let pointed = format!("# house rules\n\n{}\n", pointer());
            assert_eq!(once, pointed, "{host} held {before:?}");
            assert!(!dir.join("GEMINI.md").exists());
            write_agent_contract(&dir).unwrap();
            assert_eq!(
                text(&dir, host),
                once,
                "a second run adds no second pointer"
            );
        }
        let pointed = format!("{}\n", pointer());
        let files = [("AGENTS.md", pointed.as_str()), ("CLAUDE.md", "# rules\n")];
        let (dir, _) = contracted("init-agents-pointer-after", &files);
        assert!(text(&dir, "CLAUDE.md").contains(AGENT_FILE));
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_contract_from_an_older_chock_is_replaced_and_no_copy_lands_beside_it() {
        let heading = AGENT_CONTRACT.lines().next().unwrap();
        let older = format!("{heading}\n\nan older text\n");
        let (dir, report) = contracted("init-agents-older", &[(AGENT_FILE, &older)]);
        assert_eq!(
            report,
            format!("  updated   {AGENT_FILE} to this version of chock\n")
        );
        assert_eq!(text(&dir, AGENT_FILE), AGENT_CONTRACT);
        assert!(!dir.join(".chock/agents.md.chock").exists());
        let again = write_agent_contract(&dir).unwrap();
        assert_eq!(again, format!("  unchanged {AGENT_FILE}\n"));
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_file_the_project_wrote_under_the_contract_name_is_kept() {
        let (dir, report) = contracted("init-agents-theirs", &[(AGENT_FILE, "# our own notes\n")]);
        assert!(report.starts_with("  conflict  "), "{report}");
        assert_eq!(text(&dir, AGENT_FILE), "# our own notes\n");
    }

    #[cfg(unix)]
    #[test]
    fn a_contract_behind_a_symlink_is_not_written_through() {
        let heading = AGENT_CONTRACT.lines().next().unwrap();
        let older = format!("{heading}\nolder\n");
        let dir = crate::testdir::tree("init-agents-link", &[("elsewhere.md", &older)]);
        fs::create_dir_all(dir.join(".chock")).unwrap();
        std::os::unix::fs::symlink(dir.join("elsewhere.md"), dir.join(AGENT_FILE)).unwrap();
        write_agent_contract(&dir).unwrap();
        assert_eq!(text(&dir, "elsewhere.md"), older);
    }

    #[test]
    fn a_project_that_reworded_the_pointer_is_left_alone() {
        assert!(!needs_pointer("see .chock/agents.md for the gates"));
        assert!(needs_pointer("# house rules\n"));
    }
}
