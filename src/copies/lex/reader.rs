//! The reader that cuts a program into tokens, one at a time, with no parser.

use super::{Kind, Lang, Token, WORDS, hash};

/// Where it is in a program, and what it read last.
pub(super) struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
    line: u32,
    lang: Lang,
    /// The kind and first byte of the token before, which tell a regular expression from a division.
    last: Option<(Kind, u8)>,
}

impl<'a> Reader<'a> {
    /// A reader at the start of the code of a program: after the page text of a PHP file.
    pub(super) fn of(source: &'a str, lang: Lang) -> Self {
        let mut reader = Self::at_start(source.as_bytes(), lang);
        if lang == Lang::Php {
            reader.pass(reader.code_start());
        }
        reader
    }

    fn at_start(bytes: &'a [u8], lang: Lang) -> Self {
        Self {
            bytes,
            at: 0,
            line: 1,
            lang,
            last: None,
        }
    }
}

impl Iterator for Reader<'_> {
    type Item = Token;

    fn next(&mut self) -> Option<Token> {
        loop {
            let first = *self.rest().first()?;
            match self.skipped(first) {
                Some(end) => self.pass(end),
                None => return Some(self.taken(first)),
            }
        }
    }
}

impl Reader<'_> {
    fn rest(&self) -> &[u8] {
        self.bytes.get(self.at..).unwrap_or_default()
    }

    /// Moves to `end`, and counts the lines on the way.
    fn pass(&mut self, end: usize) {
        let end = end.min(self.bytes.len()).max(self.at);
        let passed = self.bytes.get(self.at..end).unwrap_or_default();
        let lines = passed.iter().filter(|byte| **byte == b'\n');
        let lines = u32::try_from(lines.count()).unwrap_or(u32::MAX);
        self.line = self.line.saturating_add(lines);
        self.at = end;
    }

    /// Where the space, comment or page text at this place ends, if one starts here.
    fn skipped(&self, first: u8) -> Option<usize> {
        if first.is_ascii_whitespace() {
            return Some(self.at.saturating_add(1));
        }
        if self.lang == Lang::Php && self.rest().starts_with(b"?>") {
            return Some(self.code_start());
        }
        self.comment_end()
    }

    /// Where the code after the page text at this place starts, in a PHP file.
    fn code_start(&self) -> usize {
        let open = find(self.bytes, self.at, b"<?");
        open.map_or(self.bytes.len(), |open| open.saturating_add(2))
    }

    /// The token at this place, which starts with `first`.
    fn taken(&mut self, first: u8) -> Token {
        let (kind, end) = self.read(first);
        let end = end.min(self.bytes.len()).max(self.at.saturating_add(1));
        let said = self.bytes.get(self.at..end).unwrap_or_default();
        let (text, size) = (hash(said), said.len());
        let token = Token {
            kind,
            text,
            line: self.line,
            at: self.at,
            size,
        };
        self.last = Some((kind, first));
        self.pass(end);
        token
    }

    /// The kind of the token at this place, and where it ends.
    fn read(&self, first: u8) -> (Kind, usize) {
        let dollar = first == b'$' && matches!(self.lang, Lang::Php | Lang::Js);
        match self.text_end() {
            Some(end) => (Kind::Text, end),
            None if first.is_ascii_digit() => (Kind::Number, self.number_end()),
            None if names(first) || dollar => self.name(),
            None => (Kind::Mark, self.at.saturating_add(1)),
        }
    }

    /// The word or the name at this place, and where it ends.
    fn name(&self) -> (Kind, usize) {
        let next = self.at.saturating_add(1);
        let more = self.bytes.get(next..).unwrap_or_default().iter();
        let end = next.saturating_add(more.take_while(|byte| named(**byte)).count());
        let said = self
            .bytes
            .get(self.at..end)
            .and_then(|said| std::str::from_utf8(said).ok());
        let word = said.is_some_and(|said| WORDS.binary_search(&said).is_ok());
        (if word { Kind::Word } else { Kind::Name }, end)
    }

    /// Where the number at this place ends: digits, letters, `_`, and a `.` with a digit after it.
    fn number_end(&self) -> usize {
        let rest = self.rest();
        let part = |at: usize, byte: u8| {
            let digit = rest
                .get(at.saturating_add(1))
                .is_some_and(u8::is_ascii_digit);
            byte.is_ascii_alphanumeric() || byte == b'_' || (byte == b'.' && digit)
        };
        let size = rest
            .iter()
            .enumerate()
            .take_while(|(at, byte)| part(*at, **byte));
        self.at.saturating_add(size.count())
    }

    /// Where the comment at this place ends, if one starts here.
    fn comment_end(&self) -> Option<usize> {
        if self.line_comment() {
            return Some(find(self.bytes, self.at, b"\n").unwrap_or(self.bytes.len()));
        }
        let (open, close) = block_marks(self.lang, self.rest())?;
        self.rest()
            .starts_with(open)
            .then(|| self.block_end(open, close))
    }

    /// Whether a comment to the end of the line starts at this place.
    fn line_comment(&self) -> bool {
        let (rest, lang) = (self.rest(), self.lang);
        let hash = rest.starts_with(b"#") && !(lang == Lang::Php && rest.starts_with(b"#["));
        let slashes = rest.starts_with(b"//") && lang != Lang::Python;
        (matches!(lang, Lang::Python | Lang::Php) && hash) || slashes
    }

    /// Where the block comment at this place ends: Rust, F# and Dart put one in another.
    fn block_end(&self, open: &'static [u8], close: &[u8]) -> usize {
        let nests = matches!(self.lang, Lang::Rust | Lang::FSharp | Lang::Dart);
        let (mut end, mut depth) = (self.at.saturating_add(open.len()), 1_usize);
        while depth > 0 && end < self.bytes.len() {
            let rest = self.bytes.get(end..).unwrap_or_default();
            let (size, change) = mark(rest, close, nests.then_some(open));
            depth = depth.saturating_add_signed(change);
            end = end.saturating_add(size);
        }
        end
    }

    /// Where the text at this place ends, if one starts here.
    fn text_end(&self) -> Option<usize> {
        let (lead, rest) = (self.lead(), self.rest());
        let opened = self.at.saturating_add(lead);
        let char_opens = rest.get(lead) == Some(&b'\'');
        let lang = self.lang;
        if lang == Lang::Rust && self.is_raw() {
            raw_end(self.bytes, opened)
        } else if matches!(lang, Lang::Rust | Lang::FSharp) && char_opens {
            char_end(self.bytes, opened)
        } else if lang == Lang::Php && rest.starts_with(b"<<<") {
            here_end(self.bytes, self.at)
        } else if lang == Lang::Js && rest.starts_with(b"/") {
            self.pattern_end()
        } else {
            self.quoted_end(opened)
        }
    }

    /// How many letters at this place can stand before the quote of a text.
    fn lead(&self) -> usize {
        let letters = prefix(self.lang);
        let lead = self
            .rest()
            .iter()
            .take(3)
            .take_while(|byte| letters.contains(byte));
        lead.count()
    }

    /// Whether the letters before a quote at this place make its text raw.
    fn is_raw(&self) -> bool {
        let letters = self.rest().get(..self.lead()).unwrap_or_default();
        match self.lang {
            Lang::Rust | Lang::Dart => letters.contains(&b'r'),
            Lang::CSharp | Lang::FSharp => letters.contains(&b'@'),
            Lang::C | Lang::Go | Lang::Js | Lang::Php | Lang::Python => false,
        }
    }

    /// Where a text in quotes ends whose quote is at `opened`; none where no quote is there.
    fn quoted_end(&self, opened: usize) -> Option<usize> {
        let rest = self.bytes.get(opened..).unwrap_or_default();
        let quote = *self.opening(rest)?;
        let quote = if self.is_raw() {
            quote.raw(self.lang)
        } else {
            quote
        };
        Some(quote.end(self.bytes, opened.saturating_add(quote.mark.len())))
    }

    /// The quote that opens a text at the start of `rest`. In C# and F#, a text with `@` before its
    /// quote is verbatim: one quote opens it even where three follow, so `@""""` holds one quote.
    fn opening(&self, rest: &[u8]) -> Option<&'static Quote> {
        let verbatim = self.is_raw() && matches!(self.lang, Lang::CSharp | Lang::FSharp);
        let mut marks = quotes(self.lang).iter();
        marks.find(|quote| rest.starts_with(quote.mark) && (!verbatim || quote.mark == b"\""))
    }

    /// Where a regular expression ends: a slash opens one only where a value can start.
    fn pattern_end(&self) -> Option<usize> {
        let end = SLASH.end(self.bytes, self.at.saturating_add(1));
        let last = end.checked_sub(1).and_then(|last| self.bytes.get(last));
        let closed = end > self.at.saturating_add(2) && last == Some(&b'/');
        (self.value_can_start() && closed).then_some(end)
    }

    /// Whether a value can start at this place, from the token before it.
    fn value_can_start(&self) -> bool {
        match self.last {
            None | Some((Kind::Word, _)) => true,
            Some((Kind::Mark, mark)) => !matches!(mark, b')' | b']' | b'}'),
            Some(_) => false,
        }
    }
}

