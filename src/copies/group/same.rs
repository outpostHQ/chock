//! Which places of some pairs are one place, and which of those say the same.

use std::cmp::Reverse;
use std::mem::take;

use super::{Pair, Place, both};

/// Which places of the pairs are one place, and which of those say the same.
pub(super) struct Same {
    /// For each side of each pair, the number of its place: the sides of pair `n` are `2n` and
    /// `2n + 1`.
    pub(super) sides: Vec<usize>,
    pub(super) places: Vec<Place>,
    /// For each place, a place of its group; the first place of the group once all are joined.
    pub(super) parents: Vec<usize>,
}

impl Same {
    pub(super) fn of(pairs: &[Pair]) -> Self {
        let (places, sides) = numbered(&pairs.iter().flat_map(both).collect::<Vec<Place>>());
        let parents = (0..places.len()).collect();
        let mut same = Self {
            sides,
            places,
            parents,
        };
        same.join();
        same
    }

    /// Puts the two places of each pair in one group, and each place right under its first place.
    fn join(&mut self) {
        let sides = take(&mut self.sides);
        for [left, right] in sides.as_chunks::<2>().0 {
            let (left, right) = (self.top(*left), self.top(*right));
            self.set(left.max(right), left.min(right));
        }
        self.sides = sides;
        let tops: Vec<usize> = (0..self.parents.len()).map(|at| self.top(at)).collect();
        self.parents = tops;
    }

    /// The group of a pair, as the first place of the group.
    pub(super) fn group_of(&self, pair: usize) -> usize {
        let (pairs, _) = self.sides.as_chunks::<2>();
        pairs.get(pair).map_or(0, |[left, _]| self.parent(*left))
    }

    /// Where the two sides of a pair are.
    pub(super) fn places_of(&self, pair: usize) -> impl Iterator<Item = &Place> {
        let (pairs, _) = self.sides.as_chunks::<2>();
        let sides = pairs.get(pair).into_iter().flatten();
        sides.filter_map(|side| self.places.get(*side))
    }

    fn parent(&self, at: usize) -> usize {
        self.parents.get(at).copied().unwrap_or(at)
    }

    fn set(&mut self, at: usize, parent: usize) {
        if let Some(slot) = self.parents.get_mut(at) {
            *slot = parent;
        }
    }

    /// The first place of the group, with the way to it made shorter.
    fn top(&mut self, mut at: usize) -> usize {
        while self.parent(at) != at {
            let above = self.parent(self.parent(at));
            self.set(at, above);
            at = above;
        }
        at
    }
}

/// Each place once, and for each side the number of its place: see [`Seen::number`].
fn numbered(sides: &[Place]) -> (Vec<Place>, Vec<usize>) {
    let mut order: Vec<(usize, &Place)> = sides.iter().enumerate().collect();
    order.sort_by_key(|(_, place)| (place.file, place.start, Reverse(place.end)));
    let mut seen = Seen::default();
    let number = |(side, place): (usize, &Place)| (side, seen.number(place));
    let mut numbers: Vec<(usize, usize)> = order.into_iter().map(number).collect();
    numbers.sort_unstable();
    let numbers = numbers.into_iter().map(|(_, number)| number).collect();
    (seen.cores, numbers)
}

/// The places seen so far, the part of each that every place numbered the same holds, and those
/// that a later place can still be the same as.
#[derive(Default)]
struct Seen {
    places: Vec<Place>,
    cores: Vec<Place>,
    open: Vec<usize>,
}

impl Seen {
    /// The number of a place: one seen before that has four tokens in five of it and back, or a
    /// new one.
    fn number(&mut self, place: &Place) -> usize {
        let places = &self.places;
        let holds = |at: &usize| places.get(*at).is_some_and(|open| open.may_hold(place));
        self.open.retain(holds);
        let same = |at: &usize| places.get(*at).is_some_and(|other| other.is_same(place));
        let found = self.open.iter().copied().find(same);
        let found = self.narrowed(found, place);
        found.unwrap_or_else(|| self.added(place))
    }

    /// The number `found`, if there is one, whose core is cut to the part that `place` holds too.
    fn narrowed(&mut self, found: Option<usize>, place: &Place) -> Option<usize> {
        if let Some(core) = found.and_then(|at| self.cores.get_mut(at)) {
            (core.start, core.end) = (core.start.max(place.start), core.end.min(place.end));
        }
        found
    }

    /// A new place, and its number.
    fn added(&mut self, place: &Place) -> usize {
        self.open.push(self.places.len());
        self.places.push(place.clone());
        self.cores.push(place.clone());
        self.places.len().saturating_sub(1)
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::find::{Likeness, Run};
    use super::*;

    #[test]
    fn the_places_of_linked_pairs_are_one_group_under_its_first_place() {
        let pair = |left, right| Pair {
            files: (0, 0),
            runs: vec![Run {
                left,
                right,
                len: 30,
            }],
            likeness: Likeness::Identical,
        };
        let same = Same::of(&[pair(100, 200), pair(0, 100), pair(300, 400)]);
        assert_eq!(same.sides, [1, 2, 0, 1, 3, 4]);
        assert_eq!(same.parents, [0, 0, 0, 3, 3]);
        assert_eq!((same.group_of(0), same.group_of(2)), (0, 3));
        let mut same = same;
        same.set(5, 0);
        assert_eq!(
            same.parents,
            [0, 0, 0, 3, 3],
            "a place that is not there is not set"
        );
    }
}
