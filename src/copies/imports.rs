//! Imports, a one-line Rust attribute that skips a test, and a derive list: two files or types that
//! need the same modules, skips or traits share them, and none of the three is a copy.

use std::mem::replace;

use super::lex::{Kind, Lang, Token, hash};

const SEMICOLON: u64 = hash(b";");
const OPEN: u64 = hash(b"(");
const CLOSE: u64 = hash(b")");
const EQUALS: u64 = hash(b"=");
const FROM: u64 = hash(b"from");
const BRACE: u64 = hash(b"{");
const USE: u64 = hash(b"use");
const PUBLIC: u64 = hash(b"pub");
const HASH: u64 = hash(b"#");
const IMPORT: u64 = hash(b"import");
const NAMESPACE: u64 = hash(b"namespace");
const BRACKET: u64 = hash(b"[");
const SHUT: u64 = hash(b"]");
const IGNORE: u64 = hash(b"ignore");

const CFG_ATTR: u64 = hash(b"cfg_attr");
const DERIVE: u64 = hash(b"derive");

/// Most tokens one import can hold; a word that opens more than that opened something else.
const LONGEST: usize = 400;

/// The words that open an import, in each language.
const OPENS: [(Lang, &[u64]); 9] = [
    (Lang::Rust, &[USE, hash(b"mod"), hash(b"extern")]),
    (Lang::Python, &[IMPORT, FROM]),
    (Lang::Go, &[IMPORT, hash(b"package")]),
    (Lang::Js, &[IMPORT, hash(b"export")]),
    (Lang::CSharp, &[hash(b"using"), NAMESPACE]),
    (
        Lang::Dart,
        &[IMPORT, hash(b"export"), hash(b"part"), hash(b"library")],
    ),
    (Lang::Php, &[USE, NAMESPACE, hash(b"require_once")]),
    (
        Lang::FSharp,
        &[hash(b"open"), hash(b"module"), NAMESPACE, hash(b"nowarn")],
    ),
    (Lang::C, &[hash(b"include")]),
];

/// For each token, whether it is outside every import. An import starts a line.
pub(super) fn kept(tokens: &[Token], lang: Lang) -> Vec<bool> {
    let mut kept = Vec::with_capacity(tokens.len());
    let lines = tokens.chunk_by(|x, y| x.line == y.line);
    let start = |at: &mut usize, line: &[Token]| Some(replace(at, at.saturating_add(line.len())));
    let imports = lines
        .scan(0, start)
        .filter_map(|at| Some((at, end(tokens, at, lang)?)));
    for (at, stop) in imports {
        if kept.len() <= at {
            kept.resize(at, true);
            kept.resize(stop, false);
        }
    }
    kept.resize(tokens.len(), true);
    kept
}

/// The traits each Rust `#[derive(…)]` names, made words of the language: two places still agree in
/// them, and they weigh nothing.
pub(super) fn derived(tokens: &mut [Token], lang: Lang) {
    let head = [HASH, BRACKET, DERIVE, OPEN];
    let opens = |four: &[Token]| four.iter().map(|token| token.text).eq(head);
    let starts = tokens
        .windows(head.len())
        .enumerate()
        .filter(|(_, four)| opens(four));
    let starts: Vec<usize> = starts.map(|(at, _)| at).collect();
    for at in starts.into_iter().filter(|_| lang == Lang::Rust) {
        let list = tokens.iter_mut().skip(at.saturating_add(2)).take(LONGEST);
        let names = list.take_while(|token| token.text != CLOSE);
        names
            .filter(|token| token.kind.says())
            .for_each(|token| token.kind = Kind::Word);
    }
}

/// Where the import that starts at `at` ends, if one does.
fn end(tokens: &[Token], at: usize, lang: Lang) -> Option<usize> {
    if lang == Lang::Rust
        && let Some(stop) = skips(tokens.get(at..)?)
    {
        return Some(at.saturating_add(stop));
    }
    let first = tokens.get(at)?.text;
    let leads = first == PUBLIC || (matches!(lang, Lang::C | Lang::FSharp) && first == HASH);
    let head = at.saturating_add(usize::from(leads));
    let word = tokens.get(head)?;
    let opens = |(of, words): &(Lang, &[u64])| *of == lang && words.contains(&word.text);
    (OPENS.iter().any(opens) && (lang != Lang::C || leads)).then_some(())?;
    let after = head.saturating_add(1);
    let size = size(tokens.get(after..).unwrap_or_default(), word, lang)?;
    Some(after.saturating_add(size))
}

