//! What a person does with a copy: what stays, what becomes a parameter, and what differs.

use std::collections::{BTreeMap, BTreeSet};

use super::File;
use super::find::{Likeness, Span, of, renames};
use super::lex::{Kind, Token, hash};

/// Most cells of a comparison of two places, which is 4,000 tokens each.
const LARGEST: usize = 16_000_000;

/// Words after which a name is the place's own.
const DECLARES: [u64; 12] = [
    hash(b"let"),
    hash(b"mut"),
    hash(b"var"),
    hash(b"val"),
    hash(b"const"),
    hash(b"for"),
    hash(b"fn"),
    hash(b"def"),
    hash(b"fun"),
    hash(b"func"),
    hash(b"function"),
    hash(b"final"),
];

/// Some tokens of a file.
#[derive(Debug, Clone)]
pub(crate) struct Side<'a> {
    pub(crate) file: &'a File,
    pub(crate) span: Span,
}

impl<'a> Side<'a> {
    pub(crate) fn of(file: &'a File, span: Span) -> Self {
        Self { file, span }
    }

    fn tokens(&self) -> &'a [Token] {
        of(&self.file.tokens, self.span.clone())
    }

    fn said(&self, at: usize) -> &'a str {
        let token = self.tokens().get(at);
        let said = token.and_then(|token| self.file.source.get(token.at..)?.get(..token.size));
        said.unwrap_or_default()
    }

    /// Whether the place declares the name that it has at `at`.
    fn declares(&self, at: usize) -> bool {
        let name = self.tokens().get(at).map(|token| token.text);
        let after = |two: &[Token]| matches!(two, [word, named] if DECLARES.contains(&word.text) && Some(named.text) == name);
        self.tokens().windows(2).any(after)
    }

    fn lines(&self, span: &Span) -> (u32, u32) {
        let start = self.span.start;
        self.file
            .lines(&(start.saturating_add(span.start)..start.saturating_add(span.end)))
    }
}

/// A value that the two places do not have in common.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Value {
    pub(crate) left: String,
    pub(crate) right: String,
    /// The line of its first use in each place.
    pub(crate) lines: (u32, u32),
    /// Whether it is a name that both places declare, which needs no parameter.
    pub(crate) own: bool,
}

/// Lines that only one place has, or that the two have in its place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Block {
    pub(crate) left: Range,
    pub(crate) right: Range,
}

/// What two places have in common, and what they do not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Match {
    /// None where they are not alike.
    pub(crate) likeness: Option<Likeness>,
    /// Tokens that agree, in percent of both places.
    pub(crate) percent: usize,
    pub(crate) values: Vec<Value>,
    pub(crate) blocks: Vec<Block>,
}

/// Compares two places; for the two in the other order, the answer is the same with its sides the
/// other way around. Fails where a place holds no code, or both are larger than chock compares.
pub(crate) fn compare(left: &Side<'_>, right: &Side<'_>) -> Result<Match, String> {
    if left.span.is_empty() || right.span.is_empty() {
        return Err("a place to compare has no code in it".to_string());
    }
    if left.span.len().saturating_mul(right.span.len()) > LARGEST {
        return Err("the two places are too large to compare".to_string());
    }
    let key = |side: &Side<'_>| {
        (
            side.span.len(),
            side.tokens()
                .iter()
                .map(|token| token.text)
                .collect::<Vec<u64>>(),
        )
    };
    let flip = key(left).cmp(&key(right)).is_gt();
    let (left, right) = if flip { (right, left) } else { (left, right) };
    let (lefts, rights) = (left.tokens(), right.tokens());
    let aligned = steady(align(lefts, rights));
    let pairs: Vec<(&Token, &Token)> = aligned
        .iter()
        .filter_map(|(at, to)| Some((lefts.get(*at)?, rights.get(*to)?)))
        .collect();
    let percent = percent(&pairs, lefts.len().saturating_add(rights.len()));
    let shape = pairs.len().saturating_mul(5) >= lefts.len().max(rights.len()).saturating_mul(4);
    let blocks = blocks(left, right, &aligned);
    let likeness = likeness(&pairs, &blocks, percent).or(shape.then_some(Likeness::Shape));
    let values = values(left, right, &aligned);
    let found = Match {
        likeness,
        percent,
        values,
        blocks,
    };
    Ok(if flip { found.flipped() } else { found })
}

