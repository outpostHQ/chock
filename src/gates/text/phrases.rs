//! Phrases a project lists under `forbidden`, each with a reason, found in its source in any case.

use crate::project::config::Forbidden;
use crate::run::report::Finding;
use crate::run::verdicts::Reads;
use crate::run::{Ctx, Gate, Group, Inspection, Kind};

/// The `phrases` gate: forbidden phrases that a project lists, found in its source.
pub const GATE: Gate = Gate::new(
    "phrases",
    Group::OptIn,
    Kind::Debt {
        inspect,
        unit: "forbidden phrase(s)",
    },
    "a phrase the project lists under `forbidden` appears in its source",
)
.reading(Reads::tree("phrases-v1"));

fn inspect(ctx: &Ctx) -> Result<Inspection, String> {
    crate::gates::listed(&ctx.forbidden, "phrase", "forbidden")?;
    if ctx
        .forbidden
        .iter()
        .any(|phrase| phrase.text.trim().is_empty())
    {
        return Err("a `forbidden` entry has no text, which would match every line".to_string());
    }
    let files = crate::project::walked(
        &ctx.listing,
        &ctx.root,
        &|name| !crate::project::SKIPPED.contains(&name),
        &|_, path| crate::slop::markers_for(&path.to_string_lossy()).is_some(),
    )?;
    let mut debt = Vec::new();
    for path in files {
        let shown = crate::project::relative(&ctx.root, &path);
        match std::fs::read_to_string(&path) {
            Ok(src) => debt.extend(found(&shown, &src, &applying(&ctx.forbidden, &shown))),
            // A file that is not UTF-8 holds no phrase.
            Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {}
            Err(e) => return Err(format!("{shown}: {e}")),
        }
    }
    Ok(Inspection {
        debt,
        blockers: Vec::new(),
    })
}

/// Every listed phrase on every line; an entry with no text matches nothing. The editor hook uses
/// it too, so an edit and a commit refuse the same lines.
#[must_use]
pub fn found(path: &str, src: &str, forbidden: &[Forbidden]) -> Vec<Finding> {
    let mut hits = Vec::new();
    for (number, line) in (1..).zip(src.lines()) {
        let lower = line.to_lowercase();
        for phrase in forbidden
            .iter()
            .filter(|phrase| !phrase.text.trim().is_empty())
        {
            let counts = if phrase.word {
                Counts::AsWord
            } else {
                Counts::Anywhere
            };
            if mentions(&lower, &phrase.text.to_lowercase(), counts) {
                let at = u32::try_from(number).unwrap_or(u32::MAX);
                hits.push(Finding::at(path, &phrase.why).item(&phrase.text).line(at));
            }
        }
    }
    hits
}

/// Where a phrase counts in a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Counts {
    /// Only as a whole word.
    AsWord,
    /// Anywhere, also inside a longer word.
    Anywhere,
}

/// As a word, a phrase counts only where no letter, digit, `_` or `-` touches it, and no `.` comes
/// before it: `.dvc` is a file name, while `dvc.` ends a sentence.
fn mentions(line: &str, phrase: &str, counts: Counts) -> bool {
    let joins = |c: char| c.is_alphanumeric() || c == '_' || c == '-';
    around(line, phrase).any(|(before, after)| {
        counts == Counts::Anywhere
            || !(before.is_some_and(|c| joins(c) || c == '.') || after.is_some_and(joins))
    })
}

/// The character before and the one after each place that `word` stands in `text`.
pub(crate) fn around<'a>(
    text: &'a str,
    word: &'a str,
) -> impl Iterator<Item = (Option<char>, Option<char>)> + 'a {
    text.match_indices(word).map(|(at, _)| {
        let (head, tail) = text.split_at_checked(at).unwrap_or_default();
        let after = tail.get(word.len()..).and_then(|rest| rest.chars().next());
        (head.chars().next_back(), after)
    })
}

/// The entries that apply at a path from the project root: those whose `in` names it, or that have
/// none, less those whose `except` names it.
#[must_use]
pub fn applying(forbidden: &[Forbidden], path: &str) -> Vec<Forbidden> {
    let applies = |phrase: &&Forbidden| in_scope(&phrase.within, &phrase.except, path);
    forbidden.iter().filter(applies).cloned().collect()
}

/// Whether a path from the project root is in scope: `within` names it or names nothing, and
/// `except` does not name it.
#[must_use]
pub fn in_scope(within: &[String], except: &[String], path: &str) -> bool {
    (within.is_empty() || within.iter().any(|scope| globbed(scope, path)))
        && !except.iter().any(|allowed| globbed(allowed, path))
}

