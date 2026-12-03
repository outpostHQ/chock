//! What is like some code, and what two places have in common.

use std::cmp::Reverse;
use std::path::{Component, Path};

use super::asked::Lines;
use super::find::{Limits, Span, of};
use super::group::Place;
use super::plan::{Side, compare};
use super::report::{Alike, At, Likes, Two};
use super::{File, Tree, lang, text};

/// Tokens in a row that start a match with code that was asked about.
const GRAM: usize = 8;

/// The tokens of a file that start on some lines.
fn span(file: &File, lines: &Lines) -> Span {
    let before = |last: u32| file.tokens.partition_point(|token| token.line < last);
    before(lines.first)..before(lines.last.saturating_add(1))
}

/// Reads one file under `root`.
fn opened(root: &Path, shown: &str) -> Result<File, String> {
    let mut parts = Path::new(shown).components();
    if !parts.all(|part| matches!(part, Component::Normal(_) | Component::CurDir)) {
        return Err(format!("`{shown}` is not a path from the root of the tree"));
    }
    let lang = lang(shown).ok_or_else(|| format!("chock reads no code in {shown}"))?;
    let bytes = std::fs::read(root.join(shown));
    let bytes = bytes.map_err(|why| format!("cannot read {shown}: {why}"))?;
    let source = text(bytes).ok_or_else(|| format!("{shown} is not text"))?;
    Ok(File::of(shown, lang, source))
}

/// What in a tree is like some lines of a file in it.
///
/// # Errors
///
/// When the file cannot be read, or its lines hold no code.
pub(crate) fn like(
    tree: Tree,
    root: &Path,
    lines: &Lines,
    limits: Limits,
) -> Result<Likes, String> {
    let mut file = opened(root, &lines.file)?;
    file.tokens = of(&file.tokens, span(&file, lines)).to_vec();
    let said = format!("{}:{}-{}", lines.file, lines.first, lines.last);
    found(tree, file, &said, limits)
}

/// What in a tree is like some code that is not in it.
///
/// # Errors
///
/// When chock does not read the language, or the code is empty.
pub(crate) fn draft(
    tree: Tree,
    ending: &str,
    code: String,
    limits: Limits,
) -> Result<Likes, String> {
    let name = format!("draft.{ending}");
    let lang = lang(&name).ok_or_else(|| format!("chock reads no `{ending}` code"))?;
    let file = File::of("", lang, code);
    found(tree, file, "the draft", limits)
}

fn found(mut tree: Tree, asked: File, said: &str, limits: Limits) -> Result<Likes, String> {
    let ends = asked.tokens.first().zip(asked.tokens.last());
    let Some((first, last)) = ends.filter(|_| asked.tokens.len() >= GRAM) else {
        return Err(format!("{said} has too little code to look for"));
    };
    let (own, lines) = (asked.shown.clone(), (first.line, last.line));
    let fewest = asked.tokens.len().saturating_mul(3).checked_div(5);
    let most = limits.tokens.max(GRAM);
    let fewest = fewest.unwrap_or_default().clamp(GRAM, most);
    let limits = Limits {
        gram: GRAM,
        lines: 1,
        tokens: fewest,
        ..limits
    };
    let mine = tree.files.len();
    tree.files.push(asked);
    let mut rows: Vec<(usize, Place, Alike)> = Vec::new();
    for pair in tree.pairs(limits, Some(mine)) {
        let place = Place::of(pair.files.0, &pair.left());
        let there = At::of(&tree, &place);
        let itself = there.file == own && meet(lines, (there.line, there.end_line));
        if pair.files.0 == mine || itself {
            continue;
        }
        let like = tree
            .files
            .get(mine)
            .map_or((0, 0), |file| file.lines(&pair.right()));
        let alike = Alike {
            likeness: pair.likeness.word(),
            shared_tokens: pair.shared(),
            at: there,
            like,
        };
        rows.push((pair.shared(), place, alike));
    }
    rows.sort_by_key(|(shared, place, _)| (Reverse(*shared), place.clone()));
    let mut kept: Vec<(Place, Alike)> = Vec::new();
    for (_, place, alike) in rows {
        if kept.iter().all(|(other, _)| other.overlap(&place) == 0) {
            kept.push((place, alike));
        }
    }
    Ok(Likes {
        chock: env!("CARGO_PKG_VERSION").to_string(),
        like: said.to_string(),
        places: kept.into_iter().map(|(_, alike)| alike).collect(),
    })
}