/// Tokens that agree, in percent of both places of `size` tokens: the same token, or a name that
/// is renamed throughout.
fn percent(pairs: &[(&Token, &Token)], size: usize) -> usize {
    let names = renames(pairs.iter().copied());
    let renamed = |one: &Token, other: &Token| names.get(&one.text) == Some(&other.text);
    let agree = |(one, other): &&(&Token, &Token)| one.text == other.text || renamed(one, other);
    let doubled = pairs.iter().filter(agree).count().saturating_mul(200);
    doubled.checked_div(size).unwrap_or_default()
}

/// How alike two places are that agree in `percent` of their tokens; none where at most their
/// shape is.
fn likeness(pairs: &[(&Token, &Token)], blocks: &[Block], percent: usize) -> Option<Likeness> {
    let same = pairs.iter().all(|(one, other)| one.text == other.text);
    match (blocks.is_empty(), percent) {
        (true, _) if same => Some(Likeness::Identical),
        (true, 70..) => Some(Likeness::Renamed),
        (false, 60..) => Some(Likeness::Edited),
        _ => None,
    }
}

/// The alignment with no stray tokens: fewer than four in a row stand for each other by chance.
fn steady(aligned: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    let next = |(at, to): &(usize, usize)| (at.saturating_add(1), to.saturating_add(1));
    let rows = aligned.chunk_by(|before, after| next(before) == *after);
    let kept = rows
        .filter(|row| row.len() >= 4)
        .flatten()
        .copied()
        .collect::<Vec<_>>();
    if kept.is_empty() { aligned } else { kept }
}

/// What a step of the alignment takes: a token of both sides, or of one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Both,
    Left,
    Right,
}

/// What two tokens add to an alignment; none where they cannot be together.
fn weight(one: &Token, other: &Token) -> Option<u32> {
    if one.text == other.text && one.kind == other.kind {
        Some(3)
    } else {
        (one.kind == other.kind && one.kind.says()).then_some(1)
    }
}

/// The pairs of tokens that stand for each other, in order: the alignment with the largest weight.
fn align(left: &[Token], right: &[Token]) -> Vec<(usize, usize)> {
    let texts = |tokens: &[Token]| tokens.iter().map(|token| token.text).collect::<Vec<u64>>();
    if texts(left) == texts(right) {
        return (0..left.len()).map(|at| (at, at)).collect();
    }
    walk(&steps(left, right))
}

/// For each left token, the first step of the best alignment from each right token on, and from
/// the end of the right side.
fn steps(left: &[Token], right: &[Token]) -> Vec<Vec<Step>> {
    let mut below = vec![0_u32; right.len().saturating_add(1)];
    let mut rows = vec![Vec::new(); left.len()];
    for (token, steps) in left.iter().zip(&mut rows).rev() {
        (below, *steps) = row(token, right, &below);
    }
    rows
}

/// For a left token, the weight of the best alignment from each right token on and from the end,
/// with its first step. `below` holds the weights of the next left token.
fn row(token: &Token, right: &[Token], below: &[u32]) -> (Vec<u32>, Vec<Step>) {
    let mut cells = vec![(0_u32, Step::Left)];
    for (other, under) in right.iter().zip(below.windows(2)).rev() {
        let across = cells.last().map_or(0, |(weight, _)| *weight);
        cells.push(cell(token, other, under, across));
    }
    cells.into_iter().rev().unzip()
}

/// The weight of the best alignment from two tokens on, and its first step: `under` holds the
/// weights from the next left token, and `across` the weight from the next right token.
fn cell(token: &Token, other: &Token, under: &[u32], across: u32) -> (u32, Step) {
    let [down, diagonal]: [u32; 2] = under.try_into().unwrap_or_default();
    let more = weight(token, other);
    let both = more.map(|more| (diagonal.saturating_add(more), Step::Both));
    let steps = [(across, Step::Right), (down, Step::Left)];
    let best = steps.into_iter().chain(both).max_by_key(|cell| cell.0);
    best.unwrap_or((0, Step::Left))
}

