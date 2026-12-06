//! The setup scripts of the project's nextest profile. nextest runs them before its tests and
//! mutest does not, so chock runs each once before mutest's reference run.

use std::path::Path;

use crate::exec;
use crate::project::toml::{Doc, Value};

/// Where nextest reads the settings of a workspace.
const CONFIG: &str = ".config/nextest.toml";

/// The variable that names the file a script writes `KEY=VALUE` lines to, for the tests.
const EXPORTS: &str = "NEXTEST_ENV";

/// One setup script, as its definition gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Script {
    /// The name the rules give it.
    pub(super) name: String,
    /// The program, then its arguments.
    words: Vec<String>,
    /// The variables its definition sets.
    env: Vec<(String, String)>,
}

/// Each script a rule of `profile` or of `default` names, once, in the order the file defines
/// them, as nextest runs them. A rule's filter and platform are not read: its scripts all run.
/// # Errors
/// When the settings cannot be read, or a rule names a script they do not define.
pub(super) fn named(tree: &Path, target: &Path, profile: &str) -> Result<Vec<Script>, String> {
    let text = std::fs::read_to_string(tree.join(CONFIG)).unwrap_or_default();
    if !text.contains("setup") {
        return Ok(Vec::new());
    }
    let mut doc =
        crate::project::toml::parse(&text, |_| false).map_err(|why| format!("{CONFIG}: {why}"))?;
    let mut found = Vec::new();
    for name in rules(&doc, profile) {
        let Some((line, at)) = defined(&doc, &name) else {
            return Err(format!(
                "a rule of the nextest profile `{profile}` names the setup script `{name}`, which \
                 {CONFIG} does not define"
            ));
        };
        let words = command(&doc, &at, tree, target)?;
        let inner = format!("{at}.command.env.");
        let set = doc.keys.extract_if(.., |key, _| key.starts_with(&inner));
        let env = set.filter_map(|(mut key, (value, _))| {
            let Value::Text(value) = value else {
                return None;
            };
            Some((key.split_off(inner.len()), value))
        });
        let env = env.collect();
        found.push((line, Script { name, words, env }));
    }
    found.sort_by_key(|(line, _)| *line);
    Ok(found.into_iter().map(|(_, script)| script).collect())
}

/// The names the rules of `profile` give, then those of `default`, each once.
fn rules(doc: &Doc, profile: &str) -> Vec<String> {
    let mut names: Vec<&str> = Vec::new();
    for profile in [profile, "default"] {
        let tables = (0..).map(|at| format!("profile.{profile}.scripts[{at}]"));
        for rule in tables.take_while(|rule| doc.tables.contains_key(rule)) {
            let setup = match doc.get(&format!("{rule}.setup")) {
                Some(Value::Text(name)) => std::slice::from_ref(name),
                Some(Value::List(names)) => names.as_slice(),
                _ => &[],
            };
            names.extend(setup.iter().map(String::as_str));
        }
    }
    let mut seen = std::collections::BTreeSet::new();
    let first = names.into_iter().filter(|name| seen.insert(*name));
    first.map(String::from).collect()
}

/// The line that defines script `name` and the path of its definition: `scripts.setup.<name>`,
/// or `script.<name>` as nextest before 0.9.98 wrote it.
fn defined(doc: &Doc, name: &str) -> Option<(u32, String)> {
    [format!("scripts.setup.{name}"), format!("script.{name}")]
        .into_iter()
        .find_map(|at| {
            let inner = format!("{at}.");
            let keys = doc.keys.iter().filter(|(key, _)| key.starts_with(&inner));
            let lines = keys
                .map(|(_, (_, line))| *line)
                .chain(doc.tables.get(&at).copied());
            Some((lines.min()?, at))
        })
}

/// The program and arguments of the script defined at `at`: a line split as a Unix shell splits
/// it, or a list. `relative-to` puts the target directory or the root before a relative program.
fn command(doc: &Doc, at: &str, root: &Path, target: &Path) -> Result<Vec<String>, String> {
    let given = doc.get(&format!("{at}.command"));
    let given = given.or_else(|| doc.get(&format!("{at}.command.command-line")));
    let mut words = match given {
        Some(Value::Text(line)) => words(line)?,
        Some(Value::List(words)) => words.clone(),
        _ => Vec::new(),
    };
    let base = match doc.text(&format!("{at}.command.relative-to")) {
        Some("target") => Some(target),
        Some("workspace-root") => Some(root),
        _ => None,
    };
    let Some(program) = words.first_mut() else {
        return Err(format!(
            "the nextest setup script at `{at}` in {CONFIG} gives no command"
        ));
    };
    if let Some(base) = base.filter(|_| Path::new(program.as_str()).is_relative()) {
        *program = base.join(program.as_str()).display().to_string();
    }
    Ok(words)
}

