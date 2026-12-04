//! Groups: every place that says the same together, and how much of a tree the copies are.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::find::{Likeness, Pair, Span, lines, of};
use super::{Token, Tree};

mod same;

use same::Same;

/// Tokens in one file.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Place {
    pub(crate) file: usize,
    pub(crate) start: usize,
    pub(crate) end: usize,
}

impl Place {
    pub(crate) fn of(file: usize, span: &Span) -> Self {
        Self {
            file,
            start: span.start,
            end: span.end,
        }
    }

    pub(crate) fn span(&self) -> Span {
        self.start..self.end
    }

    /// Its tokens in a tree; none where the tree has no such file.
    pub(crate) fn tokens<'a>(&self, tree: &'a Tree) -> &'a [Token] {
        let file = tree.files.get(self.file);
        file.map_or(&[], |file| of(&file.tokens, self.span()))
    }

    fn len(&self) -> usize {
        self.end.saturating_sub(self.start)
    }

    /// Whether a place that starts no earlier can still be the same place.
    fn may_hold(&self, later: &Self) -> bool {
        let into = later.start.saturating_sub(self.start);
        self.file == later.file && into.saturating_mul(5) <= self.len()
    }

    /// How many tokens two places have together.
    pub(crate) fn overlap(&self, other: &Self) -> usize {
        let together = self.end.min(other.end);
        let together = together.saturating_sub(self.start.max(other.start));
        if self.file == other.file { together } else { 0 }
    }

    /// Whether four tokens in five of this place are in the other.
    fn is_in(&self, other: &Self) -> bool {
        self.overlap(other).saturating_mul(5) >= self.len().saturating_mul(4)
    }

    /// How far into this place another starts, in thousandths of this one.
    fn spot(&self, inner: &Self) -> usize {
        let into = inner.start.saturating_sub(self.start).saturating_mul(1000);
        into.checked_div(self.len()).unwrap_or_default()
    }

    /// Whether each of two places is in the other.
    fn is_same(&self, other: &Self) -> bool {
        self.is_in(other) && other.is_in(self)
    }
}

/// Places that say the same.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Group {
    /// How alike the two least alike places are.
    pub(crate) likeness: Likeness,
    /// At least two, and no two with a token together.
    pub(crate) places: Vec<Place>,
    /// About how many lines of code go when the common part is there once.
    pub(crate) lines: usize,
}

impl Group {
    /// Whether each place of `inner` is in a place of its own of this group, the first in `at`, and
    /// as far into each: two in one place, or at other spots, are a copy that this group does not say.
    fn holds(&self, inner: &Self, at: usize) -> bool {
        let home = |place: &Place| self.places.iter().position(|outer| place.is_in(outer));
        let homes: Option<Vec<usize>> = inner.places.iter().map(home).collect();
        let homes = homes.unwrap_or_default();
        let own: BTreeSet<&usize> = homes.iter().collect();
        let spot = |(place, home): (&Place, &usize)| Some(self.places.get(*home)?.spot(place));
        let spots: BTreeSet<usize> = inner.places.iter().zip(&homes).filter_map(spot).collect();
        let near = spots
            .first()
            .zip(spots.last())
            .is_none_or(|(x, y)| y.saturating_sub(*x) <= 200);
        near && homes.first() == Some(&at) && own.len() == inner.places.len()
    }
}

/// The groups in some pairs, with the one that removes the most lines first.
pub(crate) fn groups(tree: &Tree, pairs: &[Pair]) -> Vec<Group> {
    let (mut found, rest) = grouped(tree, pairs);
    let apart = |group: &Group| group.places.array_windows().all(|[x, y]| x.overlap(y) == 0);
    found.extend(grouped(tree, &rest).0.into_iter().filter(apart));
    let order = |group: &Group| (Reverse(group.lines), group.likeness);
    found.sort_by(|one, other| (order(one), &one.places).cmp(&(order(other), &other.places)));
    outermost(found)
}

