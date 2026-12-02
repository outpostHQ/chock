//! What `chock copies` is asked for.

use super::find::{LIMITS, Limits};

/// How many groups a report shows when nothing else is asked.
const TOP: usize = 20;

/// Some lines of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Lines {
    pub(crate) file: String,
    pub(crate) first: u32,
    pub(crate) last: u32,
}

impl Lines {
    /// Reads `FILE:A-B`, or `FILE:A` for one line.
    ///
    /// # Errors
    ///
    /// When the word is not in that form.
    pub(crate) fn of(said: &str) -> Result<Self, String> {
        let read = |said: &str| {
            let (file, lines) = said.rsplit_once(':')?;
            let (first, last) = lines.split_once('-').unwrap_or((lines, lines));
            let (first, last) = (first.parse().ok()?, last.parse().ok()?);
            (first > 0 && first <= last && !file.is_empty()).then(|| Self {
                file: file.replace('\\', "/"),
                first,
                last,
            })
        };
        read(said).ok_or_else(|| format!("`{said}` is not a place; write FILE:FIRST-LAST"))
    }
}

/// What the report is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum About {
    /// Every copy in the tree.
    Tree,
    /// What is like some lines of a file.
    Like(Lines),
    /// What is like the code on stdin, which is in this language.
    Draft(String),
    /// What two places have in common.
    Two(Lines, Lines),
}

/// What the caller asked for.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Asked<'a> {
    pub(crate) dir: Option<&'a str>,
    pub(crate) about: About,
    pub(crate) limits: Limits,
    /// Where the page goes.
    pub(crate) html: Option<&'a str>,
    pub(crate) since: Option<&'a str>,
    /// More than this part of the lines copied trips the command.
    pub(crate) max_percent: Option<f64>,
    /// How many groups to show; all for 0.
    pub(crate) top: usize,
}

/// What no flag asks for.
const PLAIN: Asked<'static> = Asked {
    dir: None,
    about: About::Tree,
    limits: LIMITS,
    html: None,
    since: None,
    max_percent: None,
    top: TOP,
};

