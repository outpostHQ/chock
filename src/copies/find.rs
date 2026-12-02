//! Pairs of places that say the same: a copy, a copy with other names, or a copy with edits.

mod sides;

use std::cmp::{max_by_key, min_by_key};
use std::collections::HashMap;
use std::ops::Range;

use super::lex::{Kind, Lang, Token, mixed};
use sides::Sides;

/// What a comparison reads of a file.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Code<'a> {
    pub(crate) lang: Lang,
    pub(crate) tokens: &'a [Token],
}

/// The least a copy has, and which copies count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Limits {
    /// Tokens in a row that start a match.
    pub(crate) gram: usize,
    /// Tokens the two places share.
    pub(crate) tokens: usize,
    /// Lines of code in each place.
    pub(crate) lines: usize,
    /// Whether code in one language matches code in another.
    pub(crate) across: bool,
    /// Whether places that agree only in shape count.
    pub(crate) shapes: bool,
}

impl Limits {
    /// These limits with another least number of tokens. A match starts with fewer tokens than it
    /// has, so the start gets smaller too.
    pub(crate) fn at_least(self, tokens: usize) -> Self {
        Self {
            gram: self.gram.min(tokens).max(4),
            tokens,
            ..self
        }
    }
}

/// The limits of the gate, and of a command that names none.
pub(crate) const LIMITS: Limits = Limits {
    gram: 16,
    tokens: 25,
    lines: 4,
    across: false,
    shapes: false,
};

/// Equal windows past this many are compared only with their neighbors: a row of a table repeats
/// thousands of times, and each place still reaches every other one through its neighbors.
const CROWD: usize = 50;

/// How many neighbors a window of a crowd is compared with.
const NEIGHBORS: usize = 4;

/// Tokens of a file, from the first up to the last.
pub(crate) type Span = Range<usize>;

/// Tokens in a row that have the same shape in both places.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Run {
    pub(crate) left: usize,
    pub(crate) right: usize,
    pub(crate) len: usize,
}

impl Run {
    /// The tokens of the run in the first place.
    fn on_left(&self) -> Span {
        self.left..self.left.saturating_add(self.len)
    }

    /// The tokens of the run in the second place.
    fn on_right(&self) -> Span {
        self.right..self.right.saturating_add(self.len)
    }

    /// Its token pairs, in order: the token of each place.
    fn pairs(&self) -> impl DoubleEndedIterator<Item = (usize, usize)> {
        let Self { left, right, len } = *self;
        (0..len).map(move |at| (left.saturating_add(at), right.saturating_add(at)))
    }
}

/// How alike two places are, most alike first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Likeness {
    /// The same tokens.
    Identical,
    /// The same shape, with other names or values that change the same way each time.
    Renamed,
    /// A copy that was edited.
    Edited,
    /// The same shape, with other content.
    Shape,
}

impl Likeness {
    /// The word a report has for it.
    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::Identical => "identical",
            Self::Renamed => "renamed",
            Self::Edited => "edited",
            Self::Shape => "shape",
        }
    }
}

/// Two places that say the same.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Pair {
    /// The file of each place.
    pub(crate) files: (usize, usize),
    /// What both places share, in order; never empty.
    pub(crate) runs: Vec<Run>,
    pub(crate) likeness: Likeness,
}

impl Pair {
    /// Whether both places of `other` are in the places of this pair.
    fn covers(&self, other: &Self) -> bool {
        let holds =
            |outer: &Span, inner: &Span| outer.start <= inner.start && inner.end <= outer.end;
        holds(&self.left(), &other.left()) && holds(&self.right(), &other.right())
    }

    pub(crate) fn left(&self) -> Span {
        self.over(Run::on_left)
    }

    pub(crate) fn right(&self) -> Span {
        self.over(Run::on_right)
    }

    /// From the start of the first run to the end of the last, on one side.
    fn over(&self, side: fn(&Run) -> Span) -> Span {
        let start = self.runs.first().map_or(0, |run| side(run).start);
        start..self.runs.last().map_or(start, |run| side(run).end)
    }

    /// The tokens of the wider place.
    pub(crate) fn width(&self) -> usize {
        self.left().len().max(self.right().len())
    }

    /// Tokens the two places share.
    pub(crate) fn shared(&self) -> usize {
        self.runs.iter().map(|run| run.len).sum()
    }
}

/// Every pair of places in `files` that say the same, or only those with a place in the file `of`.
/// The same `files` in the same order always have the same answer.
pub(crate) fn pairs(files: &[Code<'_>], limits: Limits, of: Option<usize>) -> Vec<Pair> {
    let seeds = seeds(files, limits, of);
    let mut found: Vec<Pair> = seeds
        .chunk_by(|x, y| (x.left, x.right) == (y.left, y.right))
        .flat_map(|seeds| between(files, seeds, limits))
        .collect();
    found.sort_by_key(|pair| (pair.files, pair.left().start, pair.right().start));
    found
}

/// A window of tokens in one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Window {
    shape: u64,
    file: usize,
    at: usize,
}

/// Two windows with the same shape. The order keeps the seeds on one diagonal of two files together.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Seed {
    left: usize,
    right: usize,
    shift: i64,
    at: usize,
}

/// What a token is to a comparison that does not read content.
fn shape(token: &Token) -> u64 {
    match token.kind {
        Kind::Name => 1,
        Kind::Number => 2,
        Kind::Text => 3,
        Kind::Word | Kind::Mark => token.text | 16,
    }
}

