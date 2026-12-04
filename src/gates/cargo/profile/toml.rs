//! A minimal TOML reader for the settings the `profile` gate judges.

use super::{Doc, Value, under};
use crate::setup::merge::joined;

/// The lines a TOML string may span: only a triple-quoted string crosses a newline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lines {
    /// One quote mark each side: the string ends on its line.
    One,
    /// Three quote marks each side: the string may cross a newline.
    Many,
}

/// An inline table is flattened onto the path that carries it, so `release = { lto = true }` and
/// `[profile.release] lto = true` reach the same setting under the same name.
fn insert(doc: &mut Doc, path: &str, value: Value, line: u32) {
    match value {
        Value::Table(entries) => {
            doc.tables.insert(path.to_string(), line);
            for (key, inner, at) in entries {
                insert(doc, &under(path, &key), inner, at);
            }
        }
        leaf
        @ (Value::Bool(_) | Value::Int(_) | Value::Text(_) | Value::List(_) | Value::Other) => {
            doc.keys.insert(path.to_string(), (leaf, line));
        }
    }
}

/// The top-level tables this gate reads; cargo refuses an array of tables (`[[…]]`) at any of them.
const JUDGED: [&str; 5] = ["profile", "lints", "workspace", "build", "target"];

/// Namespaces cargo defines at every depth, so `[[…]]` anywhere below them is refused. Not
/// `workspace` or `target`: `workspace.metadata` and `target.<cfg>` sub-tables are free-form.
const STRICT: [&str; 3] = ["profile", "lints", "build"];

fn not_a_table_here(path: &str) -> bool {
    JUDGED.contains(&path)
        || STRICT
            .iter()
            .any(|root| path.starts_with(&format!("{root}.")))
}

/// Whether `byte` may stand in a bare key.
fn bare_key(byte: Option<u8>) -> bool {
    byte.is_some_and(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
}

/// A minimal TOML reader (headers, dotted keys, strings, arrays, inline tables), since chock
/// carries no TOML parser. Whatever it cannot place is an error.
pub(super) fn parse(text: &str) -> Result<Doc, String> {
    let mut toml = Toml {
        text,
        at: 0,
        line: 1,
    };
    let mut doc = Doc::default();
    let mut table = Some(String::new());
    loop {
        toml.skip_gap();
        match toml.peek() {
            None => return Ok(doc),
            Some(b'[') => table = toml.header(&mut doc)?,
            Some(_) => toml.assignment(&mut doc, table.as_deref())?,
        }
    }
}

struct Toml<'a> {
    text: &'a str,
    at: usize,
    line: u32,
}