/// The groups of some pairs, and the pairs whose places their group does not keep: such a pair
/// says another copy, as one that spans two places of the group.
fn grouped(tree: &Tree, pairs: &[Pair]) -> (Vec<Group>, Vec<Pair>) {
    let same = Same::of(pairs);
    let mut together: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for pair in 0..pairs.len() {
        together.entry(same.group_of(pair)).or_default().push(pair);
    }
    let (mut found, mut rest) = (Vec::new(), Vec::new());
    for members in together.values() {
        let all: Vec<&Pair> = members.iter().filter_map(|at| pairs.get(*at)).collect();
        let shared: usize = all.iter().map(|pair| pair.shared()).sum();
        let wide: usize = all.iter().map(|pair| pair.width()).sum();
        let places = places(&same, members, &all);
        let kept: BTreeSet<&Place> = places.iter().collect();
        let lost = |at: &&usize| !same.places_of(**at).all(|place| kept.contains(place));
        let gone: Vec<&Pair> = members
            .iter()
            .filter(lost)
            .filter_map(|at| pairs.get(*at))
            .collect();
        if gone.len() < members.len() {
            rest.extend(gone.into_iter().cloned());
        }
        let lines = others(tree, &places)
            .saturating_mul(shared)
            .checked_div(wide);
        let likeness = all.iter().map(|pair| pair.likeness).max();
        found.push(Group {
            likeness: likeness.unwrap_or(Likeness::Shape),
            places,
            lines: lines.unwrap_or_default(),
        });
    }
    (found, rest)
}

fn both(pair: &Pair) -> [Place; 2] {
    [
        Place::of(pair.files.0, &pair.left()),
        Place::of(pair.files.1, &pair.right()),
    ]
}

/// The places of some pairs that have no token together; where fewer than two are left, the two
/// places of the pair that shares the most.
fn places(same: &Same, members: &[usize], all: &[&Pair]) -> Vec<Place> {
    let sides: BTreeSet<&Place> = members.iter().flat_map(|at| same.places_of(*at)).collect();
    let places = apart(sides.into_iter().cloned().collect());
    if places.len() >= 2 {
        return places;
    }
    let best = all.iter().rev().max_by_key(|pair| pair.shared());
    best.map_or(Vec::new(), |pair| both(pair).to_vec())
}

/// The lines of code of every place but the largest: what goes when the common part stays once.
fn others(tree: &Tree, places: &[Place]) -> usize {
    let sizes: Vec<usize> = places
        .iter()
        .map(|place| lines(place.tokens(tree)))
        .collect();
    let largest = sizes.iter().max().copied().unwrap_or_default();
    sizes.iter().sum::<usize>().saturating_sub(largest)
}

/// The most places that have no token together.
fn apart(mut places: Vec<Place>) -> Vec<Place> {
    places.sort_by_key(|place| (place.file, place.end, Reverse(place.start)));
    let mut kept: Vec<Place> = Vec::new();
    for place in places {
        if kept.last().is_none_or(|last| last.overlap(&place) == 0) {
            kept.push(place);
        }
    }
    kept
}

/// For each file, where the kept groups have a place: the number of the group, and of the place.
type Near = HashMap<usize, Vec<(usize, usize)>>;

/// The groups that are not a part of a larger group.
fn outermost(found: Vec<Group>) -> Vec<Group> {
    let (mut kept, mut near): (Vec<Group>, Near) = (Vec::new(), Near::new());
    for group in found {
        if !is_part(&group, &kept, &near) {
            for (at, place) in group.places.iter().enumerate() {
                near.entry(place.file).or_default().push((kept.len(), at));
            }
            kept.push(group);
        }
    }
    kept
}

/// Whether each place of a group is in a place of one kept group that has as many places.
fn is_part(group: &Group, kept: &[Group], near: &Near) -> bool {
    let file = group.places.first().map(|first| first.file);
    let near = file.and_then(|file| near.get(&file)).into_iter().flatten();
    let holds = |(larger, at): &(usize, usize)| kept.get(*larger).map(|larger| (larger, *at));
    near.filter_map(holds)
        .any(|(larger, at)| larger.holds(group, at))
}

/// For each file, the lines of code that some copy covers.
pub(crate) fn copied(tree: &Tree, pairs: &[Pair]) -> Vec<BTreeSet<u32>> {
    let mut found: BTreeMap<usize, BTreeSet<u32>> = BTreeMap::new();
    let counted = pairs.iter().filter(|pair| pair.likeness != Likeness::Shape);
    for place in counted.flat_map(both) {
        let lines = place.tokens(tree).iter().map(|token| token.line);
        found.entry(place.file).or_default().extend(lines);
    }
    let lines = |file| found.remove(&file).unwrap_or_default();
    (0..tree.files.len()).map(lines).collect()
}

