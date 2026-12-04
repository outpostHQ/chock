//! Tokens of ten languages, read without a parser, so code that does not compile has tokens too.

mod reader;

use reader::Reader;

/// What a token is. Two names, two numbers or two texts match in shape whatever they say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A word of the language.
    Word,
    /// What the code calls a variable, a function or a type.
    Name,
    /// Digits, such as `0x1F` or `2.5`.
    Number,
    /// A string, a character or a regular expression.
    Text,
    /// Any other character.
    Mark,
}

impl Kind {
    /// Whether the token says something of its own: code can agree in shape and not in this.
    pub(crate) fn says(self) -> bool {
        matches!(self, Self::Name | Self::Number | Self::Text)
    }
}

/// One token of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Token {
    pub(crate) kind: Kind,
    /// The hash of what it says.
    pub(crate) text: u64,
    /// The 1-based line it starts on.
    pub(crate) line: u32,
    /// Where it starts, in bytes.
    pub(crate) at: usize,
    /// Its length in bytes.
    pub(crate) size: usize,
}

/// A language whose tokens chock reads. C++ reads as C, and TypeScript as JavaScript.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Lang {
    C,
    CSharp,
    Dart,
    FSharp,
    Go,
    Js,
    Php,
    Python,
    Rust,
}

/// The language a file is in, from the ending of its name.
pub(crate) fn lang(path: &str) -> Option<Lang> {
    Some(match path.rsplit_once('.')?.1 {
        "c" | "h" | "cc" | "cpp" | "cxx" | "hh" | "hpp" => Lang::C,
        "cs" => Lang::CSharp,
        "dart" => Lang::Dart,
        "fs" | "fsi" | "fsx" => Lang::FSharp,
        "go" => Lang::Go,
        "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts" => Lang::Js,
        "php" => Lang::Php,
        "py" | "pyi" => Lang::Python,
        "rs" => Lang::Rust,
        _ => return None,
    })
}

/// The hash of some bytes: the same on every machine and in every build.
pub(crate) const fn hash(bytes: &[u8]) -> u64 {
    let (mut hash, mut rest) = (0xcbf2_9ce4_8422_2325, bytes);
    while let [first, more @ ..] = rest {
        hash = mixed(hash, u64::from_le_bytes([*first, 0, 0, 0, 0, 0, 0, 0]));
        rest = more;
    }
    hash
}

/// One more value in a hash.
pub(crate) const fn mixed(hash: u64, next: u64) -> u64 {
    (hash ^ next).wrapping_mul(0x0100_0000_01b3).rotate_left(23)
}

/// The words of the ten languages, in order. A word in one of them is a word in each: it reads the
/// same way in every file, which is all that a comparison needs.
const WORDS: &[&str] = &[
    "False",
    "None",
    "Self",
    "True",
    "abstract",
    "and",
    "as",
    "assert",
    "async",
    "await",
    "base",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "declare",
    "def",
    "default",
    "defer",
    "del",
    "do",
    "echo",
    "elif",
    "else",
    "elseif",
    "enum",
    "except",
    "export",
    "extends",
    "extern",
    "factory",
    "false",
    "final",
    "finally",
    "fn",
    "for",
    "foreach",
    "from",
    "fun",
    "func",
    "function",
    "go",
    "goto",
    "if",
    "impl",
    "implements",
    "import",
    "in",
    "inline",
    "instanceof",
    "interface",
    "internal",
    "is",
    "lambda",
    "late",
    "let",
    "loop",
    "match",
    "member",
    "mod",
    "module",
    "move",
    "mut",
    "mutable",
    "namespace",
    "new",
    "nil",
    "none",
    "not",
    "null",
    "open",
    "operator",
    "or",
    "out",
    "override",
    "package",
    "pass",
    "private",
    "protected",
    "pub",
    "public",
    "raise",
    "range",
    "readonly",
    "rec",
    "ref",
    "required",
    "return",
    "sealed",
    "select",
    "self",
    "sizeof",
    "static",
    "struct",
    "super",
    "switch",
    "then",
    "this",
    "throw",
    "throws",
    "trait",
    "true",
    "try",
    "type",
    "typedef",
    "typeof",
    "union",
    "unless",
    "unsafe",
    "use",
    "using",
    "val",
    "var",
    "virtual",
    "void",
    "when",
    "where",
    "while",
    "with",
    "yield",
];

/// The words in a program, with no comment, no import and no space between them.
pub(crate) fn tokens(source: &str, lang: Lang) -> Vec<Token> {
    let mut found: Vec<Token> = Reader::of(source, lang).collect();
    let mut kept = super::imports::kept(&found, lang).into_iter();
    found.retain(|_| kept.next().unwrap_or(true));
    found
}