impl Toml<'_> {
    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    fn bump(&mut self) {
        if let Some(byte) = self.peek() {
            self.at = self.at.saturating_add(1);
            if byte == b'\n' {
                self.line = self.line.saturating_add(1);
            }
        }
    }

    fn take(&mut self) -> Option<u8> {
        let byte = self.peek()?;
        self.bump();
        Some(byte)
    }

    fn matches(&self, bytes: &[u8]) -> bool {
        self.text
            .as_bytes()
            .get(self.at..self.at.saturating_add(bytes.len()))
            == Some(bytes)
    }

    fn slice(&self, from: usize) -> String {
        self.text.get(from..self.at).unwrap_or_default().to_string()
    }

    fn fault(&self, what: &str) -> String {
        format!("line {}: {what}", self.line)
    }

    /// Whitespace, newlines and comments: everything between one statement and the next, and
    /// everything an array or an inline table may hold between its entries.
    fn skip_gap(&mut self) {
        while let Some(byte) = self.peek() {
            match byte {
                b' ' | b'\t' | b'\r' | b'\n' => self.bump(),
                // A comment runs to the end of its line and holds no newline to count.
                b'#' => {
                    let rest = self.text.get(self.at..).unwrap_or_default();
                    self.at = self
                        .at
                        .saturating_add(rest.find('\n').unwrap_or(rest.len()));
                }
                _ => return,
            }
        }
    }

    /// Spaces and tabs only. A newline ends a statement, so it is never skipped inside one.
    fn skip_spaces(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t')) {
            self.bump();
        }
    }

    fn header(&mut self, doc: &mut Doc) -> Result<Option<String>, String> {
        let line = self.line;
        self.bump();
        let doubled = self.peek() == Some(b'[');
        if doubled {
            self.bump();
        }
        let path = self.key()?;
        self.skip_spaces();
        if self.take() != Some(b']') || (doubled && self.take() != Some(b']')) {
            return Err(self.fault("a table header with no closing bracket"));
        }
        let Some(path) = path else {
            return Ok(None);
        };
        if !doubled {
            doc.tables.insert(path.clone(), line);
            return Ok(Some(path));
        }
        if not_a_table_here(&path) {
            return Err(self.fault("an array of tables where a table was expected"));
        }
        Ok(Some(format!("{path}[]")))
    }

    fn assignment(&mut self, doc: &mut Doc, table: Option<&str>) -> Result<(), String> {
        let (key, value, line) = self.entry()?;
        if let (Some(table), Some(key)) = (table, key) {
            insert(doc, &joined(table, &key), value, line);
        }
        Ok(())
    }

    fn entry(&mut self) -> Result<(Option<String>, Value, u32), String> {
        let line = self.line;
        let key = self.key()?;
        self.skip_spaces();
        if self.take() != Some(b'=') {
            return Err(self.fault("a key with no value"));
        }
        self.skip_spaces();
        Ok((key, self.value()?, line))
    }

    /// The dotted key, or `None` when a quoted segment holds a dot; every setting this gate reads
    /// is spelled with bare keys.
    fn key(&mut self) -> Result<Option<String>, String> {
        let mut parts = vec![self.segment()?];
        self.skip_spaces();
        while self.peek() == Some(b'.') {
            self.bump();
            self.skip_spaces();
            parts.push(self.segment()?);
            self.skip_spaces();
        }
        Ok(parts
            .into_iter()
            .collect::<Option<Vec<_>>>()
            .map(|parts| parts.join(".")))
    }

    /// One key segment, or `None` for a quoted one holding a dot: `["profile.release"]` is not
    /// `[profile.release]`.
    fn segment(&mut self) -> Result<Option<String>, String> {
        if let Some(quote @ (b'"' | b'\'')) = self.peek() {
            let quoted = self.string(quote)?;
            return Ok((!quoted.contains('.')).then_some(quoted));
        }
        Ok(Some(self.word(bare_key, "a key with no name")?))
    }

    /// The text up to the first byte `keeps` refuses, trimmed; a fault naming `missing` if empty.
    fn word(
        &mut self,
        keeps: impl Fn(Option<u8>) -> bool,
        missing: &str,
    ) -> Result<String, String> {
        let start = self.at;
        while keeps(self.peek()) {
            self.bump();
        }
        let word = self.slice(start).trim().to_string();
        if word.is_empty() {
            return Err(self.fault(missing));
        }
        Ok(word)
    }

    fn value(&mut self) -> Result<Value, String> {
        match self.peek() {
            Some(quote @ (b'"' | b'\'')) => Ok(Value::Text(self.string(quote)?)),
            Some(b'[') => self.array(),
            Some(b'{') => self.inline(),
            Some(_) => self.bare(),
            None => Err(self.fault("a key with no value")),
        }
    }

    /// A quoted string with escapes left as written, from its opening `quote`; every value this
    /// gate judges is a plain word.
    fn string(&mut self, quote: u8) -> Result<String, String> {
        self.bump();
        if self.matches(&[quote, quote]) {
            self.bump();
            self.bump();
            return self.until(&[quote, quote, quote], Lines::Many);
        }
        self.until(&[quote], Lines::One)
    }

    /// Reads up to `close`, failing on an unclosed string. Only a triple-quoted string, of
    /// `Lines::Many`, may cross a newline.
    fn until(&mut self, close: &[u8], lines: Lines) -> Result<String, String> {
        let start = self.at;
        while let Some(byte) = self.peek() {
            if self.matches(close) {
                let text = self.slice(start);
                for _ in close {
                    self.bump();
                }
                return Ok(text);
            }
            if byte == b'\n' && lines == Lines::One {
                break;
            }
            if byte == b'\\' && close.first() == Some(&b'"') {
                self.bump();
            }
            self.bump();
        }
        Err(self.fault("a string with no closing quote"))
    }

    /// A list of strings, or `Other` for an array holding anything else; the only lists this gate
    /// reads are flags.
    fn array(&mut self) -> Result<Value, String> {
        let mut items = Vec::new();
        let mut plain = true;
        self.each(b']', "an array with no closing bracket", |me| {
            match me.value()? {
                Value::Text(text) => items.push(text),
                Value::Bool(_)
                | Value::Int(_)
                | Value::List(_)
                | Value::Table(_)
                | Value::Other => plain = false,
            }
            Ok(())
        })?;
        Ok(if plain {
            Value::List(items)
        } else {
            Value::Other
        })
    }

    fn inline(&mut self) -> Result<Value, String> {
        let mut entries = Vec::new();
        self.each(b'}', "an inline table with no closing brace", |me| {
            let (key, value, line) = me.entry()?;
            entries.extend(key.map(|key| (key, value, line)));
            Ok(())
        })?;
        Ok(Value::Table(entries))
    }

    /// Reads each comma-separated item up to `close`, from the byte that opens them; `unclosed`
    /// names what the text ends inside.
    fn each(
        &mut self,
        close: u8,
        unclosed: &str,
        mut item: impl FnMut(&mut Self) -> Result<(), String>,
    ) -> Result<(), String> {
        self.bump();
        loop {
            self.skip_gap();
            match self.peek() {
                None => return Err(self.fault(unclosed)),
                Some(next) if next == close => {
                    self.bump();
                    return Ok(());
                }
                Some(b',') => self.bump(),
                Some(_) => item(self)?,
            }
        }
    }

    /// An unquoted value: a boolean, an integer, or `Other` (a float or date). It ends with the
    /// statement, array or inline table.
    fn bare(&mut self) -> Result<Value, String> {
        let token = self.word(
            |c| !matches!(c, None | Some(b',' | b']' | b'}' | b'\n' | b'#')),
            "a key with no value",
        )?;
        Ok(match token.as_str() {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            _ => token
                .replace('_', "")
                .parse::<i64>()
                .map_or(Value::Other, Value::Int),
        })
    }
}
