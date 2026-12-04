//! The command line as a value: each word and flag parsed, and nothing run.

use super::Change;
use super::usage::{USAGE, VERSION_LINE};
use crate::gates::tools::miri::Part;
use crate::project::places::Placed;
use crate::run::report::{Format, Rows};
use crate::run::{Host, Pace, Scope};

/// What a `run` command line asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunFlags<'a> {
    /// The gates to run; none means every gate the tier and the config run.
    pub names: Vec<&'a str>,
    /// The report as JSON on stdout, in place of the text report.
    pub json: Format,
    /// Only the gates a commit runs: quick ones, none of which compiles.
    pub fast: Pace,
    /// Set in CI, where checks whose tool CI cannot install are left out.
    pub ci: Host,
    /// Judges every gate again, with no kept verdict recalled.
    pub no_cache: bool,
    /// A row in the text report for every gate, also for one that passed.
    pub verbose: Rows,
    /// The part of the Miri suite to run, from `--miri-partition=K/N`.
    pub miri_part: Option<Part>,
    /// Gates left out, from `--skip=NAME,...`: CI runs the slow ones in jobs of their own.
    pub skip: Vec<&'a str>,
    /// What `--package` and `--filter` narrow the `test` gate to, and `--mutate` the `mutest`
    /// gate.
    pub scope: Scope,
}

/// The parsed command line, kept apart from dispatch so a test can check it without a process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command<'a> {
    /// `run`: judges the named gates, or every gate the tier and the config run.
    Run(RunFlags<'a>),
    /// `cache clear`: removes every kept verdict.
    CacheClear,
    /// `gates`: lists every gate, what it measures, and whether it is on.
    Gates {
        /// The list as JSON, in place of text.
        json: Format,
    },
    /// `enable`, `disable` and `stage`: one change to each named gate in the config.
    Configure {
        /// The gates to change.
        names: Vec<&'a str>,
        /// What changes in each of them.
        change: Change<'a>,
    },
    /// One gate's last findings, or with no gate all the debt on record.
    Explain {
        /// The gate to explain; none means all the debt on record.
        name: Option<&'a str>,
        /// The answer as JSON, in place of text.
        json: Format,
    },
    /// `baseline`: accepts today's numbers as the record, also where they got worse.
    Baseline(Vec<&'a str>),
    /// `doctor`: checks that this machine has the tools the project pins.
    Doctor {
        /// The rows as JSON, in place of text.
        json: Format,
    },
    /// Measures a tree that chock does not own: no config, no baseline, no writes.
    Survey {
        /// The report as JSON, in place of text.
        json: Format,
    },
    /// `message FILE`: checks a commit message before the commit exists.
    Message(&'a str),
    /// What a git hook runs. The body lives in chock, so an upgrade updates every hook.
    Hook(&'a [&'a str]),
    /// `edited`: checks single files for an edit hook, with no baseline and no build.
    Edited(&'a [&'a str]),
    /// `slop`, `copies`, `lean` and `oracle`: each reads a tree or a program that chock does not own.
    Tree(&'a str, &'a [&'a str]),
    /// `init`: sets up the project, installs the tools it pins, or both.
    Init(&'a [&'a str]),
    /// `--version`, `--help`, and the lines of one command for `chock COMMAND --help` and
    /// `chock help COMMAND`: the text each one prints.
    Print(String),
    /// A command line chock cannot take, with the problem to show.
    Usage(String),
}

/// A command that takes its own arguments apart, or the error for a word that is no command.
fn named<'a>(cmd: &'a str, rest: &'a [&'a str]) -> Command<'a> {
    match cmd {
        "copies" | "lean" | "lsp" | "mcp" | "oracle" | "sweep" | "moved" => {
            Command::Tree(cmd, rest)
        }
        _ => Command::Usage(format!(
            "unknown command `{cmd}`{}",
            super::usage::guess(cmd, &super::usage::commands(), "chock ")
        )),
    }
}

/// Accepts `--json` anywhere after the subcommand.
pub(super) fn split_json<'a>(args: &[&'a str]) -> (Vec<&'a str>, Format) {
    let (rest, json) = taking(args, "--json");
    (rest, if json { Format::Json } else { Format::Text })
}

