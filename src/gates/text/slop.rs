//! The comment-length gate: a ratchet on comment blocks longer than two lines, counted per file.

use crate::project;
use crate::run::baseline::{Keys, Series};
use crate::run::verdicts::Reads;
use crate::run::{Ctx, Gate, Group, Kind};
use crate::slop;

/// The `slop` gate: comment blocks longer than two lines, counted per file.
pub const GATE: Gate = Gate::new(
    "slop",
    Group::Quality,
    Kind::Ratchet {
        measure,
        keys: Keys::Items,
        unit: "over-long comment block(s)",
    },
    "comment blocks longer than two lines, per file",
)
.reading(Reads::tree("slop-v1"));

/// Keyed by file, not block, so an edit above a block does not read as new debt.
fn measure(ctx: &Ctx) -> Result<Series, String> {
    let blocks = slop::scan(&ctx.root)?;
    Ok(Series::counted(
        blocks
            .iter()
            .map(|block| project::relative(&ctx.root, &block.file)),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gates::testing::{Files, Rows};

    /// A tree with no long comment block measures nothing. A file is keyed by its path from the
    /// root, so the key travels between machines, and it counts once per block.
    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn every_file_with_a_long_comment_block_appears_under_its_own_key_once_per_block() {
        let three = "// a\n// b\n// c\n";
        let cases: [(Files<'_>, Rows<'_>); 4] = [
            (&[("src/a.rs", "// one\n// two\nfn f() {}\n")], &[]),
            (
                &[(
                    "src/a.rs",
                    "// a\n// b\n// c\nfn f() {}\n// d\n// e\n// f\n",
                )],
                &[("src/a.rs", 2)],
            ),
            (
                &[
                    ("src/a.rs", three),
                    ("src/b.rs", three),
                    ("src/clean.rs", "fn f() {}\n"),
                ],
                &[("src/a.rs", 1), ("src/b.rs", 1)],
            ),
            (&[("src/deep/a.rs", three)], &[("src/deep/a.rs", 1)]),
        ];
        for (files, want) in cases {
            let ctx = crate::testdir::Held::tree("gate-slop", files);
            assert_eq!(measure(&ctx).unwrap(), Series::of(want), "{files:?}");
        }
    }
}