/// Whether a path from the project root matches a pattern: `*` within a segment, `**` any number.
#[must_use]
pub fn globbed(pattern: &str, path: &str) -> bool {
    let parts = |text: &str| -> Vec<String> {
        text.split('/')
            .filter(|part| !part.is_empty())
            .map(str::to_string)
            .collect()
    };
    segments(&parts(pattern), &parts(path))
}

/// `**` stands for any number of whole segments, including none.
fn segments(pattern: &[String], path: &[String]) -> bool {
    let Some((first, rest)) = pattern.split_first() else {
        return path.is_empty();
    };
    if first == "**" {
        let mut tails = (0..=path.len()).filter_map(|skip| path.get(skip..));
        return tails.any(|tail| segments(rest, tail));
    }
    path.split_first()
        .is_some_and(|(name, left)| segment(first, name) && segments(rest, left))
}

/// Within one segment, `*` stands for any run of characters and `?` for one.
fn segment(pattern: &str, name: &str) -> bool {
    let Some(at) = pattern.find(['*', '?']) else {
        return pattern == name;
    };
    let (head, wild) = pattern.split_at(at);
    let card = if wild.starts_with('?') {
        Wildcard::One
    } else {
        Wildcard::Any
    };
    let tail = wild.get(1..).unwrap_or_default();
    name.strip_prefix(head).is_some_and(|rest| {
        starts(rest, card)
            .into_iter()
            .any(|after| segment(tail, after))
    })
}

/// The wildcard a segment pattern holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wildcard {
    /// `?`: one character.
    One,
    /// `*`: any run of characters.
    Any,
}