/// The pairs that the steps take, from the first two tokens on.
fn walk(steps: &[Vec<Step>]) -> Vec<(usize, usize)> {
    let (mut found, mut at, mut to) = (Vec::new(), 0_usize, 0_usize);
    while let Some(step) = steps.get(at).and_then(|row| row.get(to)) {
        found.extend((*step == Step::Both).then_some((at, to)));
        at = at.saturating_add(usize::from(*step != Step::Right));
        to = to.saturating_add(usize::from(*step != Step::Left));
    }
    found
}

/// The lines around the aligned tokens that only one side has.
fn blocks(left: &Side<'_>, right: &Side<'_>, aligned: &[(usize, usize)]) -> Vec<Block> {
    let next = |(at, to): &(usize, usize)| (at.saturating_add(1), to.saturating_add(1));
    let starts = [(0, 0)].into_iter().chain(aligned.iter().map(next));
    let ends = (left.span.len(), right.span.len());
    let gaps = starts.zip(aligned.iter().copied().chain([ends]));
    joined(gaps.filter_map(|(from, until)| block(left, right, from, until)))
}

/// The lines that the sides have from `from` until `until`, where one has some.
fn block(
    left: &Side<'_>,
    right: &Side<'_>,
    from: (usize, usize),
    until: (usize, usize),
) -> Option<Block> {
    let lines = |side: &Side<'_>, span: Span| (!span.is_empty()).then(|| side.lines(&span));
    let (left, right) = (lines(left, from.0..until.0), lines(right, from.1..until.1));
    (left.is_some() || right.is_some()).then_some(Block { left, right })
}

/// The blocks, with those that share a line as one block.
fn joined(blocks: impl Iterator<Item = Block>) -> Vec<Block> {
    let mut found: Vec<Block> = Vec::new();
    for block in blocks {
        match found.last_mut() {
            Some(last) if meet(last.left, block.left) || meet(last.right, block.right) => {
                last.left = over(last.left, block.left);
                last.right = over(last.right, block.right);
            }
            _ => found.push(block),
        }
    }
    found
}

/// The first and the last line of a block, where a place has one.
pub(crate) type Range = Option<(u32, u32)>;

fn meet(before: Range, after: Range) -> bool {
    matches!((before, after), (Some(before), Some(after)) if after.0 <= before.1)
}

fn over(before: Range, after: Range) -> Range {
    match (before, after) {
        (Some(before), Some(after)) => Some((before.0, before.1.max(after.1))),
        (before, after) => before.or(after),
    }
}

/// The values that differ, each once, in the order of their first use.
fn values(left: &Side<'_>, right: &Side<'_>, aligned: &[(usize, usize)]) -> Vec<Value> {
    let mut seen = BTreeSet::new();
    let text = |side: &Side<'_>, at: usize| side.tokens().get(at).map(|token| token.text);
    let differs = |(at, to): &&(usize, usize)| {
        let texts = (text(left, *at), text(right, *to));
        texts.0 != texts.1 && seen.insert(texts)
    };
    let found = aligned.iter().filter(differs);
    found.map(|(at, to)| value(left, right, *at, *to)).collect()
}

/// The value that the left place has at `at`, and the right one at `to`.
fn value(left: &Side<'_>, right: &Side<'_>, at: usize, to: usize) -> Value {
    let line = |side: &Side<'_>, at: usize| side.tokens().get(at).map_or(0, |token| token.line);
    let named = left.tokens().get(at).map(|token| token.kind) == Some(Kind::Name);
    Value {
        left: left.said(at).to_string(),
        right: right.said(to).to_string(),
        lines: (line(left, at), line(right, to)),
        own: named && left.declares(at) && right.declares(to),
    }
}

/// What becomes of a group: what each place has of its own, with its first place as the model.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Plan {
    /// Each value of the model that another place has not, with what the places have for it.
    pub(crate) parameters: Vec<(String, Vec<String>)>,
    /// Blocks that differ: the number of the place, and the lines.
    pub(crate) blocks: Vec<(usize, Block)>,
}

