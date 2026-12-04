//! Two files, or one file twice: the runs they share, and the copies those runs make.

use std::collections::{HashMap, HashSet};
use std::iter::{Skip, Zip};
use std::slice::{Iter, IterMut};

use super::super::lex::{Kind, Token, begins, ends};
use super::{Code, Likeness, Limits, Pair, Run, Seed, Span, lines, of, renames, signed, tokens_of};

/// The runs after the first of a chain, with whether a chain holds each already.
type Rest<'r> = Skip<Zip<Iter<'r, Run>, IterMut<'r, bool>>>;

/// Most tokens between two parts of one copy: an edit, and not the end of the copy.
pub(super) const GAP: usize = 40;

/// Fewest different names, numbers and texts that both places of a copy say alike, unless the
/// copy is identical: the rows of two lists agree in shape and in few words.
const WORDS: usize = 6;

/// What the content weighs, per token that says something: a place keeps its parts where at least
/// seven tokens in ten agree.
const AGREES: i64 = 3;
const DIFFERS: i64 = 7;

/// A text weighs once more for each of these bytes, up to this many times.
const TEXT_STEP: usize = 30;
const TEXT_TIMES: usize = 4;

/// Two files, or one file twice, and what counts between them.
pub(super) struct Sides<'a> {
    pub(super) files: (usize, usize),
    pub(super) left: &'a [Token],
    pub(super) right: &'a [Token],
    pub(super) limits: Limits,
}

impl<'a> Sides<'a> {
    /// The two files of a seed.
    pub(super) fn of(files: &[Code<'a>], seed: &Seed, limits: Limits) -> Self {
        Self {
            files: (seed.left, seed.right),
            left: tokens_of(files, seed.left),
            right: tokens_of(files, seed.right),
            limits,
        }
    }
}

impl Sides<'_> {
    fn is_one_file(&self) -> bool {
        self.files.0 == self.files.1
    }

    /// The tokens that seeds on one diagonal cover. A run that reaches into its own copy is one
    /// copy after the other, so it is cut where they agree least: there one ends, the next starts.
    pub(super) fn pieces(&self, first: &Seed, last: &Seed) -> Vec<Run> {
        let end = last.at.saturating_add(self.limits.gram);
        let shift = usize::try_from(first.shift).unwrap_or(usize::MAX);
        let step = if self.is_one_file() { shift } else { end };
        let right = |left: usize| usize::try_from(signed(left).saturating_add(first.shift));
        let run = |left, len| Run {
            left,
            right: right(left).unwrap_or_default(),
            len,
        };
        let cuts = end.saturating_sub(first.at) > step;
        let start = if cuts {
            self.valley(first.at, step)
        } else {
            first.at
        };
        let head = (start > first.at).then(|| run(first.at, start.saturating_sub(first.at)));
        let rest = (start..end).step_by(step.max(1));
        let rest = rest.map(|left| run(left, step.min(end.saturating_sub(left))));
        head.into_iter().chain(rest).collect()
    }

    /// Where the tokens from `at` on agree least, in sum, with those `shift` after them.
    pub(super) fn valley(&self, at: usize, shift: usize) -> usize {
        let none = HashMap::new();
        let later = |at: usize| self.left.get(at.saturating_add(shift));
        let weighs = |at: usize| Some(weight(self.left.get(at)?, later(at)?, &none));
        let sum = |sum: &mut i64, weight: i64| {
            *sum = sum.saturating_add(weight);
            Some(*sum)
        };
        let sums = (at..at.saturating_add(shift))
            .map_while(weighs)
            .scan(0, sum);
        let low = sums.enumerate().min_by_key(|(_, sum)| *sum);
        let low = low.filter(|(_, sum)| *sum < 0);
        low.map_or(at, |(into, _)| at.saturating_add(into).saturating_add(1))
    }

    /// The runs of some seeds on their diagonals, in order.
    pub(super) fn runs(&self, seeds: &[Seed]) -> Vec<Run> {
        let gram = self.limits.gram;
        let near = |one: &Seed, next: &Seed| next.at.saturating_sub(one.at) <= gram;
        let diagonal = |one: &Seed, next: &Seed| one.shift == next.shift && near(one, next);
        let ends = seeds
            .chunk_by(diagonal)
            .filter_map(|seeds| seeds.first().zip(seeds.last()));
        let mut runs: Vec<Run> = ends
            .flat_map(|(first, last)| self.pieces(first, last))
            .collect();
        runs.sort_unstable_by_key(|run| (run.left, run.right));
        runs
    }

    /// The pairs of some runs, and of each run that a chain cut, read whole: a copy can start there.
    pub(super) fn found(&self, runs: &[Run]) -> Vec<Pair> {
        let (chains, cut) = self.chains(runs);
        let mut found: Vec<Pair> = chains.iter().flat_map(|chain| self.said(chain)).collect();
        for pair in cut.into_iter().flat_map(|run| self.agreed(&[run])) {
            let covered = found.iter().any(|other| other.covers(&pair));
            found.retain(|other| covered || !pair.covers(other));
            found.extend((!covered).then_some(pair));
        }
        found
    }