/// What the rest of a name can go on with after a wildcard: the text after its first character
/// for `?`, and the text from each character and the empty end for `*`.
fn starts(rest: &str, card: Wildcard) -> Vec<&str> {
    let tails = std::iter::successors(Some(rest), |tail| {
        let mut chars = tail.chars();
        chars.next().map(|_| chars.as_str())
    });
    if card == Wildcard::One {
        tails.skip(1).take(1).collect()
    } else {
        tails.collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(text: &str, why: &str) -> Forbidden {
        Forbidden {
            text: text.to_string(),
            why: why.to_string(),
            ..Forbidden::default()
        }
    }

    /// A source whose one line says the phrase that `shimmed` refuses.
    const SHIM: &str = "// a legacy shim\n";

    const SHIM_FOUND: &str = "src/lib.rs:1: legacy shim: delete it or name what it does";

    /// A new context on each call, because a context caches its file listing.
    fn shimmed(dir: &std::path::Path) -> Ctx {
        let shim = Forbidden {
            except: vec!["plans/**".to_string()],
            ..refused("legacy shim", "delete it or name what it does")
        };
        Ctx {
            forbidden: vec![shim],
            ..Ctx::at(dir)
        }
    }

    #[test]
    fn a_word_counts_only_where_nothing_joins_it() {
        let rival = [Forbidden {
            word: true,
            ..refused("dvc", "describe the behaviour")
        }];
        let src = "dvc here\nuses DVC.\n(dvc)\nadvc\ndvcs\ndvc-core\nx-dvc\ndvc_x\nx_dvc\n\
                   file.dvc\ndvc2\n advc then dvc\n";
        assert_eq!(
            found("src/lib.rs", src, &rival)
                .iter()
                .map(|finding| finding.line)
                .collect::<Vec<_>>(),
            [Some(1), Some(2), Some(3), Some(12)]
        );
        let shims = found("src/lib.rs", "// shims\n", &[refused("shim", "no")]);
        assert_eq!(Finding::rendered(&shims), ["src/lib.rs:1: shim: no"]);
    }

    #[test]
    fn an_exception_is_a_path_from_the_root_with_one_and_many_segment_wildcards() {
        for (pattern, path, holds) in [
            ("src/lib.rs", "src/lib.rs", true),
            ("src/lib.rs", "src/lib.rsx", false),
            ("plans/**", "plans/083.md", true),
            ("plans/**", "plans", true),
            ("plans/**", "docs/plans/083.md", false),
            ("**/vcs/**", "crates/core/src/vcs/hg.rs", true),
            ("**/vcs/**", "vcs/hg.rs", true),
            ("**/vcs/**", "crates/core/src/vcsx/hg.rs", false),
            ("src/*", "src/x", true),
            ("src/*.toml", "src/a.toml", true),
            ("src/*.toml", "src/a/b.toml", false),
            ("src/*.rs", "src/é.rs", true),
            ("src/a*b.rs", "src/ab.rs", true),
            ("src/a*b.rs", "src/xab.rs", false),
            ("proofs/law?_*.rs", "proofs/law3_merge.rs", true),
            ("proofs/law?_*.rs", "proofs/law_merge.rs", false),
            ("proofs/law?_*.rs", "proofs/law12_merge.rs", false),
            ("proofs/la?", "proofs/laé", true),
        ] {
            assert_eq!(globbed(pattern, path), holds, "{pattern} against {path}");
        }
        assert!(
            segments(&["a".into(), "**".into()], &["a".into()]),
            "`**` stands for none too"
        );
        assert!(
            !mentions("see .dvc", "dvc", Counts::AsWord)
                && mentions("see .dvc", "dvc", Counts::Anywhere)
        );
        let listed = [
            Forbidden {
                except: vec!["**/vcs/**".to_string()],
                ..refused("mercurial", "describe the behaviour")
            },
            refused("§", "cite the file"),
        ];
        assert_eq!(
            applying(&listed, "src/vcs/hg.rs"),
            [refused("§", "cite the file")]
        );
        assert_eq!(applying(&listed, "src/lib.rs"), listed);
    }

    #[test]
    fn a_phrase_with_an_in_scope_is_refused_only_there_and_except_still_wins() {
        let scoped = Forbidden {
            within: vec!["crates/core/**".to_string()],
            except: vec!["crates/core/src/vcs/**".to_string()],
            ..refused("tokio", "the core stays runtime-free")
        };
        let listed = [scoped.clone()];
        assert_eq!(applying(&listed, "crates/core/src/lib.rs"), [scoped]);
        assert_eq!(applying(&listed, "crates/cli/src/main.rs"), []);
        assert_eq!(applying(&listed, "crates/core/src/vcs/git.rs"), []);
    }

    fn debt_in(dir: &std::path::Path) -> Vec<String> {
        Finding::rendered(&inspect(&shimmed(dir)).unwrap().debt)
    }

    #[test]
    fn a_listed_phrase_is_found_on_its_line_whatever_its_case() {
        let listed = [
            refused("for compatibility", "say what it does instead"),
            refused("§", "cite the file, not a plan section"),
        ];
        let src = "fn f() {}\n// Kept For Compatibility with v1\n// see §3.2\n";
        assert_eq!(
            Finding::rendered(&found("src/lib.rs", src, &listed)),
            [
                "src/lib.rs:2: for compatibility: say what it does instead",
                "src/lib.rs:3: §: cite the file, not a plan section",
            ]
        );
        assert_eq!(found("src/lib.rs", src, &[refused("  ", "no")]), Vec::new());
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn the_gate_walks_every_source_file_and_refuses_with_nothing_listed() {
        let dir = crate::testdir::tree(
            "phrases-tree",
            &[
                ("src/lib.rs", SHIM),
                ("notes.toml", "# nothing to see\n"),
                ("plans/shim.toml", "# the legacy shim, planned\n"),
            ],
        );
        assert_eq!(debt_in(&dir), [SHIM_FOUND]);
        let absent = dir.join("absent");
        assert_eq!(
            inspect(&shimmed(&absent)).unwrap_err(),
            format!(
                "cannot read {}: {}",
                absent.display(),
                std::fs::read_dir(&absent).unwrap_err()
            )
        );
        let none = Ctx::at(&dir);
        assert_eq!(
            inspect(&none).unwrap_err(),
            "no phrase is listed under `forbidden` in .chock/config.json"
        );
        let blank = Ctx {
            forbidden: vec![refused("", "nothing")],
            ..Ctx::at(&dir)
        };
        assert_eq!(
            inspect(&blank).unwrap_err(),
            "a `forbidden` entry has no text, which would match every line"
        );
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "Miri prints the code of an OS error twice")]
    fn bytes_that_are_not_text_are_passed_over_and_a_file_that_cannot_be_read_refuses() {
        let dir = crate::testdir::make("phrases-unreadable");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/lib.rs"), "// a legacy shim\n").unwrap();
        std::fs::write(dir.join("src/bytes.rs"), [0xff, 0xfe, 0x00]).unwrap();
        assert_eq!(debt_in(&dir), [SHIM_FOUND]);
        std::os::unix::fs::symlink(dir.join("nowhere"), dir.join("src/gone.rs")).unwrap();
        assert_eq!(
            inspect(&shimmed(&dir)).unwrap_err(),
            "src/gone.rs: No such file or directory (os error 2)"
        );
    }
}
