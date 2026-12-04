//! Code for the tests. The same seed gives the same code.
#![cfg(test)]

use super::asked::Asked;
use super::find::{LIMITS, Pair};
use super::report::Report;
use super::{Lines, Tree, written};

/// A generator of numbers that needs no crate.
#[derive(Debug, Clone)]
pub(crate) struct Dice(u64);

impl Dice {
    pub(crate) fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }

    /// A number under `sides`.
    pub(crate) fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 >> 40)
            .unwrap()
            .checked_rem(sides)
            .unwrap()
    }
}

/// How many seeds a property is tried with. Miri is a thousand times slower.
pub(crate) const SEEDS: u64 = if cfg!(miri) { 2 } else { 200 };

/// Lines of code with names, numbers and texts that only this seed has.
pub(crate) fn code(seed: u64, lines: usize) -> String {
    let mut dice = Dice::new(seed);
    let line = |_| {
        let form = dice.roll(6);
        let mut name = || format!("n{seed}x{}", dice.roll(5));
        let names = [name(), name(), name()];
        let number = seed
            .saturating_mul(100)
            .saturating_add(u64::try_from(dice.roll(90)).unwrap());
        shaped(form, &names, number)
    };
    (0..lines).map(line).collect()
}

/// The code of `parts` seeds, each one of `kinds`, with at least `kinds - 1` lines each.
pub(crate) fn assorted(dice: &mut Dice, parts: usize, kinds: usize) -> String {
    let mut roll = || dice.roll(kinds);
    let part = |_| {
        code(
            u64::try_from(roll()).unwrap().saturating_add(1),
            kinds.saturating_sub(1).saturating_add(roll()),
        )
    };
    (0..parts).map(part).collect()
}

/// One line of code in one of six forms.
fn shaped(form: usize, [first, second, third]: &[String; 3], number: u64) -> String {
    match form {
        0 => format!("let {first} = {second}({third}, {number});\n"),
        1 => format!("if {first} > {number} {{ {second}({third}); }}\n"),
        2 => format!("{first}.put({second} + {third} * {number});\n"),
        3 => format!("for {first} in {second} {{ {third}({first}, \"t{number}\"); }}\n"),
        4 => format!("match {first} {{ {number} => {second}, _ => {third} }}\n"),
        _ => format!("return {first}({second}, {third}).max({number});\n"),
    }
}

/// A tree with these files, as a read of a directory gives it.
pub(crate) fn tree(files: &[(&str, &str)]) -> Tree {
    let read = |(shown, source): &(&str, &str)| written(shown, source.as_bytes().to_vec());
    Tree {
        files: files.iter().filter_map(read).collect(),
        left_out: 0,
    }
}

/// The tree with its pairs at the gate's limits.
pub(crate) fn paired(files: &[(&str, &str)]) -> (Tree, Vec<Pair>) {
    let tree = tree(files);
    let pairs = tree.pairs(LIMITS, None);
    (tree, pairs)
}

/// The tree of some files, and its report on the whole tree as `words` ask for it.
pub(crate) fn reported(files: &[(&str, &str)], words: &[&str]) -> (Tree, Report) {
    let (tree, pairs) = paired(files);
    let report = Report::of(&tree, &pairs, &Asked::read(words).unwrap(), None);
    (tree, report)
}

pub(crate) fn lines(file: &str, first: u32, last: u32) -> Lines {
    let file = file.to_string();
    Lines { file, first, last }
}

/// Five lines and 53 tokens that each of these tests copies.
pub(crate) const COPY: &str = "\
let total = add(price, tax);
if total > limit { refuse(total); }
store.put(total + fee * 3);
for row in rows { print(row, \"paid\"); }
return store.close(total);
";

/// `COPY` one line down, with each `(from, to)` word renamed: the second place of many samples.
pub(crate) fn shifted(renames: &[(&str, &str)]) -> String {
    let moved = format!("one();\n{COPY}");
    renames
        .iter()
        .fold(moved, |text, (from, to)| text.replace(from, to))
}

/// The files `a.rs`, which holds `COPY`, and `b.rs`, which holds `second`, then the `rest`.
pub(crate) fn beside<'a>(second: &'a str, rest: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
    let pair = [("a.rs", COPY), ("b.rs", second)];
    pair.into_iter().chain(rest.iter().copied()).collect()
}