#[cfg(test)]
mod tests {
    use super::super::find::Run;
    use super::super::samples::{COPY, code, paired, tree};
    use super::*;

    fn place(file: usize, start: usize, end: usize) -> Place {
        Place { file, start, end }
    }

    fn pair(files: (usize, usize), left: usize, right: usize, len: usize) -> Pair {
        Pair {
            files,
            runs: vec![Run { left, right, len }],
            likeness: Likeness::Identical,
        }
    }

    /// Each group as its likeness, its lines and the places.
    fn rows(files: &[(&str, &str)]) -> Vec<String> {
        let (tree, pairs) = paired(files);
        let row = |group: &Group| {
            let place = |place: &Place| {
                let file = tree.files.get(place.file).unwrap();
                let (first, last) = file.lines(&place.span());
                format!("{}:{first}-{last}", file.shown)
            };
            let places: Vec<String> = group.places.iter().map(place).collect();
            format!(
                "{} {} {}",
                group.likeness.word(),
                group.lines,
                places.join(" ")
            )
        };
        groups(&tree, &pairs).iter().map(row).collect()
    }

    #[test]
    fn places_have_tokens_together_only_in_one_file() {
        assert_eq!(place(0, 2, 8).overlap(&place(0, 5, 9)), 3);
        assert_eq!(place(0, 5, 9).overlap(&place(0, 2, 8)), 3);
        assert_eq!(place(0, 0, 4).overlap(&place(0, 4, 9)), 0);
        assert_eq!(place(0, 0, 4).overlap(&place(0, 7, 9)), 0);
        assert_eq!(place(0, 2, 8).overlap(&place(1, 2, 8)), 0);
        assert_eq!(place(0, 2, 8).span(), 2..8);
        assert_eq!(Place::of(3, &(4..6)), place(3, 4, 6));
    }

    #[test]
    fn a_place_is_in_another_with_four_tokens_in_five() {
        assert!(place(0, 0, 10).is_in(&place(0, 2, 90)));
        assert!(!place(0, 0, 10).is_in(&place(0, 3, 90)));
        assert!(!place(0, 0, 90).is_in(&place(0, 0, 10)));
        assert!(place(0, 0, 10).may_hold(&place(0, 2, 10)));
        assert!(!place(0, 0, 10).may_hold(&place(0, 3, 13)));
        assert!(!place(0, 0, 10).may_hold(&place(1, 0, 10)));
        assert!(place(0, 5, 15).may_hold(&place(0, 7, 15)));
        assert!(!place(0, 5, 15).may_hold(&place(0, 8, 15)));
    }

    #[test]
    fn every_place_that_says_the_same_is_in_one_group() {
        let other = format!("one();\n{COPY}");
        assert_eq!(
            rows(&[("a.rs", COPY), ("b.rs", &other), ("c.rs", COPY)]),
            ["identical 10 a.rs:1-5 b.rs:2-6 c.rs:1-5"]
        );
        assert_eq!(rows(&[("a.rs", COPY)]), [""; 0]);
    }

    #[test]
    fn the_likeness_of_a_group_is_that_of_its_least_alike_places() {
        let renamed = COPY.replace("total", "sum");
        assert_eq!(
            rows(&[("a.rs", COPY), ("b.rs", COPY), ("c.rs", &renamed)]),
            ["renamed 10 a.rs:1-5 b.rs:1-5 c.rs:1-5"]
        );
    }

    #[test]
    fn the_group_that_removes_the_most_lines_is_first() {
        let long = code(7, 12);
        let files = [
            ("a.rs", COPY),
            ("b.rs", COPY),
            ("c.rs", long.as_str()),
            ("d.rs", long.as_str()),
        ];
        let first = "identical 12 c.rs:1-12 d.rs:1-12";
        assert_eq!(rows(&files), [first, "identical 5 a.rs:1-5 b.rs:1-5"]);
    }

    #[test]
    fn a_part_of_a_group_is_no_group_of_its_own() {
        let whole = format!("{COPY}{}", code(8, 8));
        let files = [("a.rs", whole.as_str()), ("b.rs", whole.as_str())];
        assert_eq!(rows(&files), ["identical 13 a.rs:1-13 b.rs:1-13"]);
        let files = [files[0], files[1], ("c.rs", COPY)];
        assert_eq!(
            rows(&files),
            [
                "identical 13 a.rs:1-13 b.rs:1-13",
                "identical 10 a.rs:1-5 b.rs:1-5 c.rs:1-5"
            ]
        );
    }