impl Plan {
    /// The plan for some places; none where two of them cannot be compared.
    pub(crate) fn of(places: &[Side<'_>]) -> Option<Self> {
        let (first, rest) = places.split_first()?;
        let mut parameters: BTreeMap<(u32, String), BTreeSet<String>> = BTreeMap::new();
        let mut blocks = Vec::new();
        for (place, number) in rest.iter().zip(1..) {
            let found = compare(first, place).ok()?;
            for value in found.values.into_iter().filter(|value| !value.own) {
                let said = parameters.entry((value.lines.0, value.left)).or_default();
                said.insert(value.right);
            }
            blocks.extend(found.blocks.into_iter().map(|block| (number, block)));
        }
        let parameter = |((_, value), others): ((u32, String), BTreeSet<String>)| {
            (value, others.into_iter().collect())
        };
        Some(Self {
            parameters: parameters.into_iter().map(parameter).collect(),
            blocks,
        })
    }
}

impl Match {
    /// What a person does with the two places, in one line.
    pub(crate) fn plan(&self) -> String {
        let shared = self.values.iter().filter(|value| !value.own);
        match self.likeness {
            None | Some(Likeness::Shape) => "keep both: they say different things".to_string(),
            Some(_) => said(shared.count(), self.blocks.len()),
        }
    }

    /// The same answer, with its sides the other way around.
    fn flipped(mut self) -> Self {
        for value in &mut self.values {
            std::mem::swap(&mut value.left, &mut value.right);
            value.lines = (value.lines.1, value.lines.0);
        }
        for block in &mut self.blocks {
            std::mem::swap(&mut block.left, &mut block.right);
        }
        self
    }
}

/// What becomes of some values and some blocks, in one line.
pub(crate) fn said(values: usize, blocks: usize) -> String {
    let parameters = match values {
        1 => "1 value becomes a parameter".to_string(),
        many => format!("{many} values become parameters"),
    };
    let differ = match blocks {
        1 => "1 block differs".to_string(),
        many => format!("{many} blocks differ"),
    };
    match (values, blocks) {
        (0, 0) => "keep one, and call it from the other places".to_string(),
        (_, 0) => format!("keep one; {parameters}"),
        (0, _) => format!("keep the common part; {differ}"),
        _ => format!("keep the common part; {parameters}, and {differ}"),
    }
}

#[cfg(test)]
mod tests {
    use super::super::lex::Lang;
    use super::super::samples::{COPY, Dice, SEEDS, code};
    use super::*;

    fn file(source: &str) -> File {
        File::of("a.rs", Lang::Rust, source.to_string())
    }

    fn whole(file: &File) -> Side<'_> {
        Side {
            file,
            span: 0..file.tokens.len(),
        }
    }

    fn compared(left: &str, right: &str) -> Match {
        let (left, right) = (file(left), file(right));
        compare(&whole(&left), &whole(&right)).unwrap()
    }

    fn values(found: &Match) -> Vec<(&str, &str, (u32, u32), bool)> {
        let value = |value: &'_ Value| (value.lines, value.own);
        let rows = found.values.iter();
        rows.map(|one| {
            (
                one.left.as_str(),
                one.right.as_str(),
                value(one).0,
                value(one).1,
            )
        })
        .collect()
    }

    #[test]
    fn the_same_code_has_nothing_to_tell_apart() {
        let found = compared(COPY, COPY);
        assert_eq!(found.likeness, Some(Likeness::Identical));
        assert_eq!(found.percent, 100);
        assert_eq!((&found.values, &found.blocks), (&vec![], &vec![]));
        assert_eq!(found.plan(), "keep one, and call it from the other places");
    }

    #[test]
    fn a_value_that_differs_becomes_a_parameter() {
        let found = compared(
            COPY,
            &COPY.replace("limit", "most").replace("\"paid\"", "\"due\""),
        );
        assert_eq!(found.likeness, Some(Likeness::Renamed));
        assert_eq!(found.percent, 96);
        assert_eq!(
            values(&found),
            [
                ("limit", "most", (2, 2), false),
                ("\"paid\"", "\"due\"", (4, 4), false)
            ]
        );
        assert_eq!(found.plan(), "keep one; 2 values become parameters");
        let found = compared(COPY, &COPY.replace("limit", "most"));
        assert_eq!(found.plan(), "keep one; 1 value becomes a parameter");
    }

