//! The steps a Lean proof skips: `sorry`, `admit`, `native_decide` and `axiom`, in code only.

/// The words that let a proof stand without the kernel checking a step.
const WORDS: [&str; 4] = ["sorry", "admit", "native_decide", "axiom"];

/// The bytes of `'\u{10FFFF}'`, the longest character Lean writes.
const LONGEST_CHARACTER: usize = 12;

/// Each of `WORDS` in Lean code, with its line: not in a comment, a string, a character, a `«»`
/// name or a quoted name such as `` `sorry ``, and only as a whole name, so `sorry_free` is none.
pub(super) fn counted(text: &str) -> Vec<(&'static str, usize)> {
    let mut found = Vec::new();
    let mut line = 1;
    // Block comments nest, and inside one only `/-` and `-/` mean anything.
    let mut depth = 0_usize;
    let mut rest = text;
    while let Some(next) = rest.chars().next() {
        let len = match next {
            '/' if rest.starts_with("/-") => {
                depth = depth.saturating_add(1);
                2
            }
            '-' if depth > 0 && rest.starts_with("-/") => {
                depth = depth.saturating_sub(1);
                2
            }
            _ if depth > 0 => next.len_utf8(),
            '-' if rest.starts_with("--") => before(rest, |c| c == '\n'),
            '"' => closed(rest).unwrap_or(rest.len()),
            '\'' => closed(rest)
                .filter(|len| *len <= LONGEST_CHARACTER)
                .unwrap_or(1),
            '«' => before(rest, |c| c == '»').saturating_add('»'.len_utf8()),
            '`' => before(rest, |c| c != '`' && !is_word(c)),
            _ if is_word(next) => before(rest, |c| !is_word(c)),
            _ => next.len_utf8(),
        };
        // Only a bare name can equal a word; each other token keeps its quote or its comment mark.
        let (token, after) = rest.split_at_checked(len).unwrap_or((rest, ""));
        if let Some(word) = WORDS.iter().find(|it| **it == token) {
            found.push((*word, line));
        }
        line = usize::saturating_add(line, token.matches('\n').count());
        rest = after;
    }
    found
}

/// A name's characters: Lean's own, and `.` between the parts of a dotted name.
fn is_word(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '\'' | '!' | '?' | '.')
}

/// The bytes of `text` before the first character that `ends` it, or all of them.
fn before(text: &str, ends: impl Fn(char) -> bool) -> usize {
    text.find(ends).unwrap_or(text.len())
}

/// The bytes from the quote `text` starts with through the one that closes it, where `\` escapes
/// the next character; `None` when none closes it.
fn closed(text: &str) -> Option<usize> {
    let quote = text.chars().next()?;
    let mut chars = text.char_indices().skip(1);
    while let Some((at, c)) = chars.next() {
        if c == '\\' {
            chars.next();
        } else if c == quote {
            return Some(at.saturating_add(c.len_utf8()));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<(&'static str, u64)> {
        let mut found = std::collections::BTreeMap::new();
        for (word, _) in counted(text) {
            let count: &mut u64 = found.entry(word).or_default();
            *count = count.saturating_add(1);
        }
        found.into_iter().collect()
    }

    #[test]
    fn each_word_in_code_is_counted_by_name() {
        let text = "axiom choice : False\ntheorem a : P := by\n  · sorry\n  · admit\n\
                    theorem b : 4 - 2 = 2 := by native_decide\n\
                    def c := («ab» sorry, \"(\", sorry, '\"', sorry, `sorry, sorry)\n";
        assert_eq!(
            words(text),
            [
                ("admit", 1),
                ("axiom", 1),
                ("native_decide", 1),
                ("sorry", 5)
            ]
        );
    }

    #[test]
    fn a_word_inside_a_comment_a_string_or_a_quoted_name_is_not_counted() {
        let text = "-- sorry\n/- an axiom /- nested sorry -/ still a comment: admit -/\n\
                    /-- a doc comment: sorry -/\n/-! module doc: axiom -/\n\
                    def s := \"sorry \\\" admit\"\ndef q := '\"'\ndef e := '\\''\n\
                    def «sorry» := 1\ndef n := `sorry\ndef m := ``admit\n";
        assert_eq!(words(text), []);
    }

    #[test]
    fn only_a_whole_name_counts() {
        let text = "theorem sorry_free : True := trivial\n#print axioms sorry_free\n\
                    def admits := Foo.sorry\ndef h' := sorry'\nexample : P := by exact?\n";
        assert_eq!(words(text), []);
    }

    #[test]
    fn a_text_cut_short_ends_the_count_and_a_lone_quote_reads_on() {
        for text in ["/- open", "\"open", "«open", "--", "-/-"] {
            assert_eq!(words(&format!("{text} sorry")), [], "{text}");
        }
        for text in ["'", "'\\", "'a", "`", "'\\u{1F600}", "-/"] {
            assert_eq!(words(&format!("{text} sorry")), [("sorry", 1)], "{text}");
        }
        let text = "/- a ⟨comment⟩ → ∀ x -/ sorry '\\u{10FFFF}' admit 'a'";
        assert_eq!(words(text), [("admit", 1), ("sorry", 1)]);
    }

    #[test]
    fn each_word_comes_with_its_line_past_comments_and_strings_that_span_lines() {
        let text = "/- a\nb -/ sorry\ndef s := \"x\ny\"\n-- admit\naxiom c : False\n";
        assert_eq!(counted(text), [("sorry", 2), ("axiom", 6)]);
    }
}