    #[test]
    fn an_outer_group_holds_each_place_of_the_inner_one() {
        let group = |places: &[Place]| Group {
            likeness: Likeness::Identical,
            places: places.to_vec(),
            lines: 1,
        };
        let outer = group(&[place(0, 0, 100), place(1, 0, 100)]);
        let inner = group(&[place(0, 10, 50), place(1, 10, 50)]);
        let kept = |groups: &[&Group]| outermost(groups.iter().copied().cloned().collect());
        assert_eq!(kept(&[&outer, &inner]), std::slice::from_ref(&outer));
        assert_eq!(kept(&[&outer, &outer]), std::slice::from_ref(&outer));
        let near = group(&[place(0, 10, 30), place(1, 30, 50)]);
        assert_eq!(kept(&[&outer, &near]), std::slice::from_ref(&outer));
        assert!(
            outer.holds(&near, 0) && !outer.holds(&near, 1),
            "the first is in the place at 0"
        );
        assert_eq!(place(0, 100, 200).spot(&place(0, 150, 160)), 500);
        assert_eq!(place(0, 100, 100).spot(&place(0, 150, 160)), 0);
        for (places, why) in [
            (
                vec![place(0, 10, 50), place(1, 90, 150)],
                "a place half out",
            ),
            (
                vec![place(0, 10, 30), place(0, 40, 60), place(1, 10, 30)],
                "more places",
            ),
            (vec![place(2, 10, 50), place(3, 10, 50)], "other files"),
            (
                vec![place(1, 10, 50), place(1, 60, 100)],
                "two in one place",
            ),
            (vec![place(0, 10, 30), place(1, 31, 51)], "at other spots"),
        ] {
            let stays = group(&places);
            assert_eq!(kept(&[&outer, &stays]), [outer.clone(), stays], "{why}");
        }
        let other = group(&[place(2, 10, 50), place(3, 10, 50)]);
        assert_eq!(kept(&[&other, &outer, &inner]), [other, outer]);
    }

    #[test]
    fn places_that_nearly_cover_each_other_are_one_place() {
        let pairs = [
            pair((0, 1), 0, 0, 50),
            pair((0, 2), 5, 0, 48),
            pair((1, 2), 60, 60, 30),
        ];
        let same = Same::of(&pairs);
        assert_eq!(
            same.sides,
            [0, 1, 0, 3, 2, 4],
            "0..50 and 5..53 in one file, as the part that both hold"
        );
        let places = [
            place(0, 5, 50),
            place(1, 0, 50),
            place(1, 60, 90),
            place(2, 0, 48),
            place(2, 60, 90),
        ];
        assert_eq!(same.places, places);
        assert_eq!(same.parents, [0, 0, 2, 0, 2]);
        let far = [pair((0, 1), 0, 0, 50), pair((0, 2), 11, 0, 50)];
        assert_eq!(Same::of(&far).sides, [0, 2, 1, 3]);
        let small = [pair((0, 1), 0, 0, 50), pair((0, 2), 5, 0, 20)];
        assert_eq!(Same::of(&small).sides, [0, 2, 1, 3]);
    }

    #[test]
    fn a_chain_of_pairs_is_one_group_from_whichever_end() {
        let pairs = [
            pair((4, 5), 0, 0, 9),
            pair((3, 4), 0, 0, 9),
            pair((2, 3), 0, 0, 9),
            pair((0, 1), 0, 0, 9),
        ];
        let same = Same::of(&pairs);
        let tops: Vec<usize> = (0..4).map(|pair| same.group_of(pair)).collect();
        assert_eq!(tops, [2, 2, 2, 0]);
        assert_eq!(same.group_of(4), 0, "no such pair");
    }

    #[test]
    fn the_most_places_that_are_apart_stay() {
        let all = vec![
            place(0, 0, 30),
            place(0, 0, 10),
            place(0, 10, 20),
            place(0, 5, 12),
            place(1, 0, 30),
        ];
        assert_eq!(
            apart(all),
            [place(0, 0, 10), place(0, 10, 20), place(1, 0, 30)]
        );
        assert_eq!(
            apart(vec![place(0, 0, 9), place(0, 2, 9)]),
            [place(0, 2, 9)]
        );
        assert_eq!(apart(Vec::new()), []);
    }