    #[test]
    fn a_name_that_both_places_declare_needs_no_parameter() {
        let found = compared(
            COPY,
            &COPY
                .replace("total", "sum")
                .replace("row ", "line ")
                .replace("row,", "line,"),
        );
        assert_eq!(found.percent, 100);
        assert_eq!(
            values(&found),
            [
                ("total", "sum", (1, 1), true),
                ("row", "line", (4, 4), true)
            ]
        );
        assert_eq!(found.plan(), "keep one, and call it from the other places");
        let other = COPY.replace("let total = add", "total = add");
        let found = compared(&other, &other.replace("total", "sum"));
        assert_eq!(found.values.first().map(|value| value.own), Some(false));
        let half = COPY.replace("let total", "let x, total");
        let found = compared(&half, &half.replace("total", "sum"));
        assert_eq!(found.values.first().map(|value| value.own), Some(false));
    }

    #[test]
    fn a_block_that_only_one_place_has_is_named_with_its_lines() {
        let lines: Vec<&str> = COPY.lines().collect();
        let (head, tail) = lines.split_at(3);
        let more = format!(
            "{}\nlog.write(now(), 7);\n{}\n",
            head.join("\n"),
            tail.join("\n")
        );
        let found = compared(COPY, &more);
        assert_eq!(found.likeness, Some(Likeness::Edited));
        assert_eq!(
            found.blocks,
            [Block {
                left: None,
                right: Some((4, 4))
            }]
        );
        assert_eq!(found.plan(), "keep the common part; 1 block differs");
        let back = compared(&more, COPY);
        assert_eq!(
            back.blocks,
            [Block {
                left: Some((4, 4)),
                right: None
            }]
        );
        let first = format!("log.write(now(), 7);\n{COPY}");
        let found = compared(&first, COPY);
        assert_eq!(
            found.blocks,
            [Block {
                left: Some((1, 1)),
                right: None
            }]
        );
        let last = format!("{COPY}log.write(now(), 7);\nlog.end(now(), 8);\n");
        let found = compared(&last.replace("limit", "most"), COPY);
        assert_eq!(
            found.blocks,
            [Block {
                left: Some((6, 7)),
                right: None
            }]
        );
        assert_eq!(
            found.plan(),
            "keep the common part; 1 value becomes a parameter, and 1 block differs"
        );
    }

    #[test]
    fn a_plan_for_places_that_differ_never_says_to_keep_one() {
        for seed in 1..=SEEDS {
            let (x, y) = (code(seed * 2, 6), code(seed * 2 + 1, 6));
            let (x, y) = (format!("{COPY}{x}"), format!("{COPY}{y}"));
            let (left, right) = (file(&x), file(&y));
            let plan = Plan::of(&[whole(&left), whole(&right)]).unwrap();
            let differ = !plan.parameters.is_empty() || !plan.blocks.is_empty();
            let line = said(plan.parameters.len(), plan.blocks.len());
            assert!(differ && !line.starts_with("keep one,"), "{x}\n{y}");
        }
    }

