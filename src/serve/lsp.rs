//! `chock lsp`: the copies of the file that an editor shows, as diagnostics.

use std::fmt::Write as _;
use std::io::{BufRead, Read as _, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde_json::{Value, json};

use super::{LARGEST, NO_METHOD, NOT_JSON, answered, line, send};
use crate::copies::{At, LIMITS, Tree, groups};

/// The `Information` severity: a copy is something to know, and not an error.
const INFORMATION: u8 = 3;

/// How many other places one diagnostic names.
const PLACES: usize = 10;

/// Answers messages until the client says `exit` or the input ends.
///
/// # Errors
///
/// When the input is not the protocol's, or the output cannot be written.
pub(crate) fn lsp(
    root: PathBuf,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> Result<(), String> {
    let mut server = Server { root };
    while let Some(text) = message(input)? {
        let Ok(message) = serde_json::from_str::<Value>(&text) else {
            let why = "the message is not JSON".to_string();
            written(output, &answered(&Value::Null, Err((NOT_JSON, why))))?;
            continue;
        };
        if message.get("method").and_then(Value::as_str) == Some("exit") {
            return Ok(());
        }
        if let Some(reply) = server.replied(&message) {
            written(output, &reply)?;
        }
    }
    Ok(())
}

/// The body of the next message; none at the end of the input.
fn message(input: &mut impl BufRead) -> Result<Option<String>, String> {
    let mut size = None;
    loop {
        let Some(line) = line(input)? else {
            return Ok(None);
        };
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            size = value.trim().parse::<u64>().ok();
        }
    }
    let size = size.ok_or("a message has no Content-Length")?;
    if size > LARGEST {
        return Err(format!("a message is larger than {LARGEST} bytes"));
    }
    let mut body = String::new();
    let read = input.take(size).read_to_string(&mut body);
    let read = read.map_err(|why| format!("cannot read stdin: {why}"))?;
    if u64::try_from(read).is_ok_and(|read| read == size) {
        Ok(Some(body))
    } else {
        Err("stdin ended inside a message".to_string())
    }
}

fn written(output: &mut impl Write, message: &Value) -> Result<(), String> {
    let body = message.to_string();
    send(
        output,
        &format!("Content-Length: {}\r\n\r\n{body}", body.len()),
    )
}

struct Server {
    root: PathBuf,
}

impl Server {
    /// What the server says to one message; none where the client waits for nothing.
    fn replied(&mut self, message: &Value) -> Option<Value> {
        let params = message.get("params").unwrap_or(&Value::Null);
        let uri = params.pointer("/textDocument/uri").and_then(Value::as_str);
        match (message.get("method")?.as_str()?, message.get("id")) {
            ("initialize", Some(id)) => {
                self.root = root(params).unwrap_or(std::mem::take(&mut self.root));
                Some(answered(id, Ok(able())))
            }
            ("shutdown", Some(id)) => Some(answered(id, Ok(Value::Null))),
            ("textDocument/didOpen" | "textDocument/didSave", None) => {
                uri.map(|uri| published(uri, &self.copies(uri)))
            }
            ("textDocument/didClose", None) => uri.map(|uri| published(uri, &[])),
            (method, Some(id)) => {
                let why = format!("chock has no method `{method}`");
                Some(answered(id, Err((NO_METHOD, why))))
            }
            (_, None) => None,
        }
    }

    /// A diagnostic for each place of the file that another place says too. A tree that cannot be
    /// read has none: the gate and the command say why.
    fn copies(&self, uri: &str) -> Vec<Value> {
        let shown = path(uri).and_then(|path| under(&self.root, &path));
        let tree = Tree::read(&OnceLock::new(), &self.root).ok();
        let (Some(shown), Some(tree)) = (shown, tree) else {
            return Vec::new();
        };
        let Some(of) = tree.files.iter().position(|file| file.shown == shown) else {
            return Vec::new();
        };
        let pairs = tree.pairs(LIMITS, Some(of));
        let mut found = Vec::new();
        for group in groups(&tree, &pairs) {
            let places: Vec<At> = group.places.iter().map(|at| At::of(&tree, at)).collect();
            for (number, here) in places.iter().enumerate() {
                if here.file == shown {
                    let others = places.iter().enumerate().filter(|(at, _)| *at != number);
                    let others: Vec<&At> = others.map(|(_, at)| at).collect();
                    found.push(self.diagnostic(here, &others, group.likeness.word()));
                }
            }
        }
        found
    }

    fn diagnostic(&self, here: &At, others: &[&At], likeness: &str) -> Value {
        let shown = others.iter().take(PLACES);
        let related: Vec<Value> = shown.map(|at| self.related(at)).collect();
        let message = format!("copied code ({likeness}): also at {}", also(others));
        json!({
            "range": range(here), "severity": INFORMATION, "source": "chock", "code": "copies",
            "message": message, "relatedInformation": related,
        })
    }

    /// One other place, as the protocol names a place that a diagnostic is about.
    fn related(&self, at: &At) -> Value {
        let location = json!({"uri": uri(&self.root.join(&at.file)), "range": range(at)});
        json!({"location": location, "message": "the same code"})
    }
}

/// The first other place, and how many more there are.
fn also(others: &[&At]) -> String {
    let first = others.first().map_or_else(String::new, |at| at.said());
    match others.len() {
        1 => first,
        count => format!("{first} and {} more", count.saturating_sub(1)),
    }
}

fn able() -> Value {
    json!({
        "capabilities": {"textDocumentSync": {"openClose": true, "change": 0, "save": true}},
        "serverInfo": {"name": "chock", "version": env!("CARGO_PKG_VERSION")},
    })
}

fn published(uri: &str, diagnostics: &[Value]) -> Value {
    let params = json!({"uri": uri, "diagnostics": diagnostics});
    json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": params})
}

/// Lines as the protocol counts them, from 0 and up to the start of the line after the last.
fn range(at: &At) -> Value {
    let start = json!({"line": at.line.saturating_sub(1), "character": 0});
    json!({"start": start, "end": {"line": at.end_line, "character": 0}})
}

/// The directory that the client opened.
fn root(params: &Value) -> Option<PathBuf> {
    let folder = params.pointer("/workspaceFolders/0/uri");
    let mut uris = [folder, params.get("rootUri")].into_iter().flatten();
    let named = uris.find_map(|uri| path(uri.as_str()?));
    named.or_else(|| params.get("rootPath")?.as_str().map(PathBuf::from))
}

/// The path of a file in the tree, from the root and with `/`.
fn under(root: &Path, path: &Path) -> Option<String> {
    let inside = path.strip_prefix(root).ok()?;
    let parts = inside.iter().map(|part| part.to_str());
    Some(parts.collect::<Option<Vec<_>>>()?.join("/"))
}

/// The path of a `file:` URI. A drive letter has no `/` before it.
fn path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let text = decoded(rest.get(rest.find('/')?..)?)?;
    let bytes = text.as_bytes();
    let drive = bytes.get(2) == Some(&b':') && bytes.get(1).is_some_and(u8::is_ascii_alphabetic);
    Some(PathBuf::from(if drive { text.get(1..)? } else { &text }))
}