/// Whether two stretches of lines share a line.
fn meet((first, last): (u32, u32), (start, end): (u32, u32)) -> bool {
    first <= end && start <= last
}

/// What two places have in common.
///
/// # Errors
///
/// When a place cannot be read, or the two cannot be compared.
pub(crate) fn two(root: &Path, left: &Lines, right: &Lines) -> Result<Two, String> {
    let files = (opened(root, &left.file)?, opened(root, &right.file)?);
    let side = |file, lines| Side::of(file, span(file, lines));
    let sides = (side(&files.0, left), side(&files.1, right));
    let found = compare(&sides.0, &sides.1)?;
    let place = |side: &Side<'_>| {
        let (line, end_line) = side.file.lines(&side.span);
        At {
            file: side.file.shown.clone(),
            line,
            end_line,
        }
    };
    Ok(Two::of((place(&sides.0), place(&sides.1)), &found))
}

#[cfg(test)]
mod tests {
    use super::super::find::LIMITS;
    use super::super::lex::Lang;
    use super::super::samples::{COPY, code, tree};
    use super::*;

    fn lines(file: &str, first: u32, last: u32) -> Lines {
        Lines {
            file: file.to_string(),
            first,
            last,
        }
    }

    fn said(likes: &Likes) -> Vec<String> {
        let place = |place: &Alike| {
            let (first, last) = place.like;
            format!(
                "{} {} {} of {first}-{last}",
                place.at.said(),
                place.likeness,
                place.shared_tokens
            )
        };
        likes.places.iter().map(place).collect()
    }

    fn drafted(files: &[(&str, &str)], ending: &str, code: &str) -> Result<Vec<String>, String> {
        draft(tree(files), ending, code.to_string(), LIMITS).map(|likes| said(&likes))
    }

    #[test]
    fn a_draft_is_compared_with_every_file() {
        let more = format!("{}{COPY}", code(4, 3));
        let renamed = COPY.replace("total", "sum");
        let files = [
            ("a.rs", more.as_str()),
            ("b.rs", renamed.as_str()),
            ("c.rs", "x();\n"),
        ];
        assert_eq!(
            drafted(&files, "rs", COPY),
            Ok(vec![
                "a.rs:4-8 identical 53 of 1-5".to_string(),
                "b.rs:1-5 renamed 53 of 1-5".to_string()
            ])
        );
        assert_eq!(drafted(&files, "py", COPY), Ok(Vec::new()));
        let likes = draft(tree(&files), "rs", COPY.to_string(), LIMITS).unwrap();
        assert_eq!(
            (likes.like.as_str(), likes.chock.as_str()),
            ("the draft", env!("CARGO_PKG_VERSION"))
        );
    }

    #[test]
    fn a_draft_in_a_language_that_chock_does_not_read_is_no_draft() {
        assert_eq!(
            drafted(&[], "md", COPY),
            Err("chock reads no `md` code".to_string())
        );
        assert_eq!(
            drafted(&[], "rs", "a b c d e f g"),
            Err("the draft has too little code to look for".to_string())
        );
        assert_eq!(drafted(&[], "rs", "a b c d e f g h"), Ok(Vec::new()));
    }

    /// A short draft is asked for with lower floors than a copy of the gate has.
    #[test]
    fn a_short_draft_is_like_a_part_of_a_file() {
        let short = "let total = add(price, tax);\n";
        assert_eq!(
            drafted(&[("a.rs", COPY)], "rs", short),
            Ok(vec!["a.rs:1-1 identical 10 of 1-1".to_string()])
        );
        let two = COPY.lines().take(2).collect::<Vec<_>>().join("\n");
        assert_eq!(
            drafted(&[("a.rs", COPY)], "rs", &two),
            Ok(vec!["a.rs:1-2 identical 21 of 1-2".to_string()])
        );
    }