    #[test]
    fn places_that_are_not_alike_stay() {
        let other = "fn a() {}\nstruct B;\nmod c;\ntrait D {}\n";
        let found = compared(COPY, other);
        assert_eq!(found.likeness, None);
        assert!(found.percent < 60);
        assert_eq!(found.plan(), "keep both: they say different things");
        let shape = COPY
            .split(' ')
            .enumerate()
            .map(|(at, word)| {
                let plain = !word.is_empty() && word.bytes().all(|b| b.is_ascii_lowercase());
                let word_of = ["let", "if", "for", "in"].contains(&word);
                if plain && !word_of {
                    format!("w{at}")
                } else {
                    word.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
        let shape = shape
            .replace("add(price", "a1(b2")
            .replace("refuse(total", "c3(d4")
            .replace("store.put(total", "e5.f6(g7")
            .replace("print(row", "h8(i9")
            .replace("store.close(total", "j1.k2(l3")
            .replace("tax", "m4")
            .replace("paid", "n5")
            .replace('3', "8");
        let found = compared(COPY, &shape);
        assert_eq!(found.likeness, Some(Likeness::Shape), "{shape} {found:?}");
        assert_eq!(found.plan(), "keep both: they say different things");
    }

    /// The contract: the answer for two places in the other order is the same, the other way around.
    #[test]
    fn the_order_of_the_places_does_not_change_the_answer() {
        for seed in 1..=SEEDS {
            let mut dice = Dice::new(seed);
            let mut source = || {
                let parts = (0..3)
                    .map(|_| code(u64::try_from(dice.roll(3)).unwrap() + 1, 2 + dice.roll(3)));
                parts.collect::<String>()
            };
            let (x, y) = (source(), source());
            assert_eq!(compared(&x, &y), compared(&y, &x).flipped(), "{x}\n{y}");
        }
    }

    #[test]
    fn of_two_alignments_that_weigh_the_same_the_order_of_the_places_picks_one() {
        let (x, y) = ("+ + + + +\n- - - - -\n", "- - - - -\n+ + + + +\n");
        let found = compared(x, y);
        let only = |left, right| Block { left, right };
        let blocks = [only(None, Some((1, 1))), only(Some((2, 2)), None)];
        assert_eq!(
            found.blocks, blocks,
            "the lines of `+` stand for each other"
        );
        assert_eq!(compared(y, x), found.flipped());
    }

    #[test]
    fn a_shape_aligns_four_tokens_in_five_of_the_larger_place() {
        assert_eq!(
            compared("a a a a a", "b c d e").likeness,
            Some(Likeness::Shape)
        );
        assert_eq!(compared("a a a a a a", "b c d e").likeness, None);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri takes too long over a place of a million tokens")]
    fn a_place_with_no_code_or_too_much_of_it_is_not_compared() {
        let (code, none) = (file(COPY), file("// none\n"));
        let empty = Err("a place to compare has no code in it".to_string());
        assert_eq!(compare(&whole(&code), &whole(&none)), empty);
        assert_eq!(compare(&whole(&none), &whole(&code)), empty);
        let names = |count: usize| file(&"a ".repeat(count));
        let (small, over) = (names(16), names(1_000_001));
        assert_eq!(
            compare(&whole(&small), &whole(&over)),
            Err("the two places are too large to compare".to_string())
        );
        let side = Side {
            file: &over,
            span: 0..4000,
        };
        assert_eq!(compare(&side, &side).unwrap().percent, 100);
        let plan = Plan::of(&[whole(&small), whole(&over)]);
        assert_eq!(plan, None);
        assert_eq!(Plan::of(&[]), None);
    }

    #[test]
    fn the_likeness_is_how_much_of_both_places_agrees() {
        let source = "a0 + a1 - a2 * a3 / a4 % a5 ^ a6 | a7 & a8 ! a9";
        let with = |count: usize| {
            let mut other = source.to_string();
            for at in 0..count {
                other = other.replace(&format!("a{at}"), &format!("b{at}"));
            }
            compared(source, &other)
        };
        assert_eq!(with(5).percent, 200 * 14 / 38);
        assert_eq!(with(5).likeness, Some(Likeness::Renamed));
        assert_eq!(with(6).percent, 200 * 13 / 38);
        assert_eq!(with(6).likeness, Some(Likeness::Shape));
    }

    #[test]
    fn an_edited_place_agrees_in_six_tokens_of_ten() {
        let common = "a + b - c * d / e % f";
        let percent = |count: usize| {
            let extra: Vec<String> = (0..count).map(|at| format!("if x{at};")).collect();
            let found = compared(&format!("{common} {}", extra.join(" ")), common);
            (found.percent, found.likeness)
        };
        assert_eq!(percent(4), (200 * 11 / 34, Some(Likeness::Edited)));
        assert_eq!(percent(5).1, None);
        let tokens = file(common).tokens.len();
        assert_eq!(tokens, 11);
    }

    #[test]
    fn stray_tokens_do_not_stand_for_each_other() {
        let row = |from: usize, to: usize, len: usize| (0..len).map(move |at| (from + at, to + at));
        let all: Vec<(usize, usize)> = row(0, 0, 4)
            .chain(row(5, 6, 3))
            .chain(row(9, 9, 5))
            .collect();
        let kept: Vec<(usize, usize)> = row(0, 0, 4).chain(row(9, 9, 5)).collect();
        assert_eq!(steady(all), kept);
        let few: Vec<(usize, usize)> = row(0, 0, 3).chain(row(5, 6, 3)).collect();
        assert_eq!(steady(few.clone()), few);
        let skips = vec![(0, 0), (1, 1), (2, 3), (3, 4), (5, 5), (6, 6)];
        assert_eq!(steady(skips.clone()), skips);
        assert_eq!(steady(Vec::new()), []);
    }

    #[test]
    fn the_alignment_has_the_largest_weight() {
        let aligned = |x: &str, y: &str| align(&file(x).tokens, &file(y).tokens);
        assert_eq!(aligned("a b", "a b"), [(0, 0), (1, 1)]);
        assert_eq!(aligned("a b c", "a c"), [(0, 0), (2, 1)]);
        assert_eq!(aligned("a c", "a b c"), [(0, 0), (1, 2)]);
        assert_eq!(aligned("a", "b"), [(0, 0)]);
        assert_eq!(aligned("a", "1"), []);
        assert_eq!(aligned("if", "for"), []);
        assert_eq!(aligned("+", "-"), []);
        assert_eq!(aligned("a b", "b c"), [(1, 0)]);
        assert_eq!(aligned("", "a"), []);
        assert_eq!(aligned("if a", "for a"), [(1, 1)]);
    }

    #[test]
    fn blocks_that_share_a_line_are_one() {
        let block = |left, right| Block { left, right };
        let found = joined(
            [
                block(Some((1, 2)), None),
                block(Some((2, 3)), Some((9, 9))),
                block(Some((4, 4)), Some((9, 12))),
                block(None, Some((12, 12))),
                block(None, Some((13, 14))),
                block(Some((6, 6)), None),
            ]
            .into_iter(),
        );
        assert_eq!(
            found,
            [
                block(Some((1, 4)), Some((9, 12))),
                block(None, Some((13, 14))),
                block(Some((6, 6)), None)
            ]
        );
        assert_eq!(over(Some((1, 9)), Some((2, 3))), Some((1, 9)));
        assert_eq!(over(None, Some((2, 3))), Some((2, 3)));
        assert_eq!(over(Some((2, 3)), None), Some((2, 3)));
        assert!(meet(Some((1, 2)), Some((2, 3))) && !meet(Some((1, 2)), Some((3, 3))));
        assert!(!meet(None, Some((1, 1))) && !meet(Some((1, 1)), None));
    }

    #[test]
    fn a_plan_has_what_each_place_has_for_the_values_of_the_first() {
        let texts = [
            COPY.to_string(),
            COPY.replace("limit", "most").replace("fee", "cost"),
            COPY.replace("limit", "top"),
            COPY.replace("total", "sum"),
        ];
        let files: Vec<File> = texts.iter().map(|text| file(text)).collect();
        let sides: Vec<Side<'_>> = files.iter().map(whole).collect();
        let plan = Plan::of(&sides).unwrap();
        let words = |words: &[&str]| words.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert_eq!(
            plan.parameters,
            [
                ("limit".to_string(), words(&["most", "top"])),
                ("fee".to_string(), words(&["cost"]))
            ]
        );
        assert_eq!(plan.blocks, []);
        let line = said(plan.parameters.len(), plan.blocks.len());
        assert_eq!(line, "keep one; 2 values become parameters");
        let longer = file(&format!("{COPY}log.write(now(), 7);\n"));
        let first = sides.first().unwrap();
        let plan = Plan::of(&[first.clone(), first.clone(), whole(&longer)]).unwrap();
        assert_eq!(
            plan.blocks,
            [(
                2,
                Block {
                    left: None,
                    right: Some((6, 6))
                }
            )]
        );
        let line = said(plan.parameters.len(), plan.blocks.len());
        assert_eq!(line, "keep the common part; 1 block differs");
        assert_eq!(
            Plan::of(std::slice::from_ref(first)).unwrap(),
            Plan::default()
        );
    }

    #[test]
    fn a_plan_says_one_and_many() {
        for (values, blocks, text) in [
            (0, 0, "keep one, and call it from the other places"),
            (1, 0, "keep one; 1 value becomes a parameter"),
            (3, 0, "keep one; 3 values become parameters"),
            (0, 1, "keep the common part; 1 block differs"),
            (0, 2, "keep the common part; 2 blocks differ"),
            (
                2,
                3,
                "keep the common part; 2 values become parameters, and 3 blocks differ",
            ),
        ] {
            assert_eq!(said(values, blocks), text);
        }
    }

    #[test]
    fn a_side_is_a_part_of_its_file() {
        let file = file(&format!("one();\n{COPY}"));
        let side = Side {
            file: &file,
            span: 4..file.tokens.len(),
        };
        assert_eq!(side.said(0), "let");
        assert_eq!(side.lines(&(0..1)), (2, 2));
        let end = side.span.len();
        assert_eq!(side.lines(&(0..end)), (2, 6));
    }
}