/// `args` without each `flag`, and whether `flag` was among them.
pub(super) fn taking<'a>(args: &[&'a str], flag: &str) -> (Vec<&'a str>, bool) {
    let rest = args.iter().copied().filter(|arg| *arg != flag).collect();
    (rest, args.contains(&flag))
}

/// A command whose one option is `--json`, and which refuses any other argument.
fn json_only<'a>(
    cmd: &str,
    rest: &[&str],
    made: impl FnOnce(Format) -> Command<'a>,
) -> Command<'a> {
    let (extra, json) = split_json(rest);
    match extra.first() {
        None => made(json),
        Some(extra) => Command::Usage(format!("{cmd} takes no argument `{extra}`")),
    }
}

/// The change for the named gates, or a usage error when the command names none.
fn configures<'a>(cmd: &str, names: Vec<&'a str>, change: Change<'a>) -> Command<'a> {
    if names.is_empty() {
        return Command::Usage(format!("{cmd} needs at least one gate name"));
    }
    Command::Configure { names, change }
}

const PARTITION: &str = "--miri-partition";

const SKIP: &str = "--skip=";

const PACKAGE: &str = "--package=";

const FILTER: &str = "--filter=";

const MUTATE: &str = "--mutate=";

const MUTEST_PARTITION: &str = "--mutest-partition";

/// The flags of `run` that take a value, which may follow as the next word.
const VALUED: [&str; 6] = [
    "--skip",
    "--package",
    "--filter",
    "--mutate",
    PARTITION,
    MUTEST_PARTITION,
];

/// `run --skip miri` as `run --skip=miri`, so a flag of `run` that takes a value takes it either
/// way.
#[must_use]
pub(super) fn joined(args: &[&str]) -> Vec<String> {
    let run = args.first() == Some(&"run");
    let mut out = Vec::new();
    let mut words = args.iter().peekable();
    while let Some(word) = words.next() {
        let value = words.peek().filter(|value| !value.starts_with('-'));
        match value {
            Some(value) if run && VALUED.contains(word) => {
                out.push(format!("{word}={value}"));
                words.next();
            }
            _ => out.push((*word).to_string()),
        }
    }
    out
}

/// A flag of `run`: `--fast`, `--ci`, `--no-cache`, `--verbose`, or a flag that takes a value,
/// such as `--skip=NAME,...` or `--mutest-partition=K/N`.
fn known(flag: &str) -> bool {
    matches!(flag, "--fast" | "--ci" | "--no-cache" | "--verbose")
        || [PARTITION, SKIP, PACKAGE, FILTER, MUTATE, MUTEST_PARTITION]
            .iter()
            .any(|at| flag.starts_with(at))
}

/// What `flag` names, given once; an empty value or the flag given twice is refused.
fn valued(names: &[&str], flag: &str) -> Result<Option<String>, String> {
    let shown = flag.trim_end_matches('=');
    let mut given = names.iter().filter_map(|name| name.strip_prefix(flag));
    match (given.next(), given.next()) {
        (_, Some(_)) => Err(format!("`{shown}` is given twice")),
        (Some(""), None) => Err(format!("`{shown}` names nothing")),
        (first, None) => Ok(first.map(str::to_string)),
    }
}

/// The names `flag` lists, split at each comma; a list that names nothing is refused.
fn listed(names: &[&str], flag: &str) -> Result<Vec<String>, String> {
    let list = valued(names, flag)?.unwrap_or_default();
    let entries: Vec<String> = list
        .split(',')
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .collect();
    if list.is_empty() || !entries.is_empty() {
        Ok(entries)
    } else {
        Err(format!("`{}` names nothing", flag.trim_end_matches('=')))
    }
}

/// The narrowing flags a run gives; `alone` refuses one beside a gate it does not narrow.
fn scope(names: &[&str]) -> Result<Scope, String> {
    let scope = Scope {
        packages: listed(names, PACKAGE)?,
        filter: valued(names, FILTER)?,
        mutate: listed(names, MUTATE)?,
        part: part(names, MUTEST_PARTITION)?,
        reach: None,
    };
    alone(names, &scope).map(|()| scope)
}