/// Text with each `%` and its two digits as the byte they stand for.
fn decoded(text: &str) -> Option<String> {
    let (mut bytes, mut rest) = (Vec::with_capacity(text.len()), text.as_bytes());
    while let Some((byte, after)) = rest.split_first() {
        let plain = (*byte != b'%').then_some((*byte, after));
        let (byte, after) = plain.or_else(|| hex_byte(after))?;
        bytes.push(byte);
        rest = after;
    }
    String::from_utf8(bytes).ok()
}

/// The byte that the two hex digits at the start of `rest` stand for, and the bytes after them.
fn hex_byte(rest: &[u8]) -> Option<(u8, &[u8])> {
    let (digits, after) = rest.split_at_checked(2)?;
    let byte = u8::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()?;
    Some((byte, after))
}

/// The `file:` URI of a path.
fn uri(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let mut said = "file://".to_string();
    if !text.starts_with('/') {
        said.push('/');
    }
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/:".contains(&byte) {
            said.push(char::from(byte));
        } else {
            let _ = write!(said, "%{byte:02X}");
        }
    }
    said
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir;

    const COPY: &str = "let total = add(price, tax);\nif total > limit { refuse(total); }\n\
                        store.put(total + fee * 3);\nfor row in rows { print(row, \"paid\"); }\n";

    fn server(root: &Path) -> Server {
        Server {
            root: root.to_path_buf(),
        }
    }

    fn framed(message: &Value) -> String {
        let body = message.to_string();
        format!("Content-Length: {}\r\n\r\n{body}", body.len())
    }

    fn opens(method: &str, uri: &str) -> Value {
        json!({"method": method, "params": {"textDocument": {"uri": uri}}})
    }

    #[test]
    fn a_message_has_its_size_before_it() {
        let read = |text: &str| message(&mut text.as_bytes());
        let whole = Ok(Some("{}".to_string()));
        assert_eq!(read("Content-Length: 2\r\n\r\n{}x"), whole);
        assert_eq!(read("content-length:2\r\nContent-Type: a\r\n\r\n{}"), whole);
        assert_eq!(read("Content-Length: 2\n\n{}"), whole);
        assert_eq!(read(""), Ok(None));
        assert_eq!(read("Content-Length: 2\r\n"), Ok(None));
        let none = Err("a message has no Content-Length".to_string());
        assert_eq!(read("\r\n"), none);
        assert_eq!(read("Content-Length: x\r\n\r\n{}"), none);
        let cut = Err("stdin ended inside a message".to_string());
        assert_eq!(read("Content-Length: 3\r\n\r\n{}"), cut);
        let large = Err("a message is larger than 16777216 bytes".to_string());
        assert_eq!(read("Content-Length: 16777217\r\n\r\n{}"), large);
        assert_eq!(read("Content-Length: 16777216\r\n\r\n{}"), cut);
        let bad = message(&mut &b"Content-Length: 1\r\n\r\n\xff"[..]);
        assert!(bad.unwrap_err().starts_with("cannot read stdin: "));
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn the_file_that_opens_has_a_diagnostic_for_each_copy() {
        let second = format!("one();\n{COPY}two(3);\n{COPY}");
        let files = [("in/a b.rs", COPY), ("c.rs", second.as_str())];
        let root = testdir::tree("lsp-opens", &files);
        let mut server = server(&root);
        let (first, other) = (
            uri(&root.join("in").join("a b.rs")),
            uri(&root.join("c.rs")),
        );
        let lines = |from: u32, to: u32| json!({"start": {"line": from, "character": 0}, "end": {"line": to, "character": 0}});
        let same = |uri: &str, range: Value| json!({"location": {"uri": uri, "range": range}, "message": "the same code"});
        let found = server
            .replied(&opens("textDocument/didOpen", &first))
            .unwrap();
        assert_eq!(
            found,
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/publishDiagnostics",
                "params": {"uri": first, "diagnostics": [{
                    "range": lines(0, 4),
                    "severity": 3,
                    "source": "chock",
                    "code": "copies",
                    "message": "copied code (identical): also at c.rs:2-5 and 1 more",
                    "relatedInformation": [same(&other, lines(1, 5)), same(&other, lines(6, 10))],
                }]},
            })
        );
        let found = server
            .replied(&opens("textDocument/didSave", &other))
            .unwrap();
        let rows = found
            .pointer("/params/diagnostics")
            .and_then(Value::as_array)
            .unwrap();
        let ranges: Vec<&Value> = rows.iter().filter_map(|row| row.get("range")).collect();
        assert_eq!(ranges, [&lines(1, 5), &lines(6, 10)]);
        let found = server
            .replied(&opens("textDocument/didClose", &other))
            .unwrap();
        assert_eq!(
            found.get("params"),
            Some(&json!({"uri": other, "diagnostics": []}))
        );
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_copy_with_one_other_place_names_it_and_one_with_many_names_some() {
        let two = testdir::tree("lsp-two", &[("a.rs", COPY), ("b.rs", COPY)]);
        let rows = server(&two).copies(&uri(&two.join("a.rs")));
        let message = |rows: &[Value]| rows.first().and_then(|row| row.get("message")).cloned();
        let said = Some(json!("copied code (identical): also at b.rs:1-4"));
        assert_eq!(message(&rows), said);
        let names: Vec<String> = (0..13).map(|at| format!("f{at:02}.rs")).collect();
        let files: Vec<(&str, &str)> = names.iter().map(|name| (name.as_str(), COPY)).collect();
        let many = testdir::tree("lsp-many", &files);
        let rows = server(&many).copies(&uri(&many.join("f00.rs")));
        let related = rows
            .first()
            .and_then(|row| row.get("relatedInformation")?.as_array());
        let uris = related
            .unwrap()
            .iter()
            .filter_map(|place| place.pointer("/location/uri"));
        let files: Vec<&str> = uris
            .filter_map(|uri| uri.as_str()?.rsplit('/').next())
            .collect();
        assert_eq!(files, names.get(1..=PLACES).unwrap());
        let said = Some(json!(
            "copied code (identical): also at f01.rs:1-4 and 11 more"
        ));
        assert_eq!(message(&rows), said);
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn a_file_out_of_the_tree_or_with_no_code_has_no_diagnostic() {
        let root = testdir::tree(
            "lsp-none",
            &[("a.rs", COPY), ("b.rs", COPY), ("c.md", COPY)],
        );
        let server = server(&root);
        for uri in [
            uri(&root.join("c.md")),
            uri(&root.join("d.rs")),
            uri(Path::new("/elsewhere/a.rs")),
            "untitled:1".to_string(),
        ] {
            assert_eq!(server.copies(&uri), Vec::<Value>::new(), "{uri}");
        }
        let gone = super::tests::server(&root.join("none"));
        assert_eq!(
            gone.copies(&uri(&root.join("none/a.rs"))),
            Vec::<Value>::new()
        );
    }

    #[test]
    fn the_client_names_the_root_and_an_unknown_request_is_refused() {
        let mut server = server(Path::new("/first"));
        let starts = |params: Value| json!({"id": 1, "method": "initialize", "params": params});
        let able = json!({
            "capabilities": {"textDocumentSync": {"openClose": true, "change": 0, "save": true}},
            "serverInfo": {"name": "chock", "version": env!("CARGO_PKG_VERSION")},
        });
        let reply = server.replied(&starts(json!({"rootUri": "file:///a%20b"})));
        assert_eq!(
            reply,
            Some(json!({"jsonrpc": "2.0", "id": 1, "result": able}))
        );
        assert_eq!(server.root, PathBuf::from("/a b"));
        server.replied(&starts(json!({"rootUri": null})));
        assert_eq!(
            server.root,
            PathBuf::from("/a b"),
            "no root named keeps the one there is"
        );
        let folders = json!({"rootUri": "file:///c", "workspaceFolders": [{"uri": "file:///d"}]});
        server.replied(&starts(folders));
        assert_eq!(server.root, PathBuf::from("/d"));
        server.replied(&starts(json!({"rootPath": "/e"})));
        assert_eq!(server.root, PathBuf::from("/e"));
        assert_eq!(
            server.replied(&json!({"id": 2, "method": "shutdown"})),
            Some(json!({"jsonrpc": "2.0", "id": 2, "result": null}))
        );
        assert_eq!(
            server.replied(&json!({"id": 3, "method": "textDocument/hover"})),
            Some(json!({"jsonrpc": "2.0", "id": 3, "error": {
                "code": -32601, "message": "chock has no method `textDocument/hover`"}}))
        );
        for message in [
            json!({"method": "initialized"}),
            json!({"id": 4, "result": null}),
            json!({"method": "textDocument/didOpen", "params": {}}),
            json!({"method": "textDocument/didClose", "params": {}}),
        ] {
            assert_eq!(server.replied(&message), None, "{message}");
        }
    }

    #[test]
    fn the_server_stops_at_exit_and_at_the_end_of_the_input() {
        let shutdown = framed(&json!({"id": 1, "method": "shutdown"}));
        let reply = framed(&json!({"jsonrpc": "2.0", "id": 1, "result": null}));
        let exit = framed(&json!({"method": "exit"}));
        let not_json = "Content-Length: 1\r\n\r\n{";
        let wrong = framed(&json!({"jsonrpc": "2.0", "id": null, "error": {
            "code": -32700, "message": "the message is not JSON"}}));
        for (sent, said) in [
            (format!("{shutdown}{exit}{shutdown}"), reply.clone()),
            (format!("{not_json}{shutdown}"), format!("{wrong}{reply}")),
            (framed(&json!({"method": "initialized"})), String::new()),
            (String::new(), String::new()),
        ] {
            let mut output = Vec::new();
            lsp(PathBuf::from("/a"), &mut sent.as_bytes(), &mut output).unwrap();
            assert_eq!(String::from_utf8(output).unwrap(), said);
        }
        let bad = lsp(PathBuf::from("/a"), &mut &b"\r\n"[..], &mut Vec::new());
        assert_eq!(bad, Err("a message has no Content-Length".to_string()));
    }

    #[test]
    fn a_uri_is_a_path_and_back() {
        for (said, named) in [
            ("file:///a/b.rs", Some("/a/b.rs")),
            ("file://localhost/a", Some("/a")),
            ("file:///a%20b/%C3%A9.rs", Some("/a b/é.rs")),
            ("file:///c%3A/a.rs", Some("c:/a.rs")),
            ("file:///C:/a.rs", Some("C:/a.rs")),
            ("file:///1:/a", Some("/1:/a")),
            ("file:///a", Some("/a")),
            ("file:///", Some("/")),
            ("file:///a%2", None),
            ("file:///a%zz", None),
            ("file:///%ff", None),
            ("file://a", None),
            ("http://a/b", None),
            ("", None),
        ] {
            assert_eq!(path(said), named.map(PathBuf::from), "{said}");
        }
        assert_eq!(
            uri(Path::new("/a b/é-._~.rs")),
            "file:///a%20b/%C3%A9-._~.rs"
        );
        assert_eq!(uri(Path::new("c:\\a\\b.rs")), "file:///c:/a/b.rs");
    }

    #[test]
    fn a_path_is_in_the_tree_or_has_no_name() {
        let root = Path::new("/a");
        assert_eq!(
            under(root, &root.join("b").join("c.rs")).as_deref(),
            Some("b/c.rs")
        );
        assert_eq!(under(root, Path::new("/b/c.rs")), None);
    }
}