    /// Two places of one file that overlap in other pairs still make the group of their best pair.
    #[test]
    fn a_group_always_has_two_places() {
        let source = "let a = f(b, 1);\nlet c = g(a, 2);\nx +=\ny;\n".repeat(5);
        let tree = tree(&[("a.rs", &source)]);
        let places = |pairs: &[Pair]| -> Vec<Vec<Place>> {
            groups(&tree, pairs)
                .into_iter()
                .map(|group| group.places)
                .collect()
        };
        let pairs = [pair((0, 0), 0, 30, 60), pair((0, 0), 10, 60, 60)];
        assert_eq!(places(&pairs), [vec![place(0, 10, 60), place(0, 60, 120)]]);
        let chain = [pair((0, 0), 0, 30, 40), pair((0, 0), 30, 60, 40)];
        let again = grouped(&tree, &chain).1;
        assert!(
            again.is_empty(),
            "a group that keeps no pair whole gives none back: {again:?}"
        );
        let pairs = [pair((0, 0), 0, 60, 60)];
        assert_eq!(places(&pairs), [vec![place(0, 0, 60), place(0, 60, 120)]]);
        let near = [pair((0, 0), 0, 50, 51), pair((0, 0), 50, 0, 60)];
        assert_eq!(places(&near), [vec![place(0, 50, 110), place(0, 0, 60)]]);
    }

    /// A pair whose place its group drops for two smaller ones is a group of its own.
    #[test]
    fn a_pair_that_its_group_cannot_keep_is_a_group_of_its_own() {
        let tree = tree(&[
            ("a.rs", &"x(y);\n".repeat(30)),
            ("b.rs", &"z(w);\n".repeat(30)),
        ]);
        let mut spread = pair((0, 1), 0, 100, 20);
        spread.runs = [0, 10]
            .map(|at| Run {
                left: at,
                right: 100 + 3 * at,
                len: 10,
            })
            .to_vec();
        let pairs = [
            pair((0, 1), 0, 0, 20),
            pair((0, 1), 20, 0, 20),
            spread,
            pair((0, 1), 0, 100, 40),
        ];
        let found: Vec<Vec<Place>> = groups(&tree, &pairs)
            .into_iter()
            .map(|group| group.places)
            .collect();
        let held = [(0, 0, 20), (0, 20, 40), (1, 0, 20), (1, 100, 140)]
            .map(|(file, start, end)| place(file, start, end));
        let spans = vec![place(0, 0, 40), place(1, 100, 140)];
        assert_eq!(found, [held.to_vec(), spans], "{found:?}");
        assert_eq!(grouped(&tree, &pairs).1, [pairs[3].clone()]);
    }

    #[test]
    fn the_removable_lines_are_the_shared_part_of_all_but_the_largest_place() {
        let source = "a =\nb +\nc;\n".repeat(40);
        let tree = tree(&[("a.rs", &source), ("b.rs", &source)]);
        let edited = Pair {
            files: (0, 1),
            runs: vec![
                Run {
                    left: 0,
                    right: 0,
                    len: 30,
                },
                Run {
                    left: 40,
                    right: 50,
                    len: 30,
                },
            ],
            likeness: Likeness::Edited,
        };
        let found = groups(&tree, std::slice::from_ref(&edited));
        assert_eq!((edited.left(), edited.right()), (0..70, 0..80));
        let first = found.first().unwrap();
        assert_eq!(
            (first.lines, first.likeness),
            (35 * 60 / 80, Likeness::Edited)
        );
        let found = groups(&tree, &[pair((0, 1), 0, 0, 60)]);
        assert_eq!(found.first().map(|group| group.lines), Some(30));
    }

    #[test]
    fn a_line_is_copied_once_however_many_copies_cover_it() {
        let (tree, pairs) = paired(&[
            ("a.rs", COPY),
            ("b.rs", COPY),
            ("c.rs", COPY),
            ("d.rs", "x();\n"),
        ]);
        let lines: Vec<usize> = copied(&tree, &pairs).iter().map(BTreeSet::len).collect();
        assert_eq!(lines, [5, 5, 5, 0]);
        let mut shapes = pairs;
        for pair in &mut shapes {
            pair.likeness = Likeness::Shape;
        }
        assert!(copied(&tree, &shapes).iter().all(BTreeSet::is_empty));
    }
}
