//! `chock lsp`: the copies of the file that an editor shows, as diagnostics while you type, with
//! an action and a lens that open the other places.

mod bridge;
mod server;

use std::fmt::Write as _;
use std::io::{BufRead, Read as _, Write};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::{LARGEST, NOT_JSON, answered, line, send};
use crate::copies::At;
use server::Server;

pub(crate) use bridge::bridged;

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
    let mut server = Server::default();
    server.root = root;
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
        for asked in std::mem::take(&mut server.asks) {
            written(output, &asked)?;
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

    fn framed(message: &Value) -> String {
        let body = message.to_string();
        format!("Content-Length: {}\r\n\r\n{body}", body.len())
    }

    /// What `lsp` answers to `sent`, written into 64 KiB, so a loop that never ends fails at once
    /// rather than filling the memory.
    fn served(sent: &str) -> Result<String, String> {
        let mut buffer = vec![0; 1 << 16];
        let mut output = std::io::Cursor::new(&mut buffer[..]);
        lsp(PathBuf::from("/a"), &mut sent.as_bytes(), &mut output)?;
        let end = usize::try_from(output.position()).unwrap();
        buffer.truncate(end);
        Ok(String::from_utf8(buffer).unwrap())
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
    fn the_server_stops_at_exit_and_at_the_end_of_the_input() {
        let shutdown = framed(&json!({"id": 1, "method": "shutdown"}));
        let reply = framed(&json!({"jsonrpc": "2.0", "id": 1, "result": null}));
        let exit = framed(&json!({"method": "exit"}));
        let not_json = "Content-Length: 1\r\n\r\n{";
        let wrong = framed(&json!({"jsonrpc": "2.0", "id": null, "error": {
            "code": -32700, "message": "the message is not JSON"}}));
        let able = framed(&json!({"id": 2, "method": "initialize", "params": {
            "capabilities": {"window": {"showDocument": {"support": true}}}}}));
        let open = framed(
            &json!({"id": 3, "method": "workspace/executeCommand", "params": {
            "command": "chock.open", "arguments": [{"uri": "file:///a/b.rs"}]}}),
        );
        let opened = framed(&json!({"jsonrpc": "2.0", "id": 3, "result": null}));
        let shown = framed(
            &json!({"jsonrpc": "2.0", "id": "chock-1", "method": "window/showDocument",
            "params": {"uri": "file:///a/b.rs", "takeFocus": true}}),
        );
        let output = served(&format!("{able}{open}")).unwrap();
        assert!(output.ends_with(&format!("{opened}{shown}")), "{output}");
        for (sent, said) in [
            (format!("{shutdown}{exit}{shutdown}"), reply.clone()),
            (format!("{not_json}{shutdown}"), format!("{wrong}{reply}")),
            (framed(&json!({"method": "initialized"})), String::new()),
            (String::new(), String::new()),
        ] {
            assert_eq!(served(&sent), Ok(said));
        }
        let bad = served("\r\n");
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