/// Whether a token is the first one that starts on its line.
pub(crate) fn begins(tokens: &[Token], at: usize) -> bool {
    let line = |at: usize| tokens.get(at).map(|token| token.line);
    at.checked_sub(1)
        .is_none_or(|before| line(before) != line(at))
}

/// Whether a token is the last one that starts on its line.
pub(crate) fn ends(tokens: &[Token], at: usize) -> bool {
    let next = at.saturating_add(1);
    next >= tokens.len() || begins(tokens, next)
}

#[cfg(test)]
mod tests {
    use super::super::samples::{Dice, SEEDS};
    use super::*;

    const ALL: [Lang; 9] = [
        Lang::C,
        Lang::CSharp,
        Lang::Dart,
        Lang::FSharp,
        Lang::Go,
        Lang::Js,
        Lang::Php,
        Lang::Python,
        Lang::Rust,
    ];

    /// The tokens as text, each text between bars and each number after a `#`.
    fn read(lang: Lang, source: &str) -> String {
        let said = |token: &Token| {
            let text = source
                .get(token.at..)
                .and_then(|rest| rest.get(..token.size))
                .unwrap();
            match token.kind {
                Kind::Text => format!("|{text}|"),
                Kind::Number => format!("#{text}"),
                Kind::Word => text.to_uppercase(),
                Kind::Name | Kind::Mark => text.to_string(),
            }
        };
        let said: Vec<String> = tokens(source, lang).iter().map(said).collect();
        said.join(" ")
    }

    #[test]
    fn the_words_are_in_order_for_the_search() {
        assert!(WORDS.is_sorted());
        assert_eq!(read(Lang::Rust, "let fnord fn"), "LET fnord FN");
    }