/// What opens and closes a block comment in a language, where `rest` starts; none where no block
/// comment can start.
fn block_marks(lang: Lang, rest: &[u8]) -> Option<(&'static [u8], &'static [u8])> {
    match lang {
        Lang::Python => None,
        Lang::FSharp if rest.starts_with(b"(*)") => None,
        Lang::FSharp => Some((b"(*", b"*)")),
        Lang::C | Lang::CSharp | Lang::Dart | Lang::Go | Lang::Js | Lang::Php | Lang::Rust => {
            Some((b"/*", b"*/"))
        }
    }
}

/// The mark at the start of `rest` in a block comment: its size, and how it changes the depth.
fn mark(rest: &[u8], close: &[u8], open: Option<&[u8]>) -> (usize, isize) {
    if rest.starts_with(close) {
        (close.len(), -1)
    } else if let Some(open) = open.filter(|open| rest.starts_with(open)) {
        (open.len(), 1)
    } else {
        (1, 0)
    }
}

/// How a language writes a text.
#[derive(Clone, Copy)]
struct Quote {
    /// What opens it, and what closes it.
    mark: &'static [u8],
    /// Whether a backslash takes the byte after it along.
    escapes: bool,
    /// Whether it can run over the end of a line.
    lines: bool,
    /// Whether two quotes in a row inside it stand for one.
    doubled: bool,
}