/// `line` split as a Unix shell splits it, with nothing expanded: blanks part the words, quotes
/// join them, and a backslash keeps the character after it.
/// # Errors
/// When a quote is never closed.
pub(super) fn words(line: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut chars = line.chars();
    while let Some(next) = chars.next() {
        match next {
            ' ' | '\t' | '\n' => words.extend(word.take()),
            '\'' | '"' => quoted(&mut chars, next, word.get_or_insert_default())
                .ok_or_else(|| format!("the command `{line}` opens a quote it never closes"))?,
            '\\' => word.get_or_insert_default().extend(chars.next()),
            other => word.get_or_insert_default().push(other),
        }
    }
    words.extend(word);
    Ok(words)
}

/// The rest of a quoted part, up to `quote`, onto `word`. In double quotes a backslash keeps a
/// quote, a backslash, `$` or a backtick; in single quotes it is itself. `None` if never closed.
fn quoted(chars: &mut std::str::Chars<'_>, quote: char, word: &mut String) -> Option<()> {
    loop {
        match (chars.next()?, quote) {
            (closing, _) if closing == quote => return Some(()),
            ('\\', '"') => {
                let kept = chars.next()?;
                let plain = !matches!(kept, '"' | '\\' | '$' | '`');
                word.extend(plain.then_some('\\'));
                word.push(kept);
            }
            (other, _) => word.push(other),
        }
    }
}

/// Runs each of `scripts` in `tree` with `env`, as nextest would, and gives the variables they
/// wrote to `NEXTEST_ENV` for the tests. `file` is where each writes them.
/// # Errors
/// When a script cannot start or exits with any code but 0: it names the script.
pub(super) fn ran(
    scripts: &[Script],
    tree: &Path,
    env: &[(String, String)],
    file: &Path,
) -> Result<Vec<(String, String)>, String> {
    let mut exported = Vec::new();
    for script in scripts {
        let name = &script.name;
        std::fs::File::create(file).map_err(|e| format!("cannot make {}: {e}", file.display()))?;
        let shown = file.display().to_string();
        let given = [(EXPORTS.to_string(), shown)]
            .into_iter()
            .chain(script.env.iter().cloned());
        let pairs: Vec<(String, String)> = env.iter().cloned().chain(given).collect();
        let (program, args) = script.words.split_first().unwrap_or((&script.name, &[]));
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let out = exec::run_env(program, &args, tree, &exec::borrowed(&pairs))
            .map_err(|error| format!("the nextest setup script `{name}` could not run: {error}"))?;
        if !out.success() {
            return Err(format!(
                "the nextest setup script `{name}` ({}) failed, so mutest's reference run would \
                 miss what it makes: {}",
                script.words.join(" "),
                out.failure_details()
            ));
        }
        exported.extend(exports(&std::fs::read_to_string(file).unwrap_or_default()));
    }
    if !scripts.is_empty() {
        std::fs::remove_file(file).map_err(|e| format!("cannot remove {}: {e}", file.display()))?;
    }
    Ok(exported)
}