impl<'a> Asked<'a> {
    /// Reads the words after `chock copies`.
    ///
    /// # Errors
    ///
    /// When a flag is unknown or lacks its value, or the words do not go together.
    pub(crate) fn read(args: &[&'a str]) -> Result<Self, String> {
        let (mut asked, mut kind): (Self, Kinds<'a>) = (PLAIN, (None, None, None));
        let mut rest = args.iter().copied();
        while let Some(arg) = rest.next() {
            let mut next = || rest.next().ok_or(format!("copies: `{arg}` needs a value"));
            let value = if VALUED.contains(&arg) { next()? } else { "" };
            match arg {
                "--shapes" => asked.limits.shapes = true,
                "--across" => asked.limits.across = true,
                "--html" => asked.html = Some(value),
                "--since" => asked.since = Some(value),
                "--like" => kind.0 = Some(value),
                "--lang" => kind.1 = Some(value),
                "--compare" => kind.2 = Some((Lines::of(value)?, Lines::of(next()?)?)),
                "--top" => asked.top = number(arg, value)?,
                "--min-lines" => asked.limits.lines = number(arg, value)?,
                "--min-tokens" => asked.limits = asked.limits.at_least(number(arg, value)?),
                "--max-percent" => asked.max_percent = Some(part(arg, value)?),
                flag if flag.starts_with('-') => {
                    return Err(format!("copies does not take `{flag}`"));
                }
                dir if asked.dir.is_none() => asked.dir = Some(dir),
                _ => return Err("copies takes at most one directory".to_string()),
            }
        }
        asked.about = about(kind)?;
        Ok(asked)
    }
}

/// The flags that a value follows.
const VALUED: [&str; 9] = [
    "--html",
    "--since",
    "--like",
    "--lang",
    "--compare",
    "--top",
    "--min-lines",
    "--min-tokens",
    "--max-percent",
];

/// A percentage. `nan` is a number to Rust, and no measure is ever over it.
fn part(flag: &str, said: &str) -> Result<f64, String> {
    let most = number(flag, said)?;
    if (0.0..=100.0).contains(&most) {
        Ok(most)
    } else {
        Err(format!("copies: `{flag}` takes a number from 0 to 100"))
    }
}

fn number<T: std::str::FromStr>(flag: &str, said: &str) -> Result<T, String> {
    let not = format!("copies: `{flag}` takes a number, and `{said}` is not one");
    said.parse().map_err(|_| not)
}

type Kinds<'a> = (Option<&'a str>, Option<&'a str>, Option<(Lines, Lines)>);

/// What `--like -` with no language says.
const NO_LANG: &str = "copies: `--like -` needs `--lang`, such as `--lang rs`";

fn about(kinds: Kinds<'_>) -> Result<About, String> {
    match kinds {
        (None, None, None) => Ok(About::Tree),
        (None, None, Some((left, right))) => Ok(About::Two(left, right)),
        (Some("-"), Some(lang), None) => Ok(About::Draft(lang.to_string())),
        (Some(place), None, None) if place != "-" => Ok(About::Like(Lines::of(place)?)),
        (Some(_), None, None) => Err(NO_LANG.to_string()),
        (_, Some(_), None) => Err("copies: `--lang` goes with `--like -`".to_string()),
        _ => Err("copies takes one of `--like` and `--compare`".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(words: &str) -> Result<Asked<'_>, String> {
        let words: Vec<&str> = words.split_whitespace().collect();
        Asked::read(&words)
    }

    fn lines(file: &str, first: u32, last: u32) -> Lines {
        Lines {
            file: file.to_string(),
            first,
            last,
        }
    }

    #[test]
    fn no_word_asks_for_the_whole_tree_at_the_limits_of_the_gate() {
        let plain = read("").unwrap();
        assert_eq!(
            (plain.dir, plain.html, plain.since, plain.max_percent),
            (None, None, None, None)
        );
        assert_eq!(
            (plain.about, plain.limits, plain.top),
            (About::Tree, LIMITS, 20)
        );
    }

    #[test]
    fn each_flag_sets_its_own_part() {
        let words = "dir --shapes --across --html page.html --since main --top 3 --min-lines 9 \
                     --max-percent 2.5 --min-tokens 8";
        let limits = Limits {
            gram: 8,
            tokens: 8,
            lines: 9,
            across: true,
            shapes: true,
        };
        let asked = Asked {
            dir: Some("dir"),
            about: About::Tree,
            limits,
            html: Some("page.html"),
            since: Some("main"),
            max_percent: Some(2.5),
            top: 3,
        };
        assert_eq!(read(words), Ok(asked));
        let empty = Asked::read(&["--since", "", "--top", "3"]).unwrap();
        assert_eq!(
            (empty.since, empty.top),
            (Some(""), 3),
            "a value can be empty"
        );
        let (shapes, across) = (
            read("--shapes").unwrap().limits,
            read("--across").unwrap().limits,
        );
        assert_eq!(
            (shapes.shapes, shapes.across, shapes.lines),
            (true, false, LIMITS.lines)
        );
        assert_eq!(
            (across.shapes, across.across, across.tokens),
            (false, true, LIMITS.tokens)
        );
    }

    #[test]
    fn the_report_is_about_one_thing() {
        let about = |words: &str| read(words).map(|asked| asked.about);
        assert_eq!(
            about("--like a.rs:2-9"),
            Ok(About::Like(lines("a.rs", 2, 9)))
        );
        assert_eq!(
            about("--like - --lang py"),
            Ok(About::Draft("py".to_string()))
        );
        assert_eq!(
            about("--compare a.rs:2-9 b.rs:4"),
            Ok(About::Two(lines("a.rs", 2, 9), lines("b.rs", 4, 4)))
        );
        let needs = "copies: `--like -` needs `--lang`, such as `--lang rs`";
        let alone = "copies: `--lang` goes with `--like -`";
        let one = "copies takes one of `--like` and `--compare`";
        for (words, why) in [
            ("--like -", needs),
            ("--lang rs", alone),
            ("--like a.rs:1 --lang rs", alone),
            ("--like a.rs:1 --compare a.rs:1 b.rs:1", one),
            ("--like - --lang rs --compare a.rs:1 b.rs:1", one),
        ] {
            assert_eq!(about(words), Err(why.to_string()), "{words}");
        }
    }

    #[test]
    fn a_word_that_does_not_fit_says_what_would() {
        for (words, why) in [
            ("--nope", "copies does not take `--nope`"),
            ("a b", "copies takes at most one directory"),
            ("--compare a.rs:1", "copies: `--compare` needs a value"),
            (
                "--like a.rs",
                "`a.rs` is not a place; write FILE:FIRST-LAST",
            ),
        ] {
            assert_eq!(read(words), Err(why.to_string()), "{words}");
        }
        for flag in
            "--html --since --like --lang --top --min-lines --min-tokens --max-percent".split(' ')
        {
            assert_eq!(read(flag), Err(format!("copies: `{flag}` needs a value")));
        }
        for (flag, said) in [
            ("--top", "-1"),
            ("--min-lines", "x"),
            ("--max-percent", "x"),
        ] {
            let why = format!("copies: `{flag}` takes a number, and `{said}` is not one");
            assert_eq!(read(&format!("{flag} {said}")), Err(why));
        }
        let range = "copies: `--max-percent` takes a number from 0 to 100".to_string();
        for said in ["nan", "-1", "100.1"] {
            assert_eq!(read(&format!("--max-percent {said}")), Err(range.clone()));
        }
        for (words, most) in [("--max-percent 0", 0.0), ("--max-percent 100", 100.0)] {
            assert_eq!(read(words).unwrap().max_percent, Some(most));
        }
    }

    #[test]
    fn a_place_is_a_file_and_its_lines() {
        assert_eq!(Lines::of("a.rs:3-7"), Ok(lines("a.rs", 3, 7)));
        assert_eq!(Lines::of("a.rs:3"), Ok(lines("a.rs", 3, 3)));
        assert_eq!(Lines::of("a:b\\c.rs:3-3"), Ok(lines("a:b/c.rs", 3, 3)));
        for wrong in [
            "a.rs", "a.rs:", "a.rs:0-3", "a.rs:0", "a.rs:7-3", ":1-2", "a.rs:1-", "a.rs:x",
        ] {
            let why = format!("`{wrong}` is not a place; write FILE:FIRST-LAST");
            assert_eq!(Lines::of(wrong), Err(why));
        }
    }
}