impl Quote {
    /// The quote after letters that make its text raw: no escapes; in C# and F#, two quotes for one,
    /// over as many lines as it takes.
    fn raw(self, lang: Lang) -> Self {
        let doubled = self.mark == b"\"" && lang != Lang::Dart;
        Self {
            escapes: false,
            doubled,
            lines: self.lines || doubled,
            ..self
        }
    }

    /// Where the text whose inside starts at `at` ends.
    fn end(&self, bytes: &[u8], at: usize) -> usize {
        let mut end = self.closed(bytes, at);
        while self.doubled && bytes.get(end) == Some(&b'"') {
            end = self.closed(bytes, end.saturating_add(1));
        }
        end
    }

    /// Where the first close at or after `at` ends; where the line ends, for a quote of one line.
    fn closed(&self, bytes: &[u8], mut at: usize) -> usize {
        while let Some(rest) = bytes.get(at..).filter(|rest| !rest.is_empty()) {
            let size = match rest {
                _ if rest.starts_with(self.mark) => return at.saturating_add(self.mark.len()),
                [b'\n', ..] if !self.lines => return at,
                [b'\\', ..] if self.escapes => 2,
                _ => 1,
            };
            at = at.saturating_add(size);
        }
        bytes.len()
    }
}

/// A quote that no letters before it change.
const fn plain(mark: &'static [u8], escapes: Escapes, lines: Lines) -> Quote {
    let escapes = matches!(escapes, Escapes::Yes);
    let lines = matches!(lines, Lines::Many);
    Quote {
        mark,
        escapes,
        lines,
        doubled: false,
    }
}

/// Whether a backslash in a text takes the byte after it along.
#[derive(Clone, Copy)]
enum Escapes {
    Yes,
    No,
}

/// How many lines a text can have.
#[derive(Clone, Copy)]
enum Lines {
    One,
    Many,
}

const SLASH: Quote = plain(b"/", Escapes::Yes, Lines::One);
const TICK: Quote = plain(b"`", Escapes::Yes, Lines::Many);
const TICK_PLAIN: Quote = plain(b"`", Escapes::No, Lines::Many);
const TRIPLE_PLAIN: Quote = plain(b"\"\"\"", Escapes::No, Lines::Many);
const TRIPLE: Quote = plain(b"\"\"\"", Escapes::Yes, Lines::Many);
const TRIPLE_SINGLE: Quote = plain(b"'''", Escapes::Yes, Lines::Many);
const LINE: Quote = plain(b"\"", Escapes::Yes, Lines::One);
const LINE_SINGLE: Quote = plain(b"'", Escapes::Yes, Lines::One);
const LONG: Quote = plain(b"\"", Escapes::Yes, Lines::Many);
const LONG_SINGLE: Quote = plain(b"'", Escapes::Yes, Lines::Many);