/// What a script wrote to its `NEXTEST_ENV` file: a `KEY=VALUE` on each line. nextest keeps the
/// names that start with `NEXTEST` for itself.
fn exports(text: &str) -> Vec<(String, String)> {
    let pairs = text.lines().filter_map(|line| line.split_once('='));
    let kept = pairs.filter(|(key, _)| !key.is_empty() && !key.starts_with("NEXTEST"));
    kept.map(|(key, value)| (key.to_string(), value.to_string()))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{Script, exports, named, ran, words};
    use crate::testdir::{make, tree};

    const SETTINGS: &str = r#"experimental = ["setup-scripts"]

[script.old]
command = "old.sh"

[scripts.setup.built]
command = { command-line = "debug/make 'a b'", relative-to = "target", env = { MADE = "1", N = 2 } }

[scripts.setup.listed]
command = ["sh", "-c", "exit 0"]

[scripts.setup.unused]
command = "unused"

[[profile.ci.scripts]]
filter = 'all()'
setup = ['listed', 'built', 'listed']

[[profile.ci.scripts]]
run-wrapper = 'unused'

[[profile.default.scripts]]
platform = { host = "cfg(unix)" }
setup = 'old'

[[profile.default.scripts]]
setup = 'listed'
"#;

    fn scripts(settings: &str, profile: &str) -> Result<Vec<Script>, String> {
        let root = tree("nextest-scripts", &[(".config/nextest.toml", settings)]);
        named(&root, Path::new("/t"), profile)
    }

    fn names(found: &[Script]) -> Vec<&str> {
        found.iter().map(|script| script.name.as_str()).collect()
    }

    /// The scripts of a profile and of `default`, each once and in the order the file defines them.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn each_script_a_rule_names_runs_once_in_the_order_the_file_defines_them() {
        let found = scripts(SETTINGS, "ci").unwrap();
        assert_eq!(names(&found), ["old", "built", "listed"]);
        let built = found.get(1).unwrap();
        let program = Path::new("/t").join("debug/make").display().to_string();
        assert_eq!(built.words, [program.as_str(), "a b"]);
        assert_eq!(built.env, [("MADE".to_string(), "1".to_string())]);
        let default = scripts(SETTINGS, "default").unwrap();
        assert_eq!(names(&default), ["old", "listed"]);
        assert_eq!(
            scripts("[profile.default]\nretries = 2\n", "default"),
            Ok(Vec::new())
        );
        let missing =
            scripts("[[profile.default.scripts]]\nsetup = 'gone'\n", "default").unwrap_err();
        assert!(missing.contains("script `gone`, which"), "{missing}");
        let rooted = "[scripts.setup.a]\ncommand = { command-line = 'bin/a', relative-to = \"workspace-root\" }\n\
                      [[profile.default.scripts]]\nsetup = 'a'\n";
        let tree = crate::testdir::tree("nextest-rooted", &[(".config/nextest.toml", rooted)]);
        let program = tree.join("bin/a").display().to_string();
        let found = super::named(&tree, Path::new("/t"), "default").unwrap();
        assert_eq!(found.first().unwrap().words, [program]);
        let bare = scripts(
            "[scripts.setup.a]\n[[profile.default.scripts]]\nsetup = 'a'\n",
            "default",
        );
        assert!(bare.unwrap_err().contains("gives no command"));
        let broken = scripts("[[profile.default.scripts]\nsetup = 'a'\n", "default").unwrap_err();
        assert!(
            broken.starts_with(".config/nextest.toml: line "),
            "{broken}"
        );
        assert!(
            broken.ends_with("a table header with no closing bracket"),
            "{broken}"
        );
    }

    #[test]
    fn a_command_line_is_split_as_a_shell_splits_it_with_nothing_expanded() {
        let split = words(r#"cargo run -p 'x y' -- "a \"b\" \n $HOME" c\ d"#).unwrap();
        assert_eq!(split.join("|"), r#"cargo|run|-p|x y|--|a "b" \n $HOME|c d"#);
        assert_eq!(words("  "), Ok(Vec::new()));
        assert_eq!(words("''"), Ok(vec![String::new()]));
        assert!(words("a 'b").unwrap_err().contains("never closes"));
    }

    #[test]
    fn a_script_exports_each_key_and_value_but_those_nextest_keeps() {
        let text = "A=1\nB=x=y\nNEXTEST_RUN_ID=2\n=3\nnone\n";
        let pairs =
            [("A", "1"), ("B", "x=y")].map(|(key, value)| (key.to_string(), value.to_string()));
        assert_eq!(exports(text), pairs);
    }

    /// A program for each system that adds a line to the file `NEXTEST_ENV` names, or exits 3.
    fn shell(line: &str) -> Vec<String> {
        let words = if cfg!(windows) {
            ["cmd", "/C", line]
        } else {
            ["sh", "-c", line]
        };
        words.map(String::from).to_vec()
    }

    /// The tests get what each script exported; a script that fails stops the run and is named.
    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn a_script_gives_the_tests_what_it_exports_and_one_that_fails_is_named() {
        let dir = make("nextest-ran");
        let file = dir.join("env");
        let export = if cfg!(windows) {
            "echo MADE=1>>%NEXTEST_ENV%"
        } else {
            "echo MADE=1 >> \"$NEXTEST_ENV\""
        };
        let script = |name: &str, words| Script {
            name: name.into(),
            words,
            env: Vec::new(),
        };
        let made = [script("made", shell(export))];
        assert_eq!(
            ran(&made, &dir, &[], &file),
            Ok(vec![("MADE".to_string(), "1".to_string())])
        );
        assert!(!file.exists());
        let failed = [
            script("made", shell(export)),
            script("broken", shell("exit 3")),
        ];
        let said = ran(&failed, &dir, &[], &file).unwrap_err();
        assert!(said.contains("setup script `broken` ("), "{said}");
        let gone = [script("gone", vec!["chock-no-such-program".into()])];
        let said = ran(&gone, &dir, &[], &file).unwrap_err();
        assert!(said.contains("`gone` could not run"), "{said}");
    }
}
