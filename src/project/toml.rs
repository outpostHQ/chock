//! A minimal TOML reader for the settings chock judges: cargo's profiles and lints, and the setup
//! scripts of nextest.

use std::collections::BTreeMap;

use crate::setup::merge::joined;

/// One TOML value in the shapes chock reads; any other legal TOML is `Other`, not an error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Value {
    Bool(bool),
    Int(i64),
    Text(String),
    List(Vec<String>),
    Table(Vec<(String, Value, u32)>),
    Other,
}

/// Leaf settings by dotted path, with their lines. Flat, so a table header and a dotted key naming
/// the same setting land on one key. The `n`th table of an array `[[a]]` is `a[n]`, from 0.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Doc {
    pub(crate) keys: BTreeMap<String, (Value, u32)>,
    pub(crate) tables: BTreeMap<String, u32>,
}

impl Doc {
    pub(crate) fn get(&self, path: &str) -> Option<&Value> {
        self.keys.get(path).map(|(value, _)| value)
    }

    pub(crate) fn line(&self, path: &str) -> Option<u32> {
        self.keys.get(path).map(|(_, line)| *line)
    }

    pub(crate) fn text(&self, path: &str) -> Option<&str> {
        match self.get(path) {
            Some(Value::Text(text)) => Some(text),
            _ => None,
        }
    }
}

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
                insert(doc, &joined(path, &key), inner, at);
            }
        }
        leaf
        @ (Value::Bool(_) | Value::Int(_) | Value::Text(_) | Value::List(_) | Value::Other) => {
            doc.keys.insert(path.to_string(), (leaf, line));
        }
    }
}

/// Whether `byte` may stand in a bare key.
fn bare_key(byte: Option<u8>) -> bool {
    byte.is_some_and(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
}

/// A minimal TOML reader, since chock carries no TOML parser. What it cannot place is an error, as
/// is an array of tables at a path `refused` names.
pub(crate) fn parse(text: &str, refused: fn(&str) -> bool) -> Result<Doc, String> {
    let mut toml = Toml {
        text,
        at: 0,
        line: 1,
        refused,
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
    refused: fn(&str) -> bool,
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
        if (self.refused)(&path) {
            return Err(self.fault("an array of tables where a table was expected"));
        }
        let first = format!("{path}[");
        let held = doc.tables.keys().filter_map(|at| at.strip_prefix(&first));
        let count = held.filter(|rest| rest.trim_end_matches(']').parse::<u32>().is_ok());
        let table = format!("{first}{}]", count.count());
        doc.tables.insert(table.clone(), line);
        Ok(Some(table))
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

    /// The dotted key, or `None` when a quoted segment holds a dot; every setting chock reads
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

    /// A quoted string with escapes left as written, from its opening `quote`; every value chock
    /// reads is a plain word or a command line.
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

    /// A list of strings, or `Other` for an array holding anything else; the lists chock reads
    /// are flags, names and command lines.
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

#[cfg(test)]
mod tests {
    use super::{Value, parse};

    /// Each table of an array is its own, by its place in the array; a path the caller refuses
    /// is a fault.
    #[test]
    fn each_table_of_an_array_keeps_its_own_keys_by_its_place() {
        let text = "[[a.b]]\nx = 1\nc = { d = 2 }\n\n[[a.b]]\nx = 3\n\n[[e]]\n";
        let doc = parse(text, |_| false).unwrap();
        let x = ["a.b[0].x", "a.b[1].x"].map(|key| doc.get(key).cloned());
        assert_eq!(x, [Some(Value::Int(1)), Some(Value::Int(3))]);
        let tables: Vec<&str> = doc.tables.keys().map(String::as_str).collect();
        assert_eq!(tables, ["a.b[0]", "a.b[0].c", "a.b[1]", "e[0]"]);
        assert_eq!(doc.line("a.b[1].x"), Some(6));
        let refused = parse(text, |path| path == "e").unwrap_err();
        assert_eq!(
            refused,
            "line 8: an array of tables where a table was expected"
        );
    }
}