/// The quotes of each language, longest first.
const QUOTES: [(Lang, &[Quote]); 9] = [
    (Lang::C, &[LINE, LINE_SINGLE]),
    (Lang::CSharp, &[TRIPLE_PLAIN, LINE, LINE_SINGLE]),
    (Lang::Dart, &[TRIPLE, TRIPLE_SINGLE, LINE, LINE_SINGLE]),
    (Lang::FSharp, &[TRIPLE_PLAIN, LONG]),
    (Lang::Go, &[LINE, LINE_SINGLE, TICK_PLAIN]),
    (Lang::Js, &[LINE, LINE_SINGLE, TICK]),
    (Lang::Php, &[LONG, LONG_SINGLE]),
    (Lang::Python, &[TRIPLE, TRIPLE_SINGLE, LINE, LINE_SINGLE]),
    (Lang::Rust, &[LONG]),
];

/// The quotes of a language, longest first.
fn quotes(lang: Lang) -> &'static [Quote] {
    let found = QUOTES.iter().find(|(of, _)| *of == lang);
    found.map_or(&[], |(_, quotes)| quotes)
}

/// The letters that can stand before the quote of a text.
fn prefix(lang: Lang) -> &'static [u8] {
    match lang {
        Lang::Rust => b"bcr",
        Lang::Python => b"rRbBfFuUtT",
        Lang::Dart => b"r",
        Lang::CSharp | Lang::FSharp => b"$@",
        Lang::C | Lang::Go | Lang::Js | Lang::Php => b"",
    }
}

fn names(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_' || byte >= 128
}

fn named(byte: u8) -> bool {
    names(byte) || byte.is_ascii_digit()
}

fn find(bytes: &[u8], from: usize, what: &[u8]) -> Option<usize> {
    let at = bytes
        .get(from..)?
        .windows(what.len())
        .position(|seen| seen == what)?;
    Some(from.saturating_add(at))
}

/// Where a raw Rust string ends whose hashes start at `at`; none where no string starts.
fn raw_end(bytes: &[u8], at: usize) -> Option<usize> {
    let hashes = bytes
        .get(at..)?
        .iter()
        .take_while(|byte| **byte == b'#')
        .count();
    let quote = at.saturating_add(hashes);
    (bytes.get(quote) == Some(&b'"')).then_some(())?;
    let mut close = vec![b'"'];
    close.resize(hashes.saturating_add(1), b'#');
    let end = find(bytes, quote.saturating_add(1), &close);
    Some(end.map_or(bytes.len(), |end| end.saturating_add(close.len())))
}

/// Where a character literal ends; none where the quote opens a lifetime or a type variable.
fn char_end(bytes: &[u8], at: usize) -> Option<usize> {
    let inside = bytes.get(at.saturating_add(1)..)?;
    if inside.first() == Some(&b'\\') {
        return Some(LINE_SINGLE.end(bytes, at.saturating_add(1)));
    }
    let more = inside
        .iter()
        .skip(1)
        .take_while(|byte| **byte & 0xc0 == 0x80);
    let width = more.count().saturating_add(1);
    (inside.get(width) == Some(&b'\'')).then_some(at.saturating_add(2).saturating_add(width))
}

/// Where a PHP heredoc ends that starts at `at`; none where the marks name no end.
fn here_end(bytes: &[u8], at: usize) -> Option<usize> {
    let after = bytes.get(at.saturating_add(3)..)?;
    let quoted = after
        .iter()
        .copied()
        .skip_while(|byte| matches!(byte, b' ' | b'\'' | b'"'));
    let name: Vec<u8> = quoted.take_while(|byte| named(*byte)).collect();
    let mut breaks = bytes
        .iter()
        .enumerate()
        .skip(at)
        .filter(|(_, byte)| **byte == b'\n');
    let end = breaks.find_map(|(end, _)| closes(bytes, end.saturating_add(1), &name));
    end.filter(|_| !name.is_empty())
}

/// Where the line that starts at `line` closes the heredoc `name`, if it does.
fn closes(bytes: &[u8], line: usize, name: &[u8]) -> Option<usize> {
    let indent = bytes
        .get(line..)?
        .iter()
        .take_while(|byte| matches!(byte, b' ' | b'\t'));
    let start = line.saturating_add(indent.count());
    let end = start.saturating_add(name.len());
    let goes_on = bytes.get(end).is_some_and(|byte| named(*byte));
    (bytes.get(start..)?.starts_with(name) && !goes_on).then_some(end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_quote_keeps_what_it_is_given_and_never_doubles() {
        let quote = plain(b"'", Escapes::No, Lines::Many);
        let read = (quote.mark, quote.escapes, quote.lines, quote.doubled);
        assert_eq!(read, (&b"'"[..], false, true, false));
        let quote = plain(b"`", Escapes::Yes, Lines::One);
        assert_eq!(
            (quote.escapes, quote.lines, quote.doubled),
            (true, false, false)
        );
    }
}