    /// The runs of one copy together, with the runs that a chain cut to join them. A chain starts
    /// at a run that no chain holds, and each run after it joins if it follows the chain.
    pub(super) fn chains(&self, runs: &[Run]) -> (Vec<Vec<Run>>, Vec<Run>) {
        let mut used = vec![false; runs.len()];
        let (mut found, mut cut) = (Vec::new(), Vec::new());
        for (start, first) in runs.iter().enumerate() {
            if used.get(start) == Some(&false) {
                let rest = runs
                    .iter()
                    .zip(used.iter_mut())
                    .skip(start.saturating_add(1));
                found.push(self.chain(*first, rest, &mut cut));
            }
        }
        (found, cut)
    }

    fn chain(&self, first: Run, rest: Rest<'_>, cut: &mut Vec<Run>) -> Vec<Run> {
        let near = |end: &Run, run: &Run| run.left <= end.on_left().end.saturating_add(GAP);
        let (mut chain, mut rest) = (vec![first], rest.peekable());
        let follows = |chain: &[Run], run: &Run| chain.last().is_some_and(|end| near(end, run));
        while let Some((run, used)) = rest.next_if(|(run, _)| follows(&chain, run)) {
            *used = *used || self.join(&mut chain, *run, cut);
        }
        chain
    }

    /// Joins `run` to the end of a chain where it follows it, and keeps it whole where it was cut.
    fn join(&self, chain: &mut Vec<Run>, run: Run, cut: &mut Vec<Run>) -> bool {
        let Some(next) = self.after(chain, run) else {
            return false;
        };
        if next.len < run.len {
            cut.push(run);
        }
        chain.push(next);
        true
    }

    /// What `run` adds to the end of a chain, if it follows the chain in both places.
    pub(super) fn after(&self, chain: &[Run], run: Run) -> Option<Run> {
        let (first, last) = (chain.first()?, chain.last()?);
        let (left, right) = (last.on_left().end, last.on_right().end);
        if run.right < last.right || run.right > right.saturating_add(GAP) {
            return None;
        }
        let over = left
            .saturating_sub(run.left)
            .max(right.saturating_sub(run.right));
        let start = run.left.saturating_add(over);
        let room = if self.is_one_file() {
            first.right.saturating_sub(start)
        } else {
            run.len
        };
        let len = run.len.saturating_sub(over).min(room);
        (len > 0).then_some(Run {
            left: start,
            right: run.right.saturating_add(over),
            len,
        })
    }

    /// The token pairs of a chain, in order.
    fn aligned<'b>(&'b self, chain: &'b [Run]) -> impl Iterator<Item = (&'b Token, &'b Token)> {
        let tokens = |run: &'b Run| {
            of(self.left, run.on_left())
                .iter()
                .zip(of(self.right, run.on_right()))
        };
        chain.iter().flat_map(tokens)
    }

    /// The pairs of a chain: those whose content agrees, or the shape where nothing else does.
    fn said(&self, chain: &[Run]) -> Vec<Pair> {
        let found = self.agreed(chain);
        if self.limits.shapes && found.is_empty() {
            return self.judged(chain.to_vec(), Some(Likeness::Shape));
        }
        found
    }

    /// The pairs of a chain whose content agrees. A local alignment finds them: what agrees adds,
    /// what differs takes away, and a part is a stretch with the largest sum.
    fn agreed(&self, chain: &[Run]) -> Vec<Pair> {
        let weights = self.weights(chain);
        let (mut found, mut left) = (Vec::new(), vec![(0, weights.len())]);
        while let Some((start, end)) = left.pop() {
            let long = end.saturating_sub(start) >= self.limits.tokens;
            if let Some(best) = heaviest(&weights, start..end).filter(|_| long) {
                left.extend([(start, best.start), (best.end, end)]);
                found.extend(self.judged(self.trimmed(&cut(chain, &best)), None));
            }
        }
        found
    }

    /// What each token pair of a chain weighs.
    fn weights(&self, chain: &[Run]) -> Vec<i64> {
        let renames = renames(self.aligned(chain));
        let weighed = |(left, right): (&Token, &Token)| weight(left, right, &renames);
        self.aligned(chain).map(weighed).collect()
    }

    /// A part without the edges that say nothing on lines shared with other code, such as `);`.
    fn trimmed(&self, runs: &[Run]) -> Vec<Run> {
        let size: usize = runs.iter().map(|run| run.len).sum();
        let pairs = || runs.iter().flat_map(Run::pairs);
        let start = pairs().take_while(|at| self.loose(*at, begins)).count();
        let loose = pairs().rev().take_while(|at| self.loose(*at, ends)).count();
        let end = size.saturating_sub(loose).max(start);
        cut(runs, &(start..end))
    }

    /// Whether a token pair at an edge of a part says nothing, on a line with code past that edge:
    /// `edge` says whether a token is the first of its line, or the last.
    fn loose(&self, (left, right): (usize, usize), edge: fn(&[Token], usize) -> bool) -> bool {
        let says = self.left.get(left).is_some_and(|token| token.kind.says());
        !(says || (edge(self.left, left) && edge(self.right, right)))
    }

    /// The pairs that a part holds: the whole of it, or where too little is shared, each side of
    /// its widest gap.
    pub(super) fn judged(&self, part: Vec<Run>, likeness: Option<Likeness>) -> Vec<Pair> {
        let (mut found, mut left) = (Vec::new(), vec![part]);
        while let Some(runs) = left.pop() {
            let likeness = likeness.unwrap_or_else(|| self.likeness(&runs));
            let mut pair = Pair {
                files: self.files,
                likeness,
                runs,
            };
            let wide = pair.width();
            if pair.shared() >= self.limits.tokens
                && pair.shared().saturating_mul(5) < wide.saturating_mul(2)
            {
                let after = pair.runs.split_off(widest_gap(&pair.runs));
                left.extend([pair.runs, after]);
            } else if pair.shared() >= self.limits.tokens && self.holds(&pair) {
                found.push(pair);
            }
        }
        found
    }

    /// Whether a pair has its lines and says enough of its own; an identical or a shape copy does.
    fn holds(&self, pair: &Pair) -> bool {
        let lines = lines(of(self.left, pair.left())).min(lines(of(self.right, pair.right())));
        let same = |(one, other): &(&Token, &Token)| one.kind.says() && one.text == other.text;
        let alike = self.aligned(&pair.runs).filter(same);
        let words: HashSet<u64> = alike.map(|(one, _)| one.text).collect();
        let free = matches!(pair.likeness, Likeness::Identical | Likeness::Shape);
        lines >= self.limits.lines && (free || words.len() >= WORDS)
    }

    fn likeness(&self, runs: &[Run]) -> Likeness {
        let same = self.aligned(runs).all(|(x, y)| x.text == y.text);
        match runs.len() {
            1 if same => Likeness::Identical,
            1 => Likeness::Renamed,
            _ => Likeness::Edited,
        }
    }
}