/// How many tokens an attribute at the start of `rest` has, if it skips a test on one line: `#[ignore]`
/// or `#[cfg_attr(miri, ignore = "why")]`. A longer condition is code that can repeat.
fn skips(rest: &[Token]) -> Option<usize> {
    (rest.first()?.text == HASH && rest.get(1)?.text == BRACKET).then_some(())?;
    let mut depth = 0_usize;
    let closes = |token: &Token| {
        depth = depth.saturating_add(usize::from(token.text == BRACKET));
        depth = depth.saturating_sub(usize::from(token.text == SHUT));
        token.text == SHUT && depth == 0
    };
    let shut = rest.iter().take(LONGEST).position(closes)?;
    let inside = rest.get(2..shut)?;
    let path = inside
        .iter()
        .take_while(|token| [OPEN, EQUALS].iter().all(|stop| token.text != *stop));
    let last = path.last()?.text;
    let ignores = last == CFG_ATTR && inside.iter().any(|token| token.text == IGNORE);
    let one_line = rest.get(shut)?.line == rest.first()?.line;
    ((last == IGNORE || ignores) && one_line).then_some(shut.saturating_add(1))
}

/// How many tokens after its first word an import has.
fn size(rest: &[Token], word: &Token, lang: Lang) -> Option<usize> {
    match lang {
        Lang::Rust | Lang::Php | Lang::CSharp | Lang::Dart => statement(rest, word.text),
        Lang::Go | Lang::Python => Some(bracketed(rest, word.line)),
        Lang::Js => quoted(rest),
        Lang::C => Some(lined(rest, word.line)),
        Lang::FSharp => opened(rest, word.line),
    }
}

/// Up to and with the semicolon; none where a call, a value or a body comes first. A `use` has a
/// list in braces, and no body.
fn statement(rest: &[Token], word: u64) -> Option<usize> {
    let stops = |token: &Token| {
        [SEMICOLON, OPEN, EQUALS].contains(&token.text) || (token.text == BRACE && word != USE)
    };
    let at = rest.iter().take(LONGEST).position(stops)?;
    (rest.get(at)?.text == SEMICOLON).then_some(at.saturating_add(1))
}

/// To the end of the line, or of the brackets that the line opens.
fn bracketed(rest: &[Token], line: u32) -> usize {
    let (mut depth, mut last) = (0_usize, line);
    let ends = |token: &Token| {
        let ends = replace(&mut last, token.line) != token.line && depth == 0;
        let deeper = depth.saturating_add(usize::from(token.text == OPEN));
        depth = deeper.saturating_sub(usize::from(token.text == CLOSE));
        ends
    };
    rest.iter().position(ends).unwrap_or(rest.len())
}

/// Up to and with the module's name; none where the statement declares something.
fn quoted(rest: &[Token]) -> Option<usize> {
    let ends = [SEMICOLON, OPEN, EQUALS];
    let stops = |token: &Token| token.kind == Kind::Text || ends.contains(&token.text);
    let at = rest.iter().take(LONGEST).position(stops)?;
    let from = at.checked_sub(1).and_then(|before| rest.get(before));
    let named = rest.get(at)?.kind == Kind::Text && from.is_none_or(|token| token.text == FROM);
    let next = at.saturating_add(1);
    let closed = rest.get(next).is_some_and(|token| token.text == SEMICOLON);
    named.then_some(next.saturating_add(usize::from(closed)))
}

/// To the end of the line; none where the line declares a module with `=`.
fn opened(rest: &[Token], line: u32) -> Option<usize> {
    let size = lined(rest, line);
    let declares = rest.iter().take(size).any(|token| token.text == EQUALS);
    (!declares).then_some(size)
}

/// To the end of the line.
fn lined(rest: &[Token], line: u32) -> usize {
    let same = rest.iter().take_while(|token| token.line == line);
    same.count()
}

#[cfg(test)]
mod tests {
    use super::super::lex::tokens;
    use super::*;

