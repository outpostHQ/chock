//! Characters no reader sees that change what a file tells a compiler, a shell or an AI agent: tag
//! characters (hidden prompts), mixed variation selectors (`GlassWorm`, 2026-03), bidi controls.

use crate::run::report::Finding;

/// The rule a hidden character breaks, as the finding's item.
pub(super) const RULE: &str = "hidden_unicode";

/// The waving black flag: the one character a run of tag characters may follow, as in the flag of
/// Scotland.
const FLAG: char = '\u{1F3F4}';

/// The first hidden character of each line, as a finding at that line.
pub(super) fn found(path: &str, text: &str) -> Vec<Finding> {
    super::each_line(path, text, RULE, |line| {
        let (column, what) = first(line)?;
        Some(format!(
            "holds {what} at column {column}, which no reader sees: delete it, or write it as \
             an escape"
        ))
    })
}

/// The 1-based column, in characters, and the kind of the first hidden character in a line.
fn first(line: &str) -> Option<(usize, &'static str)> {
    let mut previous: Option<char> = None;
    // Whether the run of tag characters going on began right after `FLAG`.
    let mut flagged = false;
    for (column, character) in (1..).zip(line.chars()) {
        // A tag character: an emoji flag sequence uses one after `FLAG`, and nothing else should.
        let what = if ('\u{E0000}'..='\u{E007F}').contains(&character) {
            flagged |= previous == Some(FLAG);
            (!flagged).then_some("a Unicode tag character")
        } else {
            flagged = false;
            // The same selector twice, as an emoji typed with its `U+FE0F` twice, carries no bytes.
            if is_selector(character)
                && previous.is_some_and(|before| is_selector(before) && before != character)
            {
                Some("two different variation selectors in a row")
            } else {
                // The embeddings, overrides and isolates of Trojan Source (CVE-2021-42574). The
                // marks U+200E and U+200F, which right-to-left text needs, are not among them.
                let bidi = matches!(character, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}');
                bidi.then_some("a bidirectional control")
            }
        };
        if let Some(what) = what {
            return Some((column, what));
        }
        previous = Some(character);
    }
    None
}

/// One variation selector picks one glyph; text never needs two different ones in a row.
fn is_selector(c: char) -> bool {
    ('\u{FE00}'..='\u{FE0F}').contains(&c) || ('\u{E0100}'..='\u{E01EF}').contains(&c)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each case names each finding as its line and what it names, up to the column. Emoji flags,
    /// one selector or the same twice, a joiner and right-to-left marks pass.
    #[test]
    fn each_hidden_character_is_named_at_its_line_and_visible_marks_pass() {
        let scotland = "\u{1F3F4}\u{E0067}\u{E0062}\u{E0073}\u{E0063}\u{E0074}\u{E007F}";
        let marks = format!(
            "{scotland} heart \u{2764}\u{FE0F} tool \u{1F6E0}\u{FE0F}\u{FE0F} family \
             \u{1F468}\u{200D}\u{1F469} \u{5D0}\u{200F}\n"
        );
        let cases = [
            (
                "a tag, a stacked selector and two bidi controls",
                "fine\nsee\u{E0041}\u{E0042} here\nx\u{FE0E}\u{FE0F}\nif a\u{202E} {\n/*\u{2067} } */\n",
                "2: holds a Unicode tag character at column 4\n\
                 3: holds two different variation selectors in a row at column 3\n\
                 4: holds a bidirectional control at column 5\n\
                 5: holds a bidirectional control at column 3",
            ),
            ("visible marks", marks.as_str(), ""),
            (
                "a tag run that starts a line",
                "\u{E0049}\u{E0047}\n",
                "1: holds a Unicode tag character at column 1",
            ),
            (
                "a tag run after a character other than the flag",
                "a\u{1F3F4} b\u{E0067}\n",
                "1: holds a Unicode tag character at column 5",
            ),
        ];
        for (case, text, named) in cases {
            let said = crate::gates::testing::lines_said(&found("README.md", text), ", which");
            assert_eq!(said.join("\n"), named, "{case}");
        }
    }
}