/// Where the widest gap of `runs` is, as the number of the run after it.
pub(super) fn widest_gap(runs: &[Run]) -> usize {
    let gap = |(_, [before, after]): &(usize, &[Run; 2])| {
        let apart = after.left.saturating_sub(before.left);
        let apart = apart.max(after.right.saturating_sub(before.right));
        apart.saturating_sub(before.len)
    };
    let widest = runs.array_windows().enumerate().max_by_key(gap);
    widest.map_or(0, |(at, _)| at.saturating_add(1))
}

/// What a pair of tokens adds to a match, or takes away from it.
pub(super) fn weight(left: &Token, right: &Token, renames: &HashMap<u64, u64>) -> i64 {
    if !left.kind.says() {
        0
    } else if left.text == right.text || renames.get(&left.text) == Some(&right.text) {
        AGREES
    } else if left.kind == Kind::Text {
        let more = (left.size.max(right.size) / TEXT_STEP).min(TEXT_TIMES);
        DIFFERS
            .saturating_mul(signed(more).saturating_add(1))
            .saturating_neg()
    } else {
        DIFFERS.saturating_neg()
    }
}

/// The stretch of `span` with the largest sum, with the tokens around it that weigh nothing; none
/// where no stretch has a sum over zero.
pub(super) fn heaviest(weights: &[i64], span: Span) -> Option<Span> {
    let (mut sum, mut from, mut best) = (0, span.start, None);
    for (at, weight) in weights.iter().enumerate().take(span.end).skip(span.start) {
        (sum, from) = if sum > 0 { (sum, from) } else { (0, at) };
        sum = weight.saturating_add(sum);
        if sum > best.as_ref().map_or(0, |(top, _)| *top) {
            best = Some((sum, from..at.saturating_add(1)));
        }
    }
    best.map(|(_, best)| widened(weights, &span, best))
}

/// A stretch with the tokens around it in `span` that weigh nothing.
fn widened(weights: &[i64], span: &Span, mut best: Span) -> Span {
    let nothing = |at: usize| weights.get(at) == Some(&0);
    while best.end < span.end && nothing(best.end) {
        best.end = best.end.saturating_add(1);
    }
    while best.start > span.start && best.start.checked_sub(1).is_some_and(nothing) {
        best.start = best.start.saturating_sub(1);
    }
    best
}

/// The part of a chain that holds the tokens in `span`, counted over the chain's runs.
pub(super) fn cut(chain: &[Run], span: &Span) -> Vec<Run> {
    let mut before = 0_usize;
    let part = |run: &Run| {
        let here = before..before.saturating_add(run.len);
        before = here.end;
        let (from, until) = (span.start.max(here.start), span.end.min(here.end));
        let into = from.saturating_sub(here.start);
        let run = Run {
            left: run.left.saturating_add(into),
            right: run.right.saturating_add(into),
            len: until.saturating_sub(from),
        };
        (from < until).then_some(run)
    };
    chain.iter().filter_map(part).collect()
}