    #[test]
    fn each_place_is_there_once_with_its_best_match() {
        let twice = format!("{COPY}{COPY}");
        assert_eq!(
            drafted(&[("a.rs", &twice)], "rs", COPY),
            Ok(vec![
                "a.rs:1-5 identical 53 of 1-5".to_string(),
                "a.rs:6-10 identical 53 of 1-5".to_string()
            ])
        );
        let draft = format!("{COPY}{}", COPY.replace("total", "sum"));
        let found = drafted(&[("a.rs", COPY)], "rs", &draft);
        assert_eq!(found, Ok(vec!["a.rs:1-5 identical 53 of 1-5".to_string()]));
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn the_lines_of_a_file_are_like_other_places_and_not_like_themselves() {
        let second = format!("one();\n{COPY}two();\n{COPY}");
        let files = [("in/a.rs", COPY), ("b.rs", second.as_str())];
        let root = crate::testdir::tree("copies-like", &files);
        let liked = |file: &str, first, last| {
            let found = like(tree(&files), &root, &lines(file, first, last), LIMITS);
            found.map(|likes| said(&likes))
        };
        assert_eq!(
            liked("in/a.rs", 1, 5),
            Ok(vec![
                "b.rs:2-6 identical 53 of 1-5".to_string(),
                "b.rs:8-12 identical 53 of 1-5".to_string()
            ])
        );
        assert_eq!(
            liked("b.rs", 2, 6),
            Ok(vec![
                "in/a.rs:1-5 identical 53 of 2-6".to_string(),
                "b.rs:8-12 identical 53 of 2-6".to_string()
            ])
        );
        let first = liked("b.rs", 8, 12).unwrap().into_iter().next();
        assert_eq!(first.as_deref(), Some("in/a.rs:1-5 identical 53 of 8-12"));
        assert_eq!(
            liked("b.rs", 1, 1),
            Err("b.rs:1-1 has too little code to look for".to_string())
        );
        let found = like(tree(&files), &root, &lines("b.rs", 2, 6), LIMITS).unwrap();
        assert_eq!(found.like, "b.rs:2-6");
        assert!(
            meet((1, 5), (5, 9)) && meet((5, 9), (1, 5)),
            "one line is enough"
        );
        assert!(!meet((1, 4), (5, 9)) && !meet((6, 9), (1, 5)));
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_path_stays_in_the_tree() {
        let files = [("a.rs", COPY), ("b.md", ""), ("c.rs", "a\0b")];
        let root = crate::testdir::tree("copies-like-path", &files);
        let read = |file: &str| opened(&root, file).map(|file| file.tokens.len());
        assert_eq!(read("a.rs"), Ok(53));
        assert_eq!(read("./a.rs"), Ok(53));
        let absolute = root.join("a.rs").to_string_lossy().into_owned();
        for out in ["../a.rs", "in/../a.rs", absolute.as_str()] {
            let why = format!("`{out}` is not a path from the root of the tree");
            assert_eq!(read(out), Err(why));
        }
        assert_eq!(read("b.md"), Err("chock reads no code in b.md".to_string()));
        assert_eq!(read("c.rs"), Err("c.rs is not text".to_string()));
        assert!(
            read("none.rs")
                .unwrap_err()
                .starts_with("cannot read none.rs: ")
        );
    }

    #[test]
    fn the_tokens_of_some_lines_are_those_that_start_on_them() {
        let file = File::of("a.rs", Lang::Rust, "a\nb c\n\nd\n".to_string());
        assert_eq!(span(&file, &lines("a.rs", 1, 1)), 0..1);
        assert_eq!(span(&file, &lines("a.rs", 2, 3)), 1..3);
        assert_eq!(span(&file, &lines("a.rs", 3, 3)), 3..3);
        assert_eq!(span(&file, &lines("a.rs", 2, u32::MAX)), 1..4);
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn two_places_are_compared_wherever_they_are() {
        let second = format!("one();\n{}", COPY.replace("limit", "most"));
        let files = [
            ("a.rs", COPY),
            ("b.rs", second.as_str()),
            ("c.rs", "// none\n"),
        ];
        let root = crate::testdir::tree("copies-two", &files);
        let found = two(&root, &lines("a.rs", 1, 5), &lines("b.rs", 2, 9)).unwrap();
        assert_eq!(found.likeness, Some("renamed"));
        assert_eq!(
            (found.left.said(), found.right.said()),
            ("a.rs:1-5".to_string(), "b.rs:2-6".to_string())
        );
        let first = found
            .values
            .first()
            .map(|value| (value.left.as_str(), value.lines));
        assert_eq!(first, Some(("limit", (2, 3))));
        let empty = Err("a place to compare has no code in it".to_string());
        assert_eq!(
            two(&root, &lines("a.rs", 1, 5), &lines("c.rs", 1, 1)),
            empty
        );
        assert!(two(&root, &lines("a.rs", 1, 5), &lines("none.rs", 1, 1)).is_err());
        assert!(two(&root, &lines("none.rs", 1, 5), &lines("a.rs", 1, 1)).is_err());
    }
}