    #[test]
    fn a_hash_is_the_same_on_every_machine() {
        assert_eq!(hash(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(hash(b"a"), mixed(hash(b""), 0x61));
        assert_eq!(hash(b"ab"), mixed(mixed(hash(b""), 0x61), 0x62));
        assert_eq!(mixed(1, 2), 0x8000_0002_8c80_0001);
        assert_ne!(hash(b"xy"), hash(b"yx"));
    }

    #[test]
    fn an_ending_names_the_language() {
        for (endings, named) in [
            ("c h cc cpp cxx hh hpp", Lang::C),
            ("cs", Lang::CSharp),
            ("dart", Lang::Dart),
            ("fs fsi fsx", Lang::FSharp),
            ("go", Lang::Go),
            ("js jsx mjs cjs ts tsx mts cts", Lang::Js),
            ("php", Lang::Php),
            ("py pyi", Lang::Python),
            ("rs", Lang::Rust),
        ] {
            for ending in endings.split(' ') {
                assert_eq!(lang(&format!("a/b.x.{ending}")), Some(named), "{ending}");
            }
        }
        for other in ["a/b.md", "a/rs", "rs", "a.rs/b", ""] {
            assert_eq!(lang(other), None, "{other}");
        }
    }

    #[test]
    fn only_names_numbers_and_texts_say_something_of_their_own() {
        for (kind, says) in [
            (Kind::Name, true),
            (Kind::Number, true),
            (Kind::Text, true),
            (Kind::Word, false),
            (Kind::Mark, false),
        ] {
            assert_eq!(kind.says(), says, "{kind:?}");
        }
    }

    #[test]
    fn a_token_has_its_line_its_place_and_its_size() {
        let found = tokens("a\n\n  bc \"x\ny\" d", Lang::Rust);
        let at = |token: &Token| (token.line, token.at, token.size);
        let places: Vec<_> = found.iter().map(at).collect();
        assert_eq!(places, [(1, 0, 1), (3, 5, 2), (3, 8, 5), (4, 14, 1)]);
        assert_eq!(found.get(1).map(|token| token.text), Some(hash(b"bc")));
    }

    #[test]
    fn a_comment_is_no_token() {
        for (lang, source) in [
            (Lang::Rust, "a // b \"\nc /* d /* e */ f */ g"),
            (Lang::Dart, "a // b\nc /* d /* e */ f */ g"),
            (Lang::FSharp, "a // b\nc (* d (* e *) f *) g"),
            (Lang::C, "a // b\nc /* d /* e */ g"),
            (Lang::CSharp, "a // b\nc /* d */ g"),
            (Lang::Go, "a // b\nc /* d */ g"),
            (Lang::Js, "a // b\nc /* d */ g"),
            (Lang::Python, "a # b\nc g # d"),
            (Lang::Php, "<? a // b\nc # d\n/* e */ g"),
        ] {
            assert_eq!(read(lang, source), "a c g", "{lang:?}");
        }
        assert_eq!(read(Lang::Rust, "a // b"), "a");
        assert_eq!(read(Lang::Rust, "a /* b"), "a");
        assert_eq!(read(Lang::Rust, "a /* b /* c */ d"), "a");
        assert_eq!(read(Lang::Rust, "a /**/ b"), "a b");
        assert_eq!(read(Lang::Python, "a // b"), "a / / b");
        assert_eq!(read(Lang::FSharp, "(*) a"), "( * ) a");
        assert_eq!(read(Lang::Php, "<? #[A] b"), "# [ A ] b");
        assert_eq!(read(Lang::C, "#a"), "# a");
    }

    #[test]
    fn a_text_is_one_token() {
        for (lang, source, found) in [
            (Lang::Rust, "\"a\" b", "|\"a\"| b"),
            (Lang::Rust, "\"a\\\"b\" c", "|\"a\\\"b\"| c"),
            (Lang::Rust, "\"a\nb\" c", "|\"a\nb\"| c"),
            (Lang::Rust, "\"a", "|\"a|"),
            (Lang::Rust, "br\"a\\\" b", "|br\"a\\\"| b"),
            (Lang::Rust, "r#\"a\"b\"# c", "|r#\"a\"b\"#| c"),
            (Lang::Rust, "r##\"a\"# b\"## c", "|r##\"a\"# b\"##| c"),
            (Lang::Rust, "r#\"a", "|r#\"a|"),
            (Lang::Rust, "r#type b", "r # TYPE b"),
            (Lang::Rust, "b\"a\" c\"b\" d", "|b\"a\"| |c\"b\"| d"),
            (
                Lang::Rust,
                "'a' '\\'' 'é' '\\\\' b",
                "|'a'| |'\\''| |'é'| |'\\\\'| b",
            ),
            (Lang::Rust, "b'a' c", "|b'a'| c"),
            (Lang::Rust, "&'a b", "& ' a b"),
            (Lang::FSharp, "'a' \"b\nc\" 'd e", "|'a'| |\"b\nc\"| ' d e"),
            (Lang::FSharp, "\"\"\"a\\\"\"\" b", "|\"\"\"a\\\"\"\"| b"),
            (Lang::FSharp, "@\"a\\\" b", "|@\"a\\\"| b"),
            (Lang::CSharp, "@\"a\"\"b\" c", "|@\"a\"\"b\"| c"),
            (Lang::CSharp, "$@\"a\\\" c", "|$@\"a\\\"| c"),
            (Lang::CSharp, "@\"\"\"\" c", "|@\"\"\"\"| c"),
            (Lang::FSharp, "@\"\"\"\" c", "|@\"\"\"\"| c"),
            (Lang::CSharp, "@\"a\n\"\"b\" c", "|@\"a\n\"\"b\"| c"),
            (Lang::CSharp, "$\"\"\"a\"\"\" c", "|$\"\"\"a\"\"\"| c"),
            (Lang::CSharp, "$\"a\\\"\" 'b' c", "|$\"a\\\"\"| |'b'| c"),
            (Lang::CSharp, "\"a\"\"b\" c", "|\"a\"| |\"b\"| c"),
            (Lang::CSharp, "\"\"\"a\\\"\"\" c", "|\"\"\"a\\\"\"\"| c"),
            (
                Lang::Dart,
                "'''a\n''' r'a\\' 'b' c",
                "|'''a\n'''| |r'a\\'| |'b'| c",
            ),
            (Lang::Dart, "r\"a\"\"b\" c", "|r\"a\"| |\"b\"| c"),
            (
                Lang::Python,
                "\"\"\"a\n\\\"\"\"\" b",
                "|\"\"\"a\n\\\"\"\"\"| b",
            ),
            (Lang::Python, "rb'a' F\"b\" Uc", "|rb'a'| |F\"b\"| Uc"),
            (Lang::Python, "'''a''' b", "|'''a'''| b"),
            (Lang::Go, "`a\\` 'b' \"c\" d", "|`a\\`| |'b'| |\"c\"| d"),
            (Lang::Js, "`a\\`\nb` 'c' d", "|`a\\`\nb`| |'c'| d"),
            (Lang::Php, "<? 'a\nb' \"c\" d", "|'a\nb'| |\"c\"| d"),
            (Lang::C, "\"a\n b", "|\"a| b"),
            (Lang::C, "L'a'", "L |'a'|"),
        ] {
            assert_eq!(read(lang, source), found, "{lang:?} {source}");
        }
    }

    #[test]
    fn a_slash_opens_a_pattern_only_where_a_value_can_start() {
        for (source, found) in [
            ("/a\\/b/ c", "|/a\\/b/| c"),
            ("x = /a/;", "x = |/a/| ;"),
            ("return /a/;", "RETURN |/a/| ;"),
            ("f(/a/)", "f ( |/a/| )"),
            ("a / b / c", "a / b / c"),
            ("(a) / b / c", "( a ) / b / c"),
            ("a[0] / b / c", "a [ #0 ] / b / c"),
            ("{} / b / c", "{ } / b / c"),
            ("1 / b / c", "#1 / b / c"),
            ("x = / b\n/ c", "x = / b / c"),
            ("x = /", "x = /"),
        ] {
            assert_eq!(read(Lang::Js, source), found, "{source}");
        }
        assert_eq!(read(Lang::C, "x = /a/"), "x = / a /");
    }

    #[test]
    fn a_number_is_one_token() {
        for (source, found) in [
            ("1", "#1"),
            ("0x1f_u8", "#0x1f_u8"),
            ("1.5e3 a", "#1.5e3 a"),
            ("1..2", "#1 . . #2"),
            ("1.max", "#1 . max"),
            ("1.", "#1 ."),
            ("1-2", "#1 - #2"),
            ("a1", "a1"),
        ] {
            assert_eq!(read(Lang::Rust, source), found, "{source}");
        }
    }

    #[test]
    fn a_name_holds_letters_digits_lines_and_every_letter_that_is_not_ascii() {
        assert_eq!(read(Lang::Rust, "a_1 _b é日本 c-d"), "a_1 _b é日本 c - d");
        assert_eq!(read(Lang::Php, "<? $a b"), "$a b");
        assert_eq!(read(Lang::Js, "$a $"), "$a $");
        assert_eq!(read(Lang::Rust, "$a"), "$ a");
        assert_eq!(read(Lang::CSharp, "@a"), "@ a");
    }

    #[test]
    fn a_page_is_code_only_between_its_marks() {
        let page = "<p class=\"a\">\n<?php a(); ?>\nb \"\n<? c ?>\n<b>";
        assert_eq!(read(Lang::Php, page), "php a ( ) ; c");
        assert_eq!(read(Lang::Php, "no code"), "");
        let lines: Vec<u32> = tokens(page, Lang::Php).iter().map(|t| t.line).collect();
        assert_eq!(lines, [2, 2, 2, 2, 2, 4]);
    }

    #[test]
    fn a_heredoc_ends_at_its_name() {
        for (source, found) in [
            ("<? <<<A\nb\nA; c", "|<<<A\nb\nA| ; c"),
            ("<? <<<'A'\nb\n  A; c", "|<<<'A'\nb\n  A| ; c"),
            ("<? <<< \"A\"\nAb\n\tA\nc", "|<<< \"A\"\nAb\n\tA| c"),
            ("<? <<<A\nb", "< < < A b"),
            ("<? <<<;\nb\n;", "< < < ; b ;"),
        ] {
            assert_eq!(read(Lang::Php, source), found, "{source}");
        }
    }

    /// Every text in every language: the tokens are in order, each is on its right line, and
    /// each is a slice of the text.
    #[test]
    fn any_text_has_tokens_in_order_on_their_lines() {
        const PARTS: [&str; 40] = [
            "a", "é", "日", "1", "0x", ".", "\"", "'", "`", "\\", "\n", "\r\n", " ", "\t", "/",
            "//", "/*", "*/", "(*", "*)", "#", "#[", "r#", "r\"", "@\"", "$", "<?", "?>", "<<<A",
            "\nA", "\"\"\"", "'''", "use", "import", "from", "(", ")", ";", "{", "\u{0}",
        ];
        for seed in 1..=SEEDS {
            let mut dice = Dice::new(seed);
            let parts = (0..60).map(|_| {
                PARTS
                    .get(dice.roll(PARTS.len()))
                    .copied()
                    .unwrap_or_default()
            });
            let source: String = parts.collect();
            for lang in ALL {
                let mut end = 0;
                for token in tokens(&source, lang) {
                    assert!(token.at >= end && token.size > 0, "{lang:?} {source:?}");
                    end = token.at + token.size;
                    let text = source.get(token.at..end).unwrap();
                    assert_eq!(token.text, hash(text.as_bytes()));
                    let line = source.get(..token.at).unwrap().matches('\n').count() + 1;
                    assert_eq!(token.line, u32::try_from(line).unwrap(), "{source:?}");
                }
            }
        }
    }
}