/// Refuses a scope that chooses the files to mutate twice, or narrows a gate beside another.
fn alone(names: &[&str], scope: &Scope) -> Result<(), String> {
    if !scope.mutate.is_empty() && scope.part.is_some() {
        return Err(format!(
            "`--mutate` and `{MUTEST_PARTITION}` each choose the files to mutate, so give one"
        ));
    }
    let gates: Vec<&str> = names
        .iter()
        .copied()
        .filter(|n| !n.starts_with('-'))
        .collect();
    let narrowed = [
        (
            !scope.packages.is_empty() || scope.filter.is_some(),
            "`--package` and `--filter` narrow",
            "test",
        ),
        (!scope.mutate.is_empty(), "`--mutate` narrows", "mutest"),
        (
            scope.part.is_some(),
            "`--mutest-partition` narrows",
            "mutest",
        ),
    ];
    match narrowed
        .into_iter()
        .find(|(given, _, gate)| *given && gates != [*gate])
    {
        Some((_, flags, gate)) => Err(format!(
            "{flags} the `{gate}` gate alone, so name `{gate}` and no other gate"
        )),
        None => Ok(()),
    }
}

/// The gates each `--skip=A,B` names.
fn skipped<'a>(names: &[&'a str]) -> Vec<&'a str> {
    names
        .iter()
        .copied()
        .filter_map(|name| name.strip_prefix(SKIP))
        .flat_map(|list| list.split(','))
        .filter(|name| !name.is_empty())
        .collect()
}

/// `run`: the gates it names, with its flags and `--json` wherever they stand.
fn to_run<'a>(rest: &[&'a str]) -> Command<'a> {
    let (names, json) = split_json(rest);
    if let Some(flag) = names.iter().find(|n| n.starts_with('-') && !known(n)) {
        return Command::Usage(unknown_option(flag));
    }
    // A malformed `--miri-partition` is a usage error too.
    let (part, scope) = match (part(&names, PARTITION), scope(&names)) {
        (Err(why), _) | (_, Err(why)) => return Command::Usage(why),
        (Ok(part), Ok(scope)) => (part, scope),
    };
    let given = |flag: &str| names.contains(&flag);
    Command::Run(RunFlags {
        fast: if given("--fast") {
            Pace::Fast
        } else {
            Pace::Full
        },
        ci: if given("--ci") { Host::Ci } else { Host::Local },
        no_cache: given("--no-cache"),
        verbose: if given("--verbose") {
            Rows::Every
        } else {
            Rows::NotPassed
        },
        skip: skipped(&names),
        names: names.into_iter().filter(|n| !known(n)).collect(),
        json,
        miri_part: part,
        scope,
    })
}

/// The part `flag=K/N` names; the flag given twice or with no value is refused.
fn part(names: &[&str], flag: &str) -> Result<Option<Part>, String> {
    let given = valued(names, flag)?;
    given
        .map(|value| Part::parse(flag, value.trim_prefix('=')))
        .transpose()
}

/// The command the words name, or the usage error for words that name none.
#[must_use]
pub fn parse<'a>(args: &'a [&'a str]) -> Command<'a> {
    match args {
        // `--help` or `-h` anywhere after a command; `init` answers it with its own text.
        [cmd, rest @ ..]
            if *cmd != "init" && rest.iter().any(|arg| matches!(*arg, "--help" | "-h")) =>
        {
            Command::Print(help(cmd))
        }
        ["run", rest @ ..] => to_run(rest),
        ["gates", rest @ ..] => json_only("gates", rest, |json| Command::Gates { json }),
        ["enable", rest @ ..] => configures("enable", rest.to_vec(), Change::On),
        ["disable", rest @ ..] => switched_off(rest),
        ["stage", rest @ ..] => restaged(rest),
        ["message", file] => Command::Message(file),
        ["hook", rest @ ..] => Command::Hook(rest),
        ["message", ..] => Command::Usage("message takes exactly one file".to_string()),
        ["explain", rest @ ..] => explained(rest),
        ["baseline", rest @ ..] => Command::Baseline(rest.to_vec()),
        ["cache", rest @ ..] => cached(rest),
        ["doctor", rest @ ..] => json_only("doctor", rest, |json| Command::Doctor { json }),
        ["survey", rest @ ..] => json_only("survey", rest, |json| Command::Survey { json }),
        ["edited", rest @ ..] => Command::Edited(rest),
        ["slop", rest @ ..] => Command::Tree("slop", rest),
        ["init", rest @ ..] => Command::Init(rest),
        ["--version" | "-V"] => Command::Print(VERSION_LINE.to_string()),
        ["help", cmd] => helped(cmd),
        ["--help" | "-h"] | ["help", ..] => Command::Print(USAGE.to_string()),
        [] => Command::Usage("no command given".to_string()),
        [cmd, rest @ ..] => named(cmd, rest),
    }
}

/// `help COMMAND`: the lines of that command, which `init` gives itself.
fn helped(cmd: &str) -> Command<'_> {
    match cmd {
        "init" => Command::Init(&["--help"]),
        _ => Command::Print(help(cmd)),
    }
}