    /// What stays of some code, as text.
    fn rest(lang: Lang, source: &str) -> String {
        let said = |token: &Token| source.get(token.at..).unwrap().get(..token.size).unwrap();
        let kept = tokens(source, lang);
        kept.iter().map(said).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn an_import_is_no_code() {
        for (lang, source) in [
            (Lang::Rust, "use a::{b, c as d};\nx"),
            (Lang::Rust, "pub use a::b;\npub mod c;\nx"),
            (Lang::Rust, "mod d;\nextern crate e;\nx"),
            (Lang::Python, "import a, b\nfrom c import (\n  d,\n  e)\nx"),
            (Lang::Python, "from a import b\nx"),
            (Lang::Go, "package a\nimport \"b\"\nx"),
            (Lang::Go, "import (\n  c \"d\"\n  \"e\"\n)\nx"),
            (Lang::Js, "import {a, b} from 'c';\nimport 'd'\nx"),
            (Lang::Js, "import * as e from 'f'\nx"),
            (Lang::Js, "export {a} from 'b';\nexport * from 'c';\nx"),
            (Lang::CSharp, "using A.B;\nnamespace C.D;\nx"),
            (Lang::Dart, "import 'a';\nexport 'b';\nx"),
            (Lang::Dart, "part 'c';\nlibrary d;\nx"),
            (Lang::Php, "<?\nnamespace A;\nuse A\\{B, C};\nx"),
            (Lang::Php, "<?\nrequire_once 'd';\nx"),
            (Lang::FSharp, "module A\nnamespace B\nopen C.D\nx"),
            (Lang::FSharp, "open C\n#nowarn \"10001\"\nx"),
            (Lang::C, "#include <a.h>\n#include \"b.h\"\nx"),
            (Lang::Rust, "#[cfg_attr(miri, ignore = \"a [b]\")]\nx"),
            (Lang::Rust, "#[ignore]\n#[ignore = \"slow\"]\nx"),
        ] {
            assert_eq!(rest(lang, source), "x", "{lang:?} {source}");
        }
        let around = rest(Lang::Rust, "x\nuse a;\ny\nuse b;\nz");
        assert_eq!(around, "x y z", "the code around imports stays");
        let after = rest(
            Lang::Rust,
            "#[derive(A)] struct B;\n#[test]\n#[ignore]\nfn c() {}",
        );
        assert_eq!(
            after, "# [ derive ( A ) ] struct B ; # [ test ] fn c ( ) { }",
            "an attribute that says how to build or what runs stays"
        );
        let long = rest(Lang::Rust, "#[cfg_attr(\n    any(a, b),\n    ignore\n)]\nx");
        assert_eq!(
            long, "# [ cfg_attr ( any ( a , b ) , ignore ) ] x",
            "a skip over lines is a condition that can repeat"
        );
    }

    #[test]
    fn the_tokens_of_an_import_in_one_language_are_code_in_another() {
        let read = tokens("x\nuse a;\ny", Lang::Python);
        assert_eq!(kept(&read, Lang::Rust), [true, false, false, false, true]);
        assert_eq!(kept(&read, Lang::Python), [true; 5]);
    }

    #[test]
    fn what_only_starts_like_an_import_is_code() {
        for (lang, source) in [
            (Lang::Rust, "mod a { b ( ) ; }"),
            (Lang::Rust, "extern \"C\" { b ( ) ; }"),
            (Lang::Rust, "x ; use a ;"),
            (Lang::Rust, "pub fn a ( ) ;"),
            (Lang::Rust, "use a"),
            (Lang::Rust, "# [ cfg ( test ) ]"),
            (Lang::Rust, "# [ cfg_attr ( test , derive ( A ) ) ]"),
            (Lang::Rust, "# [ test_case ( 1 ) ]"),
            (Lang::Rust, "# [ test ]"),
            (Lang::Rust, "x # [ test ]"),
            (Lang::Js, "import ( 'a' )"),
            (Lang::Js, "export const a = 'b' ;"),
            (Lang::Js, "export function a ( ) { }"),
            (Lang::Js, "export default 'a' ;"),
            (Lang::Js, "export a ; 'b'"),
            (Lang::CSharp, "using ( a ) ;"),
            (Lang::CSharp, "using var a = b ;"),
            (Lang::CSharp, "namespace A { b ; }"),
            (Lang::FSharp, "module A = b"),
            (Lang::C, "# define a 1"),
            (Lang::C, "include a"),
            (Lang::C, "a include b"),
            (Lang::Dart, "import ( a ) ;"),
            (Lang::Python, "imports a"),
            (Lang::Go, "func a ( )"),
        ] {
            assert_eq!(rest(lang, source), source, "{lang:?}");
        }
    }

    #[test]
    fn an_import_ends_where_its_statement_does() {
        for (lang, source, found) in [
            (Lang::Python, "import a\nb(\nc)", "b ( c )"),
            (Lang::Python, "from a import (b,\n (c),\n d)\ne", "e"),
            (Lang::Python, "import a\n)\nb", ") b"),
            (Lang::Python, "import a)\nb", "b"),
            (Lang::Go, "import a\nb", "b"),
            (Lang::Js, "import a from 'b'\nc;", "c ;"),
            (Lang::Js, "import 'b' ; c", "c"),
            (Lang::C, "#include <a>\nb\nc", "b c"),
            (Lang::FSharp, "open A\nb = c", "b = c"),
            (Lang::Rust, "use a; b", "b"),
            (Lang::Rust, "use a;\nuse b;", ""),
            (Lang::Python, "import a", ""),
            (Lang::Rust, "pub", "pub"),
        ] {
            assert_eq!(rest(lang, source), found, "{lang:?} {source}");
        }
    }

    /// A word that opens hundreds of tokens opened something else than an import.
    #[test]
    fn an_import_has_a_largest_size() {
        let names = |count: usize| vec!["a"; count].join(" ");
        let long = |count: usize| format!("use {};", names(count));
        assert_eq!(rest(Lang::Rust, &long(LONGEST - 1)), "");
        let whole = long(LONGEST).replace(';', " ;");
        assert_eq!(rest(Lang::Rust, &long(LONGEST)), whole);
        let long = |count: usize| format!("import {} 'b'", names(count));
        assert_ne!(rest(Lang::Js, &long(LONGEST)), "");
        let from = |count: usize| format!("import {} from 'b'", names(count));
        assert_eq!(rest(Lang::Js, &from(LONGEST - 2)), "");
        assert_ne!(rest(Lang::Js, &from(LONGEST - 1)), "");
    }
}