fn windows(files: &[Code<'_>], limits: Limits) -> Vec<Window> {
    let mut found = Vec::new();
    for (file, code) in files.iter().enumerate() {
        let shapes: Vec<u64> = code.tokens.iter().map(shape).collect();
        let lang = if limits.across { 0 } else { tag(code.lang) };
        found.extend(shapes.windows(limits.gram).enumerate().map(|(at, shapes)| {
            let shape = shapes.iter().fold(lang, |hash, next| mixed(hash, *next));
            Window { shape, file, at }
        }));
    }
    found.sort_unstable();
    found
}

/// A number for a language, so equal windows of two languages differ.
fn tag(lang: Lang) -> u64 {
    super::lex::hash(format!("{lang:?}").as_bytes())
}

fn seeds(files: &[Code<'_>], limits: Limits, of: Option<usize>) -> Vec<Seed> {
    let windows = windows(files, limits);
    let same = windows.chunk_by(|x, y| x.shape == y.shape);
    let mut found: Vec<Seed> = same
        .flat_map(|same| crowd(files, same, limits, of))
        .collect();
    found.sort_unstable();
    found.dedup();
    found
}

/// The seeds of windows with one shape: each with each, or in a crowd each with its neighbors.
fn crowd(files: &[Code<'_>], same: &[Window], limits: Limits, of: Option<usize>) -> Vec<Seed> {
    if let Some(of) = of {
        return with(same, of, limits);
    }
    let crowded = same.len() > CROWD;
    let reach = if crowded { NEIGHBORS } else { same.len() };
    let sorted = by_text(files, if crowded { same } else { &[] }, limits);
    [near(same, reach, limits), near(&sorted, NEIGHBORS, limits)].concat()
}

/// Each window of the file `of` with each window that is equal to it.
fn with(same: &[Window], of: usize, limits: Limits) -> Vec<Seed> {
    let asked = same.iter().filter(|window| window.file == of);
    let each = |window: &Window| {
        let seeds = same
            .iter()
            .filter_map(|other| seed(*window, *other, limits));
        seeds.collect::<Vec<Seed>>()
    };
    asked.take(CROWD).flat_map(each).collect()
}

/// Each window with the `reach` windows after it.
fn near(same: &[Window], reach: usize, limits: Limits) -> Vec<Seed> {
    let after = |(at, window): (usize, &Window)| {
        let others = same.iter().skip(at.saturating_add(1)).take(reach);
        let seeds = others.filter_map(|other| seed(*window, *other, limits));
        seeds.collect::<Vec<Seed>>()
    };
    same.iter().enumerate().flat_map(after).collect()
}

/// A crowd in the order of what it says, so windows that say the same are neighbors.
fn by_text(files: &[Code<'_>], same: &[Window], limits: Limits) -> Vec<Window> {
    let text = |window: &Window| {
        let window_tokens = window.at..window.at.saturating_add(limits.gram);
        let tokens = of(tokens_of(files, window.file), window_tokens);
        tokens.iter().fold(0, |hash, token| mixed(hash, token.text))
    };
    let mut said: Vec<(u64, Window)> = same.iter().map(|window| (text(window), *window)).collect();
    said.sort_unstable();
    said.into_iter().map(|(_, window)| window).collect()
}

/// The tokens of a file, or none where there is no such file.
fn tokens_of<'a>(files: &[Code<'a>], file: usize) -> &'a [Token] {
    files.get(file).map_or(&[], |code| code.tokens)
}

/// The tokens of `span`, or none where `tokens` does not reach that far.
pub(super) fn of(tokens: &[Token], span: Span) -> &[Token] {
    tokens.get(span).unwrap_or_default()
}

/// Two windows as a seed; none where they share a token.
fn seed(one: Window, other: Window, limits: Limits) -> Option<Seed> {
    let order = |window: &Window| (window.file, window.at);
    let (left, right) = (min_by_key(one, other, order), max_by_key(one, other, order));
    let apart = left.file != right.file || right.at.saturating_sub(left.at) >= limits.gram;
    let shift = signed(right.at).saturating_sub(signed(left.at));
    apart.then_some(Seed {
        left: left.file,
        right: right.file,
        shift,
        at: left.at,
    })
}

fn signed(value: usize) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

/// The pairs of places between two files, or in one, from the seeds they share.
fn between(files: &[Code<'_>], seeds: &[Seed], limits: Limits) -> Vec<Pair> {
    let sides = seeds.first().map(|first| Sides::of(files, first, limits));
    sides.map_or_else(Vec::new, |sides| sides.found(&sides.runs(seeds)))
}

/// How many lines hold a token.
pub(super) fn lines(tokens: &[Token]) -> usize {
    tokens.chunk_by(|x, y| x.line == y.line).count()
}

/// The names that change the same way each time, with what each becomes. One use shows no way, so
/// a name counts from its second use.
pub(super) fn renames<'a>(
    aligned: impl Iterator<Item = (&'a Token, &'a Token)>,
) -> HashMap<u64, u64> {
    let (mut there, mut back) = (Votes::new(), Votes::new());
    for (left, right) in aligned.filter(|(left, _)| left.kind == Kind::Name) {
        vote(&mut there, left.text, right.text);
        vote(&mut back, right.text, left.text);
    }
    let becomes = |from: &u64, to: &HashMap<u64, usize>| {
        let (name, uses) = most(to)?;
        let mutual = most(back.get(&name)?)?.0 == *from;
        (name != *from && uses > 1 && mutual).then_some((*from, name))
    };
    there
        .iter()
        .filter_map(|(from, to)| becomes(from, to))
        .collect()
}

type Votes = HashMap<u64, HashMap<u64, usize>>;

/// One more vote for `from` becoming `to`.
fn vote(votes: &mut Votes, from: u64, to: u64) {
    let count = votes.entry(from).or_default().entry(to).or_default();
    *count = count.saturating_add(1);
}

/// The name with the most votes; of two that tie, the one with the larger hash.
fn most(votes: &HashMap<u64, usize>) -> Option<(u64, usize)> {
    let best = votes.iter().max_by_key(|(name, uses)| (**uses, **name))?;
    Some((*best.0, *best.1))
}

#[cfg(test)]
mod tests {
    use super::super::samples::{COPY, Dice, SEEDS, code, paired, tree};
    use super::super::{Tree, lex};
    use super::sides::{GAP, Sides, cut, heaviest, weight, widest_gap};
    use super::*;
    use std::collections::BTreeSet;

    /// Each pair as its likeness and the first and last line of both places.
    fn rows(tree: &Tree, pairs: &[Pair]) -> Vec<String> {
        let place = |file: usize, span: &Span| {
            let file = &tree.files[file];
            let (first, last) = file.lines(span);
            format!("{}:{first}-{last}", file.shown)
        };
        let row = |pair: &Pair| {
            let (left, right) = (
                place(pair.files.0, &pair.left()),
                place(pair.files.1, &pair.right()),
            );
            format!("{} {left} {right}", pair.likeness.word())
        };
        pairs.iter().map(row).collect()
    }

    fn found(files: &[(&str, &str)]) -> Vec<String> {
        let (tree, pairs) = paired(files);
        rows(&tree, &pairs)
    }

    /// `COPY` with one word as another.
    fn with(from: &str, to: &str) -> String {
        assert!(COPY.contains(from));
        COPY.replace(from, to)
    }

    #[test]
    fn the_limits_are_those_of_the_gate() {
        let limits = (
            LIMITS.gram,
            LIMITS.tokens,
            LIMITS.lines,
            LIMITS.across,
            LIMITS.shapes,
        );
        assert_eq!(limits, (16, 25, 4, false, false));
        let least = |tokens| (LIMITS.at_least(tokens).gram, LIMITS.at_least(tokens).tokens);
        assert_eq!(least(100), (16, 100));
        assert_eq!(least(10), (10, 10));
        assert_eq!(least(1), (4, 1));
        assert_eq!(LIMITS.at_least(10).lines, LIMITS.lines);
    }

    #[test]
    fn a_copy_is_found_in_another_file_and_in_the_same_one() {
        assert_eq!(
            found(&[("a.rs", COPY), ("b.rs", COPY)]),
            ["identical a.rs:1-5 b.rs:1-5"]
        );
        let twice = format!("{COPY}one();\n{COPY}");
        assert_eq!(found(&[("a.rs", &twice)]), ["identical a.rs:1-5 a.rs:7-11"]);
        assert_eq!(found(&[("a.rs", COPY)]), [""; 0]);
        assert_eq!(found(&[]), [""; 0]);
    }

    #[test]
    fn names_that_change_the_same_way_each_time_are_a_renamed_copy() {
        let renamed = with("total", "sum").replace("row", "line");
        assert_eq!(
            found(&[("a.rs", COPY), ("b.rs", &renamed)]),
            ["renamed a.rs:1-5 b.rs:1-5"]
        );
        let one = with("limit", "most");
        assert_eq!(
            found(&[("a.rs", COPY), ("b.rs", &one)]),
            ["renamed a.rs:1-5 b.rs:1-5"]
        );
    }

    #[test]
    fn code_with_the_same_shape_and_other_content_is_no_copy_unless_shapes_are_asked_for() {
        let mut other = COPY.to_string();
        let once = [
            "total", "add", "price", "tax", "limit", "refuse", "store", "put",
        ];
        for (number, word) in once.iter().enumerate() {
            other = other.replacen(word, &format!("w{number}"), 1);
        }
        let each = ["fee", "rows", "row", "print", "paid", "total", "store"];
        for (number, word) in each.iter().enumerate() {
            other = other.replace(word, &format!("v{number}"));
        }
        let files = [("a.rs", COPY), ("b.rs", other.as_str())];
        assert_eq!(found(&files), [""; 0]);
        let tree = tree(&files);
        let limits = Limits {
            shapes: true,
            ..LIMITS
        };
        assert_eq!(
            rows(&tree, &tree.pairs(limits, None)),
            ["shape a.rs:1-5 b.rs:1-5"]
        );
        let same = super::super::samples::tree(&[("a.rs", COPY), ("b.rs", COPY)]);
        assert_eq!(
            rows(&same, &same.pairs(limits, None)),
            ["identical a.rs:1-5 b.rs:1-5"]
        );
    }

    #[test]
    fn an_edit_in_the_middle_leaves_one_copy() {
        let more = format!("{COPY}{}", with("total", "other").replace("paid", "due"));
        let lines: Vec<&str> = more.lines().collect();
        let mut edited = lines.clone();
        edited.insert(5, "audit.log(when, who);");
        let edited = edited.join("\n");
        let rows = found(&[("a.rs", &more), ("b.rs", &edited)]);
        assert!(
            rows.contains(&"edited a.rs:1-10 b.rs:1-11".to_string()),
            "{rows:?}"
        );
    }

    #[test]
    fn a_copy_has_a_least_number_of_tokens_and_of_lines() {
        let least = "let a = f(b, 1);\nlet c = g(a, 2);\nx +=\ny;";
        let pair = |source: &str| found(&[("a.rs", source), ("b.rs", source)]);
        assert_eq!(pair(least), ["identical a.rs:1-4 b.rs:1-4"]);
        assert_eq!(pair(least.trim_end_matches(';')), [""; 0]);
        assert_eq!(pair(&least.replace("=\ny", "= y")), [""; 0]);
        let files = tree(&[("a.rs", least), ("b.rs", least)]);
        let pairs = |limits: Limits| rows(&files, &files.pairs(limits, None));
        assert_eq!(pairs(Limits { lines: 5, ..LIMITS }), [""; 0]);
        assert_eq!(pairs(LIMITS.at_least(26)), [""; 0]);
        assert_eq!(pairs(LIMITS.at_least(25)), ["identical a.rs:1-4 b.rs:1-4"]);
        let wide = tree(&[("a.rs", least), ("b.rs", &least.replace('\n', " "))]);
        assert_eq!(wide.pairs(LIMITS, None), []);
        let wide = tree(&[("a.rs", &least.replace('\n', " ")), ("b.rs", least)]);
        assert_eq!(wide.pairs(LIMITS, None), []);
    }

    #[test]
    fn two_lists_of_the_same_shape_with_few_words_alike_are_no_copy() {
        let list = |name: &str, check: &str, values: [&str; 4]| -> String {
            let row = |value: &str| {
                format!(
                    "t.assert({name}(\"{value}\"), qt.{check}, {});\n",
                    value.len()
                )
            };
            values.map(row).concat()
        };
        let first = list(
            "minor",
            "equals",
            ["go1.17", "go1.16.7", "go1.17beta1", "asdfadf"],
        );
        let second = list(
            "collect",
            "has_len",
            ["", "json/*.json", "*.json", "**/x.xml"],
        );
        assert_eq!(found(&[("a.rs", &first), ("b.rs", &second)]), [""; 0]);
        assert_eq!(
            found(&[("a.rs", &first), ("b.rs", &first)]),
            ["identical a.rs:1-4 b.rs:1-4"]
        );
        let rows = |name: &str, values: [u8; 4]| {
            values
                .map(|value| format!("{name}.put(b, {value});\n"))
                .concat()
        };
        let six = found(&[
            ("a.rs", &rows("a", [1, 2, 3, 4])),
            ("b.rs", &rows("c", [1, 2, 3, 4])),
        ]);
        assert_eq!(six, ["renamed a.rs:1-4 b.rs:1-4"]);
        let five = found(&[
            ("a.rs", &rows("a", [1, 2, 3, 3])),
            ("b.rs", &rows("c", [1, 2, 3, 3])),
        ]);
        assert_eq!(five, [""; 0]);
    }

    #[test]
    fn two_windows_are_a_seed_where_they_share_no_token() {
        let window = |file, at| Window { shape: 1, file, at };
        let seeded = |one, other| {
            let found = seed(one, other, LIMITS);
            found.map(|seed| (seed.left, seed.right, seed.shift, seed.at))
        };
        let gram = LIMITS.gram;
        assert_eq!(seeded(window(1, 5), window(0, 9)), Some((0, 1, -4, 9)));
        assert_eq!(seeded(window(0, 3), window(1, 3)), Some((0, 1, 0, 3)));
        let apart = Some((0, 0, signed(gram), 0));
        assert_eq!(seeded(window(0, gram), window(0, 0)), apart);
        assert_eq!(seeded(window(0, 0), window(0, gram - 1)), None);
    }

    #[test]
    fn a_window_has_the_shape_of_its_language_unless_languages_are_compared() {
        let tokens = lex::tokens(COPY, Lang::Rust);
        let code = |lang| Code {
            lang,
            tokens: &tokens,
        };
        let files = [code(Lang::Rust), code(Lang::Js)];
        let shapes = |limits| {
            let found = windows(&files, limits)
                .into_iter()
                .filter(|window| window.at == 0);
            found.map(|window| window.shape).collect::<Vec<u64>>()
        };
        let apart = shapes(LIMITS);
        assert_ne!(apart[0], apart[1]);
        let across = shapes(Limits {
            across: true,
            ..LIMITS
        });
        assert_eq!(across[0], across[1]);
    }

    #[test]
    fn two_languages_are_compared_only_when_asked() {
        let files = tree(&[("a.rs", COPY), ("b.js", COPY)]);
        assert_eq!(files.pairs(LIMITS, None), []);
        let across = Limits {
            across: true,
            ..LIMITS
        };
        assert_eq!(
            rows(&files, &files.pairs(across, None)),
            ["identical a.rs:1-5 b.js:1-5"]
        );
        let files = tree(&[("a.c", COPY), ("b.cpp", COPY)]);
        assert_eq!(
            rows(&files, &files.pairs(LIMITS, None)),
            ["identical a.c:1-5 b.cpp:1-5"]
        );
    }

    #[test]
    fn only_the_pairs_of_one_file_are_found_when_asked() {
        let files = [("a.rs", COPY), ("b.rs", COPY), ("c.rs", COPY)];
        let tree = tree(&files);
        let asked = |file| rows(&tree, &tree.pairs(LIMITS, file));
        let (ab, ac, bc) = (
            "identical a.rs:1-5 b.rs:1-5",
            "identical a.rs:1-5 c.rs:1-5",
            "identical b.rs:1-5 c.rs:1-5",
        );
        assert_eq!(asked(None), [ab, ac, bc]);
        assert_eq!(asked(Some(1)), [ab, bc]);
        assert_eq!(asked(Some(0)), [ab, ac]);
    }

    /// A row of a table repeats: each place still reaches each other one through its neighbors.
    #[test]
    #[cfg_attr(
        miri,
        ignore = "Miri takes too long over the 60 files that a crowd needs"
    )]
    fn a_crowd_is_compared_with_its_neighbors() {
        let names: Vec<String> = (0..60).map(|at| format!("f{at:02}.rs")).collect();
        let files: Vec<(&str, &str)> = names.iter().map(|name| (name.as_str(), COPY)).collect();
        let files_of = |pairs: Vec<Pair>| -> BTreeSet<(usize, usize)> {
            pairs.iter().map(|pair| pair.files).collect()
        };
        let pairs = |count: usize| -> BTreeSet<(usize, usize)> {
            files_of(tree(&files[..count]).pairs(LIMITS, None))
        };
        let near = |count: usize, reach: usize| -> BTreeSet<(usize, usize)> {
            let all = (0..count).flat_map(|one| (one + 1..count).map(move |other| (one, other)));
            all.filter(|(one, other)| other - one <= reach).collect()
        };
        assert_eq!(pairs(50), near(50, 50));
        assert_eq!(pairs(51), near(51, NEIGHBORS));
        let mut mixed = files.clone();
        let other = with("total", "sum").replace("paid", "due");
        for at in (0..60).step_by(10) {
            mixed[at].1 = other.as_str();
        }
        let tree = tree(&mixed);
        let found = tree.pairs(LIMITS, None);
        let holds = |x, y| found.iter().any(|pair| pair.files == (x, y));
        assert!(holds(0, 10) && holds(0, 40), "what says the same is near");
        assert!(!holds(0, 50));
        let asked: BTreeSet<(usize, usize)> = files_of(tree.pairs(LIMITS, Some(0)));
        assert_eq!(asked, (1..60).map(|other| (0, other)).collect());
    }

    #[test]
    fn a_file_with_a_crowd_of_its_own_asks_for_some_of_it() {
        let row = "let a = f(b, 1);\nlet c = g(a, 2);\nx +=\ny;\n";
        let files = tree(&[("a.rs", &row.repeat(60)), ("b.rs", row)]);
        let code = files.files.iter().map(|file| Code {
            lang: file.lang,
            tokens: &file.tokens,
        });
        let windows = windows(&code.collect::<Vec<_>>(), LIMITS);
        let crowds = windows.chunk_by(|one, other| one.shape == other.shape);
        let same = crowds.max_by_key(|same| same.len()).unwrap();
        let each = |of: usize, count: usize| -> Vec<Seed> {
            let asked = same.iter().copied().filter(|window| window.file == of);
            let seeds = |one| {
                same.iter()
                    .filter_map(move |other| seed(one, *other, LIMITS))
            };
            asked.take(count).flat_map(seeds).collect()
        };
        assert_eq!(super::with(same, 0, LIMITS), each(0, CROWD));
        assert_ne!(each(0, CROWD), each(0, usize::MAX), "only some of a crowd");
        assert_eq!(super::with(same, 1, LIMITS), each(1, usize::MAX));
    }

    #[test]
    fn a_run_that_reaches_into_its_own_copy_is_one_copy_after_the_other() {
        let row = "let a = f(b, 1);\nlet c = g(a, 2);\nx +=\ny;\n";
        let rows = found(&[("a.rs", &row.repeat(3))]);
        let (one, two, three) = ("a.rs:1-4", "a.rs:5-8", "a.rs:9-12");
        let same = |left, right| format!("identical {left} {right}");
        assert_eq!(rows, [same(one, two), same(one, three), same(two, three)]);
    }

    /// The contract: a copy that is over the floors is in some pair, whole, wherever it stands and
    /// with whatever names, as long as each name it changes has two uses.
    #[test]
    fn a_copy_over_the_floors_is_always_in_a_pair() {
        for seed in 1..=SEEDS {
            let mut dice = Dice::new(seed);
            let copy = code(seed * 10, 8);
            let mut other = copy.clone();
            let renamed = dice.roll(2) == 0;
            let names = (0..5).map(|number| (format!("n{}x{number}", seed * 10), number));
            let twice = names.filter(|(name, _)| renamed && copy.matches(name).count() > 1);
            for (name, number) in twice {
                other = other.replace(&name, &format!("r{number}"));
            }
            let around = |at: u64, lines| code(seed * 10 + at, lines);
            let (before, after) = (dice.roll(6), dice.roll(6));
            let left = format!("{}{copy}{}", around(1, before), around(2, after));
            let right = format!("{}{other}{}", around(3, after), around(4, before));
            let (tree, pairs) = paired(&[("a.rs", &left), ("b.rs", &right)]);
            let span = |file: usize, text: &str| {
                let file = &tree.files[file];
                let at = file.source.find(text).unwrap();
                let first = file.tokens.partition_point(|token| token.at < at);
                first
                    ..file
                        .tokens
                        .partition_point(|token| token.at < at + text.len())
            };
            let (x, y) = (span(0, &copy), span(1, &other));
            let holds =
                |outer: &Span, inner: &Span| outer.start <= inner.start && inner.end <= outer.end;
            let whole = |pair: &Pair| holds(&pair.left(), &x) && holds(&pair.right(), &y);
            assert!(
                pairs.iter().any(whole),
                "{seed}:\n{left}\n\n{right}\n{:?}",
                rows(&tree, &pairs)
            );
        }
    }

    /// The contract: every pair is over the floors, and no place holds a token of the other.
    #[test]
    fn every_pair_is_over_the_floors_with_two_places_that_are_apart() {
        for seed in 1..=SEEDS {
            let mut dice = Dice::new(seed);
            let mut source = || {
                let parts = (0..6)
                    .map(|_| code(u64::try_from(dice.roll(4)).unwrap() + 1, 3 + dice.roll(4)));
                parts.collect::<String>()
            };
            let (a, b) = (source(), source());
            let limits = Limits {
                shapes: seed % 2 == 0,
                ..LIMITS
            };
            let tree = tree(&[("a.rs", &a), ("b.rs", &b)]);
            let pairs = tree.pairs(limits, None);
            assert_eq!(pairs, tree.pairs(limits, None), "two runs have one answer");
            for pair in &pairs {
                let tokens = |file: usize, span: Span| &tree.files[file].tokens[span];
                let sides = [
                    tokens(pair.files.0, pair.left()),
                    tokens(pair.files.1, pair.right()),
                ];
                assert!(
                    sides.iter().all(|side| lines(side) >= LIMITS.lines),
                    "{pair:?}"
                );
                assert!(pair.shared() >= LIMITS.tokens, "{pair:?}");
                let apart = pair.files.0 != pair.files.1 || pair.left().end <= pair.right().start;
                assert!(apart, "{pair:?}");
                let in_order = |two: &[Run]| {
                    two[0].left + two[0].len <= two[1].left
                        && two[0].right + two[0].len <= two[1].right
                };
                assert!(pair.runs.windows(2).all(in_order), "{pair:?}");
                let shapes = |file: usize, span: Span| tokens(file, span).iter().map(shape);
                let alike = |run: &Run| {
                    shapes(pair.files.0, run.on_left()).eq(shapes(pair.files.1, run.on_right()))
                };
                assert!(pair.runs.iter().all(alike), "{pair:?}");
            }
            for at in 0..2 {
                let one: Vec<Pair> = tree.pairs(limits, Some(at));
                assert!(
                    one.iter()
                        .all(|pair| pair.files.0 == at || pair.files.1 == at)
                );
            }
        }
    }

    #[test]
    fn a_number_a_name_and_a_text_have_one_shape_each_and_a_word_its_own() {
        let shapes: Vec<u64> = lex::tokens("a 1 \"b\" c 2 'd' + if", Lang::Js)
            .iter()
            .map(shape)
            .collect();
        assert_eq!(shapes[..3], shapes[3..6]);
        assert_eq!(shapes[..3], [1, 2, 3]);
        assert_eq!(shapes[6], lex::hash(b"+") | 16);
        assert_eq!(shapes[7], lex::hash(b"if") | 16);
    }

    fn token(text: u64, kind: Kind, size: usize) -> Token {
        Token {
            kind,
            text,
            line: 1,
            at: 0,
            size,
        }
    }

    #[test]
    fn the_weight_is_what_a_token_says_and_how_much_of_it() {
        let renames = HashMap::from([(1, 2)]);
        let weigh = |kind, one, other, sizes: (usize, usize)| {
            weight(
                &token(one, kind, sizes.0),
                &token(other, kind, sizes.1),
                &renames,
            )
        };
        assert_eq!(weigh(Kind::Word, 1, 1, (1, 1)), 0);
        assert_eq!(weigh(Kind::Mark, 1, 3, (1, 1)), 0);
        assert_eq!(weigh(Kind::Name, 7, 7, (1, 1)), 3);
        assert_eq!(weigh(Kind::Name, 1, 2, (1, 1)), 3);
        assert_eq!(weigh(Kind::Name, 2, 1, (1, 1)), -7);
        assert_eq!(weigh(Kind::Number, 7, 8, (99, 99)), -7);
        assert_eq!(weigh(Kind::Text, 7, 8, (29, 29)), -7);
        assert_eq!(weigh(Kind::Text, 7, 8, (30, 1)), -14);
        assert_eq!(weigh(Kind::Text, 7, 8, (1, 61)), -21);
        assert_eq!(weigh(Kind::Text, 7, 8, (1, 900)), -35);
    }

    #[test]
    fn the_heaviest_stretch_takes_the_tokens_around_it_that_weigh_nothing() {
        assert_eq!(heaviest(&[], 0..0), None);
        assert_eq!(heaviest(&[0, -7, 0], 0..3), None);
        assert_eq!(heaviest(&[3], 0..1), Some(0..1));
        assert_eq!(heaviest(&[-7, 0, 3, 0, 3, 0, 0, -7, 3], 0..9), Some(1..7));
        assert_eq!(heaviest(&[3, -2, 3], 0..3), Some(0..3));
        assert_eq!(heaviest(&[3, -3, 4], 0..3), Some(2..3));
        assert_eq!(heaviest(&[3, -7, 3], 0..3), Some(0..1));
        assert_eq!(heaviest(&[9, 0, 3, 0, 9], 1..4), Some(1..4));
        assert_eq!(heaviest(&[0, 0, 3], 0..3), Some(0..3));
        assert_eq!(heaviest(&[0, 3, 0], 1..2), Some(1..2), "only in its span");
    }

    #[test]
    fn a_cut_counts_over_the_runs_of_its_chain() {
        let run = |left, right, len| Run { left, right, len };
        let chain = [run(0, 10, 5), run(7, 20, 5)];
        assert_eq!(cut(&chain, &(0..10)), chain);
        assert_eq!(cut(&chain, &(1..4)), [run(1, 11, 3)]);
        assert_eq!(cut(&chain, &(3..7)), [run(3, 13, 2), run(7, 20, 2)]);
        assert_eq!(cut(&chain, &(5..6)), [run(7, 20, 1)]);
        assert_eq!(cut(&chain, &(6..10)), [run(8, 21, 4)]);
    }

    #[test]
    fn the_widest_gap_is_the_wider_of_either_side() {
        let run = |left, right, len| Run { left, right, len };
        let runs = [
            run(0, 0, 10),
            run(15, 12, 10),
            run(30, 40, 10),
            run(41, 51, 10),
        ];
        assert_eq!(widest_gap(&runs), 2);
        assert_eq!(widest_gap(&runs[..2]), 1);
        assert_eq!(
            widest_gap(&[run(0, 0, 4), run(5, 30, 4), run(40, 50, 4)]),
            2
        );
        assert_eq!(
            widest_gap(&[run(0, 0, 40), run(45, 45, 4), run(55, 55, 4)]),
            2
        );
    }

    /// One use shows no way that a name changes, and a name that has two ways has none.
    #[test]
    fn a_name_is_renamed_where_both_places_agree_on_it_twice() {
        let names = |source: &str| lex::tokens(source, Lang::Rust);
        let renamed = |x: &str, y: &str| {
            let (x, y) = (names(x), names(y));
            let mut found: Vec<_> = renames(x.iter().zip(&y)).into_iter().collect();
            found.sort_unstable();
            found
        };
        let pair = |x: &str, y: &str| (lex::hash(x.as_bytes()), lex::hash(y.as_bytes()));
        assert_eq!(renamed("a a b", "x x b"), [pair("a", "x")]);
        assert_eq!(renamed("a b b", "x b b"), []);
        assert_eq!(renamed("a a a", "x x y"), [pair("a", "x")]);
        assert_eq!(renamed("a a b b b", "x x x x x"), [pair("b", "x")]);
        assert_eq!(renamed("a a", "a a"), []);
        assert_eq!(renamed("1 1", "2 2"), []);
    }

    #[test]
    fn a_vote_counts_and_the_most_votes_win() {
        let mut votes = Votes::new();
        for to in [5, 5, 6, 6, 4] {
            vote(&mut votes, 1, to);
        }
        assert_eq!(most(&votes[&1]), Some((6, 2)));
        assert_eq!(most(&HashMap::new()), None);
    }

    fn sides(files: (usize, usize), tokens: &[Token]) -> Sides<'_> {
        Sides {
            files,
            left: tokens,
            right: tokens,
            limits: LIMITS,
        }
    }

    fn run(left: usize, right: usize, len: usize) -> Run {
        Run { left, right, len }
    }

    #[test]
    fn a_run_follows_a_chain_up_to_a_gap_and_gives_up_what_the_chain_has() {
        let two = sides((0, 1), &[]);
        let chain = [run(0, 100, 10)];
        assert_eq!(two.after(&chain, run(10, 110, 5)), Some(run(10, 110, 5)));
        assert_eq!(
            two.after(&chain, run(20, 110 + GAP, 5)),
            Some(run(20, 110 + GAP, 5))
        );
        assert_eq!(two.after(&chain, run(20, 111 + GAP, 5)), None);
        assert_eq!(two.after(&chain, run(20, 99, 15)), None);
        assert_eq!(two.after(&chain, run(20, 100, 15)), Some(run(30, 110, 5)));
        assert_eq!(two.after(&chain, run(7, 110, 5)), Some(run(10, 113, 2)));
        assert_eq!(two.after(&chain, run(7, 106, 5)), Some(run(11, 110, 1)));
        assert_eq!(two.after(&chain, run(5, 115, 5)), None);
        let one = sides((0, 0), &[]);
        assert_eq!(one.after(&chain, run(90, 110, 30)), Some(run(90, 110, 10)));
        assert_eq!(one.after(&chain, run(100, 120, 30)), None);
        assert_eq!(one.after(&chain, run(101, 120, 30)), None);
        assert_eq!(two.after(&chain, run(90, 110, 30)), Some(run(90, 110, 30)));
    }

    #[test]
    fn the_runs_of_a_copy_make_one_chain_and_each_run_is_in_one() {
        let two = sides((0, 1), &[]);
        let runs = [
            run(0, 100, 10),
            run(0, 300, 10),
            run(15, 112, 10),
            run(15, 320, 10),
        ];
        assert_eq!(
            two.chains(&runs),
            (
                vec![vec![runs[0], runs[2]], vec![runs[1], runs[3]]],
                Vec::new()
            )
        );
        let edge = [
            run(0, 100, 10),
            run(10 + GAP, 110, 10),
            run(21 + GAP * 2, 120, 10),
        ];
        let apart = vec![edge[..2].to_vec(), edge[2..].to_vec()];
        assert_eq!(two.chains(&edge), (apart, Vec::new()));
        assert_eq!(two.chains(&[]), (Vec::new(), Vec::new()));
        let over = [run(0, 100, 10), run(8, 108, 10)];
        let chain = vec![over[0], run(10, 110, 8)];
        assert_eq!(two.chains(&over), (vec![chain], vec![over[1]]));
    }

    #[test]
    fn the_seeds_of_one_diagonal_are_one_run_cut_where_its_own_copy_starts() {
        let seed = |shift, at| Seed {
            left: 0,
            right: 0,
            shift,
            at,
        };
        for (files, shift, ats, runs) in [
            ((0, 1), 100, (2, 10), vec![run(2, 102, 24)]),
            ((0, 1), -2, (2, 2), vec![run(2, 0, 16)]),
            ((0, 1), 5, (0, 0), vec![run(0, 5, 16)]),
            ((0, 0), 100, (2, 2), vec![run(2, 102, 16)]),
            (
                (0, 0),
                20,
                (0, 26),
                vec![run(0, 20, 20), run(20, 40, 20), run(40, 60, 2)],
            ),
        ] {
            let found = sides(files, &[]).pieces(&seed(shift, ats.0), &seed(shift, ats.1));
            assert_eq!(found, runs, "{files:?} {shift} {ats:?}");
        }
    }

    #[test]
    fn too_little_shared_is_cut_at_the_widest_gap() {
        let source = "a = b + c;\nd = e + f;\n".repeat(40);
        let tokens = lex::tokens(&source, Lang::Rust);
        let two = sides((0, 1), &tokens);
        let shown = |runs: Vec<Run>| {
            let mut found: Vec<Vec<Run>> = two
                .judged(runs, None)
                .into_iter()
                .map(|pair| pair.runs)
                .collect();
            found.sort_by_key(|runs| runs[0].left);
            found
        };
        let near = vec![run(0, 0, 30), run(60, 60, 30)];
        assert_eq!(shown(near.clone()), [near]);
        let far = vec![run(0, 0, 25), run(101, 101, 25)];
        assert_eq!(shown(far.clone()), [far[..1].to_vec(), far[1..].to_vec()]);
        let edge = vec![run(0, 0, 25), run(100, 100, 25)];
        assert_eq!(shown(edge.clone()), [edge]);
        let wide = vec![run(0, 0, 25), run(30, 102, 25)];
        assert_eq!(
            shown(wide.clone()),
            [wide[..1].to_vec(), wide[1..].to_vec()]
        );
        assert_eq!(shown(vec![run(0, 0, 24)]), Vec::<Vec<Run>>::new());
        let sparse = vec![run(0, 0, 12), run(50, 50, 13)];
        assert_eq!(
            shown(sparse),
            Vec::<Vec<Run>>::new(),
            "25 of 63 is too little"
        );
    }

    #[test]
    fn a_part_has_its_lines_and_its_words_unless_it_is_identical() {
        let held = |source: &str, likeness, len| {
            let tokens = lex::tokens(source, Lang::Rust);
            let two = Sides {
                limits: LIMITS.at_least(1),
                ..sides((0, 1), &tokens)
            };
            two.judged(vec![run(0, 0, len)], Some(likeness)).len()
        };
        let six = "a = b + c;\nd = e + f;\n".repeat(4);
        let five = "a = b + c;\nd = e + a;\n".repeat(4);
        assert_eq!(held(&six, Likeness::Identical, 24), 1, "four lines");
        assert_eq!(held(&six, Likeness::Identical, 18), 0, "three lines");
        assert_eq!(held(&six, Likeness::Renamed, 24), 1, "six words");
        assert_eq!(held(&five, Likeness::Renamed, 24), 0, "five words");
        assert_eq!(held(&five, Likeness::Identical, 24), 1);
    }

    #[test]
    fn a_part_ends_where_the_content_differs() {
        let other = code(901, 12);
        let left = format!("{COPY}{other}{COPY}");
        let right = format!(
            "{COPY}{}{COPY}",
            other.replace("n901", "m901").replace("901", "7")
        );
        let rows = found(&[("a.rs", &left), ("b.rs", &right)]);
        let rows_of = [
            "identical a.rs:1-5 a.rs:18-22",
            "renamed a.rs:1-22 b.rs:1-22",
            "identical a.rs:1-5 b.rs:18-22",
            "identical a.rs:18-22 b.rs:1-5",
            "identical b.rs:1-5 b.rs:18-22",
        ];
        assert_eq!(rows, rows_of);
        let files = [("a.rs", left.as_str()), ("b.rs", right.as_str())];
        let (tree, pairs) = paired(&files);
        for pair in pairs.iter().filter(|pair| pair.files == (0, 1)) {
            let tokens = |file: usize, span: Span| tree.files[file].tokens[span].iter();
            let words = tokens(0, pair.left()).zip(tokens(1, pair.right()));
            let says = words.filter(|(x, _)| x.kind.says());
            let (same, all) = says.fold((0, 0), |(same, all), (x, y)| {
                (same + usize::from(x.text == y.text), all + 1)
            });
            assert!(
                pair.runs.len() > 1 || same * 10 >= all * 7 || pair.likeness == Likeness::Renamed
            );
        }
    }

    #[test]
    fn lines_count_where_tokens_start() {
        let count = |source: &str| lines(&lex::tokens(source, Lang::Rust));
        assert_eq!(count(""), 0);
        assert_eq!(count("a b\n\nc"), 2);
    }

    #[test]
    fn the_words_for_likeness_are_in_order() {
        use Likeness::{Edited, Identical, Renamed, Shape};
        let all = [Identical, Renamed, Edited, Shape];
        assert!(all.is_sorted());
        assert_eq!(
            all.map(Likeness::word),
            ["identical", "renamed", "edited", "shape"]
        );
    }
}