/// The lines of `cmd`, or all of the usage for a word that is no command.
fn help(cmd: &str) -> String {
    super::usage::about(cmd).unwrap_or_else(|| USAGE.to_string())
}

/// A flag `run` does not know, or one that takes a value and came with none.
fn unknown_option(flag: &str) -> String {
    if VALUED.contains(&flag) {
        format!("`{flag}` names nothing")
    } else {
        format!("unknown option `{flag}`")
    }
}

/// `cache` takes one word today.
fn cached<'a>(rest: &[&str]) -> Command<'a> {
    match rest {
        ["clear"] => Command::CacheClear,
        _ => Command::Usage("cache takes one word: clear".to_string()),
    }
}

/// `disable`'s gates, and the `--reason` that the config records in place of the default reason.
fn switched_off<'a>(rest: &'a [&'a str]) -> Command<'a> {
    let mut names = Vec::new();
    let mut why = None;
    let mut args = rest.iter().copied();
    while let Some(arg) = args.next() {
        match arg {
            "--reason" => match args.next() {
                Some(text) if !text.trim().is_empty() => why = Some(text),
                _ => return Command::Usage("--reason needs the reason after it".to_string()),
            },
            flag if flag.starts_with('-') => {
                return Command::Usage(format!("unknown option `{flag}`"));
            }
            name => names.push(name),
        }
    }
    configures("disable", names, Change::Off(why))
}

/// The steps `word` names: from that step on, or that step alone where `rest` holds `--only`.
fn placed(word: &str, rest: &[&str]) -> Result<Placed, String> {
    if rest.contains(&"--only") {
        Placed::only(word)
    } else {
        Placed::named(word)
    }
}

/// `stage`'s gates, then the steps they move to: a word, or steps joined by commas. `--only`
/// makes one word name that step alone.
fn restaged<'a>(rest: &'a [&'a str]) -> Command<'a> {
    let words: Vec<&str> = rest
        .iter()
        .copied()
        .filter(|word| *word != "--only")
        .collect();
    match words.split_last() {
        Some((last, names)) if !names.is_empty() => match placed(last, rest) {
            Ok(placed) => Command::Configure {
                names: names.to_vec(),
                change: Change::Stage(placed),
            },
            Err(why) => Command::Usage(why),
        },
        _ => Command::Usage("stage needs gate names, then commit, push, ci or manual".to_string()),
    }
}

fn explained<'a>(rest: &'a [&'a str]) -> Command<'a> {
    match split_json(rest) {
        (names, json) if names.len() < 2 => Command::Explain {
            name: names.first().copied(),
            json,
        },
        _ => Command::Usage("explain takes one gate, or none for all the debt".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::config::Stage;

    /// `run` of `names` as `json` on `ci`, narrowed to `scope`; every other flag at its default.
    fn usage(said: &str) -> Command<'_> {
        Command::Usage(said.to_string())
    }

    fn run_of(names: Vec<&str>, json: Format, ci: Host, scope: Scope) -> Command<'_> {
        Command::Run(RunFlags {
            json,
            ci,
            scope,
            ..RunFlags::of(names)
        })
    }

    impl<'a> RunFlags<'a> {
        /// `run` of `names`, each flag at its default until a test sets it.
        fn of(names: Vec<&'a str>) -> Self {
            Self {
                names,
                json: Format::Text,
                fast: Pace::Full,
                ci: Host::Local,
                no_cache: false,
                verbose: Rows::NotPassed,
                miri_part: None,
                skip: Vec::new(),
                scope: Scope::default(),
            }
        }
    }

    #[test]
    fn each_subcommand_parses_to_its_own_action() {
        assert_eq!(parse(&["doctor"]), Command::Doctor { json: Format::Text });
        assert_eq!(parse(&["baseline"]), Command::Baseline(vec![]));
        assert_eq!(parse(&["gates"]), Command::Gates { json: Format::Text });
        let (version, usage) = (
            Command::Print(VERSION_LINE.into()),
            Command::Print(USAGE.into()),
        );
        assert_eq!(parse(&["--version"]), version);
        assert_eq!(parse(&["-V"]), version);
        assert_eq!(parse(&["--help"]), usage);
        assert_eq!(parse(&["-h"]), usage);
        assert_eq!(parse(&["help"]), usage);
        assert_eq!(parse(&["help", "nope"]), usage);
        let run = crate::cli::usage::about("run").map(Command::Print);
        assert_eq!(Some(parse(&["help", "run"])), run);
        assert_eq!(parse(&["help", "init"]), Command::Init(&["--help"]));
    }

    #[test]
    fn a_subcommand_keeps_the_arguments_after_it() {
        assert_eq!(parse(&["init", "--global"]), Command::Init(&["--global"]));
        assert_eq!(parse(&["slop", "src"]), Command::Tree("slop", &["src"]));
        assert_eq!(parse(&["init"]), Command::Init(&[]));
        assert_eq!(parse(&["slop"]), Command::Tree("slop", &[]));
        assert_eq!(
            parse(&["lean", "--tests"]),
            Command::Tree("lean", &["--tests"])
        );
        assert_eq!(
            parse(&["oracle", "--old", "a"]),
            Command::Tree("oracle", &["--old", "a"])
        );
        assert_eq!(parse(&["sweep", "main"]), Command::Tree("sweep", &["main"]));
        let moved = Command::Tree("moved", &["main", "a.rs"]);
        assert_eq!(parse(&["moved", "main", "a.rs"]), moved);
    }

    /// With no name, `run` means every enforced gate, and `--fast` is a flag: the enabled set
    /// changes, so no hook can list names. A flag counts anywhere; names keep their order.
    #[test]
    fn run_takes_its_flags_wherever_they_stand_and_keeps_its_gate_names_in_order() {
        let partition = |index, of| Some(Part { index, of });
        let none = RunFlags::of(vec![]);
        let lint = RunFlags::of(vec!["lint"]);
        let fast = RunFlags {
            fast: Pace::Fast,
            ..none.clone()
        };
        let on_ci = |flags: &RunFlags<'static>| RunFlags {
            ci: Host::Ci,
            ..flags.clone()
        };
        let miri = RunFlags {
            miri_part: partition(2, 12),
            ..on_ci(&RunFlags::of(vec!["miri"]))
        };
        let cases: [(&[&[&str]], RunFlags<'static>); 10] = [
            (&[&["run"]], none.clone()),
            (&[&["run", "--fast"]], fast.clone()),
            (
                &[&["run", "--fast", "--json"]],
                RunFlags {
                    json: Format::Json,
                    ..fast.clone()
                },
            ),
            (
                &[&["run", "lint", "slop"]],
                RunFlags::of(vec!["lint", "slop"]),
            ),
            (
                &[&["run", "--json", "lint"], &["run", "lint", "--json"]],
                RunFlags {
                    json: Format::Json,
                    ..lint.clone()
                },
            ),
            (
                &[
                    &["run", "--no-cache", "--ci", "lint"],
                    &["run", "lint", "--ci", "--no-cache"],
                ],
                RunFlags {
                    no_cache: true,
                    ..on_ci(&lint)
                },
            ),
            (
                &[
                    &["run", "--verbose", "--fast"],
                    &["run", "--fast", "--verbose"],
                ],
                RunFlags {
                    verbose: Rows::Every,
                    ..fast
                },
            ),
            (
                &[
                    &["run", "--miri-partition=2/12", "--ci", "miri"],
                    &["run", "--ci", "miri", "--miri-partition=2/12"],
                ],
                miri,
            ),
            (
                &[&["run", "--miri-partition=1/1"]],
                RunFlags {
                    miri_part: partition(1, 1),
                    ..none
                },
            ),
            (
                &[&["run", "--miri-partition=3/3"]],
                RunFlags {
                    miri_part: partition(3, 3),
                    ..RunFlags::of(vec![])
                },
            ),
        ];
        for (orders, want) in cases {
            for asked in orders {
                assert_eq!(parse(asked), Command::Run(want.clone()), "{asked:?}");
            }
        }
    }

    #[test]
    fn skip_leaves_out_each_gate_it_lists_wherever_it_stands() {
        let expected = RunFlags {
            ci: Host::Ci,
            skip: vec!["miri", "mutest", "bsize"],
            ..RunFlags::of(vec!["lint"])
        };
        let asked = ["run", "--skip=miri,mutest,", "--ci", "lint", "--skip=bsize"];
        assert_eq!(parse(&asked), Command::Run(expected));
        assert_eq!(
            joined(&["run", "--skip", "miri", "--ci"]),
            ["run", "--skip=miri", "--ci"]
        );
        assert_eq!(
            joined(&["disable", "--skip", "miri"]),
            ["disable", "--skip", "miri"]
        );
        assert_eq!(
            parse(&["run", "lint", "--skip"]),
            usage("`--skip` names nothing")
        );
    }

    #[test]
    fn a_package_and_a_filter_narrow_the_test_gate_alone() {
        let test_of = |packages: &[&str], filter: Option<&str>, format: Format| {
            let packages = packages.iter().map(ToString::to_string).collect();
            let filter = filter.map(str::to_string);
            let scope = Scope {
                packages,
                filter,
                ..Scope::default()
            };
            run_of(vec!["test"], format, Host::Local, scope)
        };
        let asked = [
            "run",
            "--filter=rules::",
            "test",
            "--package=chock",
            "--json",
        ];
        let narrowed = test_of(&["chock"], Some("rules::"), Format::Json);
        assert_eq!(parse(&asked), narrowed);
        let two = test_of(&["a", "b"], None, Format::Text);
        assert_eq!(
            parse(&["run", "test", "--package=a,b"]),
            two,
            "several packages"
        );
        let alone = "`--package` and `--filter` narrow the `test` gate alone, so name `test` and \
                     no other gate";
        refused(&[
            (&["run", "--filter=a"], alone),
            (&["run", "test", "lint", "--package=a"], alone),
            (
                &["run", "test", "--filter=a", "--filter=b"],
                "`--filter` is given twice",
            ),
            (&["run", "test", "--package="], "`--package` names nothing"),
            (&["run", "test", "--package"], "`--package` names nothing"),
        ]);
    }

    /// Asserts that each command line is refused with its usage line.
    fn refused(cases: &[(&[&str], &str)]) {
        for (argv, said) in cases {
            assert_eq!(parse(argv), usage(said), "{argv:?}");
        }
    }

    #[test]
    fn a_list_of_files_narrows_the_mutest_gate_alone() {
        let narrowed = parse(&["run", "mutest", "--mutate=src/a.rs,,src/b.rs"]);
        let expected = run_of(
            vec!["mutest"],
            Format::Text,
            Host::Local,
            Scope {
                mutate: vec!["src/a.rs".to_string(), "src/b.rs".to_string()],
                ..Scope::default()
            },
        );
        assert_eq!(narrowed, expected);
        let alone =
            "`--mutate` narrows the `mutest` gate alone, so name `mutest` and no other gate";
        refused(&[
            (&["run", "--mutate=src/a.rs"], alone),
            (&["run", "test", "--mutate=src/a.rs"], alone),
            (&["run", "mutest", "--mutate=,"], "`--mutate` names nothing"),
            (&["run", "mutest", "--mutate="], "`--mutate` names nothing"),
        ]);
    }

    #[test]
    fn a_mutest_partition_narrows_the_mutest_gate_alone_and_never_beside_a_file_list() {
        let parted = parse(&["run", "--ci", "mutest", "--mutest-partition=3/4"]);
        let expected = run_of(
            vec!["mutest"],
            Format::Text,
            Host::Ci,
            Scope {
                part: Some(Part { index: 3, of: 4 }),
                ..Scope::default()
            },
        );
        assert_eq!(parted, expected);
        let alone = usage(
            "`--mutest-partition` narrows the `mutest` gate alone, so name `mutest` and no other gate",
        );
        assert_eq!(parse(&["run", "--mutest-partition=1/2"]), alone);
        assert_eq!(parse(&["run", "miri", "--mutest-partition=1/2"]), alone);
        let both = usage(
            "`--mutate` and `--mutest-partition` each choose the files to mutate, so give one",
        );
        let flags = [
            "run",
            "mutest",
            "--mutate=src/a.rs",
            "--mutest-partition=1/2",
        ];
        assert_eq!(parse(&flags), both);
        let wrong = usage("`--mutest-partition` takes K/N with K from 1 to N, not `5/4`");
        assert_eq!(parse(&["run", "mutest", "--mutest-partition=5/4"]), wrong);
        let twice = usage("`--mutest-partition` is given twice");
        let flags = [
            "run",
            "mutest",
            "--mutest-partition=1/2",
            "--mutest-partition=2/2",
        ];
        assert_eq!(parse(&flags), twice);
        let joined = joined(&["run", "mutest", "--mutest-partition", "2/4"]);
        assert_eq!(joined, ["run", "mutest", "--mutest-partition=2/4"]);
    }

    #[test]
    fn a_miri_partition_outside_one_to_n_or_given_twice_is_refused() {
        for wrong in ["0/3", "4/3", "1/0", "3", "a/3", "2/b", ""] {
            let flag = format!("--miri-partition={wrong}");
            let said = format!("`--miri-partition` takes K/N with K from 1 to N, not `{wrong}`");
            assert_eq!(parse(&["run", &flag]), Command::Usage(said));
        }
        let bare = usage("`--miri-partition` names nothing");
        assert_eq!(parse(&["run", "--miri-partition", "2/3"]), bare);
        let twice = usage("`--miri-partition` is given twice");
        let flags = ["run", "--miri-partition=1/2", "--miri-partition=2/2"];
        assert_eq!(parse(&flags), twice);
    }

    #[test]
    fn cache_takes_the_one_word_clear() {
        assert_eq!(parse(&["cache", "clear"]), Command::CacheClear);
        let cache = usage("cache takes one word: clear");
        assert_eq!(parse(&["cache"]), cache);
        assert_eq!(parse(&["cache", "purge"]), cache);
        assert_eq!(parse(&["cache", "clear", "now"]), cache);
    }

    #[test]
    fn json_is_accepted_by_every_command_that_reports() {
        assert_eq!(
            parse(&["doctor", "--json"]),
            Command::Doctor { json: Format::Json }
        );
        assert_eq!(
            parse(&["gates", "--json"]),
            Command::Gates { json: Format::Json }
        );
        assert_eq!(
            parse(&["slop", "--json"]),
            Command::Tree("slop", &["--json"])
        );
    }

    #[test]
    fn an_unknown_option_to_run_is_named_rather_than_ignored() {
        assert_eq!(parse(&["run", "--deep"]), usage("unknown option `--deep`"));
        assert_eq!(parse(&["run", "--all"]), usage("unknown option `--all`"));
    }

    #[test]
    fn a_command_that_takes_no_argument_says_so_rather_than_ignoring_one() {
        assert_eq!(
            parse(&["gates", "all"]),
            usage("gates takes no argument `all`")
        );
        assert_eq!(
            parse(&["doctor", "--global"]),
            usage("doctor takes no argument `--global`")
        );
        let survey = parse(&["survey", "--json"]);
        assert_eq!(survey, Command::Survey { json: Format::Json });
    }

    #[test]
    fn no_arguments_and_an_unknown_command_each_say_which_it_was() {
        assert_eq!(parse(&[]), usage("no command given"));
        assert_eq!(
            parse(&["doctr"]),
            usage("unknown command `doctr`; did you mean `chock doctor`?")
        );
        assert_eq!(parse(&["deploy"]), usage("unknown command `deploy`"));
        let one = usage("message takes exactly one file");
        assert_eq!(parse(&["message", "a", "b"]), one);
    }

    #[test]
    fn baseline_can_be_narrowed_to_named_gates() {
        assert_eq!(
            parse(&["baseline", "slop"]),
            Command::Baseline(vec!["slop"])
        );
    }

    #[test]
    fn enable_and_disable_take_the_gates_they_are_given() {
        assert_eq!(
            parse(&["enable", "crap", "typos"]),
            Command::Configure {
                names: vec!["crap", "typos"],
                change: Change::On
            }
        );
        assert_eq!(
            parse(&["disable", "crap"]),
            Command::Configure {
                names: vec!["crap"],
                change: Change::Off(None)
            }
        );
        assert_eq!(
            parse(&["disable", "crap", "--reason", "too slow here", "typos"]),
            Command::Configure {
                names: vec!["crap", "typos"],
                change: Change::Off(Some("too slow here"))
            }
        );
        assert_eq!(
            parse(&["enable"]),
            usage("enable needs at least one gate name")
        );
    }

    #[test]
    fn stage_takes_gates_and_then_the_stage() {
        assert_eq!(
            parse(&["stage", "binsize", "bsize", "ci"]),
            Command::Configure {
                names: vec!["binsize", "bsize"],
                change: Change::Stage(Placed::From(Stage::Ci))
            }
        );
        let alone = |names: Vec<&'static str>, steps: Vec<Stage>| Command::Configure {
            names,
            change: Change::Stage(Placed::At(steps)),
        };
        let commit = alone(vec!["slop"], vec![Stage::Commit]);
        assert_eq!(parse(&["stage", "slop", "commit", "--only"]), commit);
        assert_eq!(parse(&["stage", "--only", "slop", "commit"]), commit);
        let both = alone(vec!["slop", "typos"], vec![Stage::Commit, Stage::Ci]);
        assert_eq!(parse(&["stage", "slop", "typos", "ci,commit"]), both);
        assert_eq!(
            parse(&["stage", "slop", "manual,ci"]),
            usage("`manual` is no step, so it cannot go with another")
        );
        assert_eq!(
            parse(&["stage", "binsize", "later"]),
            Command::Usage(
                "`later` is not a stage; the stages are commit, push, ci and manual".into()
            )
        );
        let short = usage("stage needs gate names, then commit, push, ci or manual");
        assert_eq!(parse(&["stage", "ci"]), short);
        assert_eq!(parse(&["stage"]), short);
    }

    /// The reason is the record of a hand decision, so an empty or a missing one is refused.
    #[test]
    fn a_reason_needs_its_text_and_other_options_are_refused() {
        let missing = usage("--reason needs the reason after it");
        assert_eq!(parse(&["disable", "crap", "--reason"]), missing);
        assert_eq!(parse(&["disable", "crap", "--reason", " "]), missing);
        assert_eq!(
            parse(&["disable", "crap", "--why"]),
            usage("unknown option `--why`")
        );
        assert_eq!(
            parse(&["disable", "--reason", "slow"]),
            usage("disable needs at least one gate name")
        );
    }

    /// `--help` after any command in the usage prints that command's lines; `init` answers it
    /// with its own text.
    #[test]
    fn help_after_any_command_prints_its_lines() {
        let commands = USAGE
            .lines()
            .filter_map(|line| line.strip_prefix("  chock ")?.split_whitespace().next())
            .filter(|command| *command != "init");
        for command in commands {
            let usage = crate::cli::usage::about(command).map(Command::Print);
            for help in ["--help", "-h"] {
                let (alone, after) = ([command, help], [command, "x", help]);
                assert_eq!(Some(parse(&alone)), usage, "{command} {help}");
                assert_eq!(Some(parse(&after)), usage, "{command} x {help}");
            }
        }
    }

    /// An empty switch would report success and change nothing.
    #[test]
    fn switching_with_no_gate_named_is_refused() {
        assert_eq!(
            parse(&["enable"]),
            usage("enable needs at least one gate name")
        );
        assert_eq!(
            parse(&["disable"]),
            usage("disable needs at least one gate name")
        );
    }
}
