//! The servers: the copies of a tree for an agent (`chock mcp`) and for an editor (`chock lsp`).
//! Both speak JSON-RPC 2.0 over stdin and stdout.

mod lsp;
mod mcp;

use std::io::{BufRead, Read as _, Write};

use serde_json::{Value, json};

pub(crate) use lsp::lsp;
pub(crate) use mcp::mcp;

/// The most bytes of one message: a client that sends more does not speak this protocol.
const LARGEST: u64 = 1 << 24;

/// JSON-RPC's numbers for what is wrong with a message.
const NOT_JSON: i64 = -32700;
const NO_REQUEST: i64 = -32600;
const NO_METHOD: i64 = -32601;
const WRONG_WORDS: i64 = -32602;

/// What went wrong, as JSON-RPC counts it and in words.
type Refused = (i64, String);

/// The answer to the request with this id.
fn answered(id: &Value, done: Result<Value, Refused>) -> Value {
    match done {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err((code, message)) => {
            json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
        }
    }
}

/// One line of the input; none at its end.
fn line(input: &mut impl BufRead) -> Result<Option<String>, String> {
    let mut bytes = Vec::new();
    let read = input.take(LARGEST).read_until(b'\n', &mut bytes);
    let size = read.map_err(|why| format!("cannot read stdin: {why}"))?;
    if size == 0 {
        return Ok(None);
    }
    if bytes.last() != Some(&b'\n') && u64::try_from(size).is_ok_and(|size| size == LARGEST) {
        return Err(format!("a message is larger than {LARGEST} bytes"));
    }
    let text = String::from_utf8(bytes).map_err(|_| "stdin is not UTF-8 text".to_string())?;
    Ok(Some(text.trim_end_matches(['\r', '\n']).to_string()))
}

/// Writes to the client at once.
fn send(output: &mut impl Write, text: &str) -> Result<(), String> {
    let sent = output.write_all(text.as_bytes());
    sent.and_then(|()| output.flush())
        .map_err(|why| format!("cannot write to stdout: {why}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_has_a_result_or_an_error() {
        assert_eq!(
            answered(&json!(7), Ok(json!({"a": 1}))),
            json!({"jsonrpc": "2.0", "id": 7, "result": {"a": 1}})
        );
        assert_eq!(
            answered(&json!("x"), Err((NO_METHOD, "why".to_string()))),
            json!({"jsonrpc": "2.0", "id": "x", "error": {"code": -32601, "message": "why"}})
        );
    }

    #[test]
    fn a_line_is_read_without_its_end() {
        let mut input = &b"a\r\n\nb"[..];
        let mut next = || line(&mut input);
        assert_eq!(next(), Ok(Some("a".to_string())));
        assert_eq!(next(), Ok(Some(String::new())));
        assert_eq!(next(), Ok(Some("b".to_string())));
        assert_eq!(next(), Ok(None));
        let mut bad = &b"\xff\n"[..];
        assert_eq!(line(&mut bad), Err("stdin is not UTF-8 text".to_string()));
    }

    #[test]
    #[cfg_attr(miri, ignore = "16 megabytes are too much for Miri")]
    fn a_message_has_a_largest_size() {
        use std::io::{BufReader, repeat};
        let many =
            |bytes: u64, end: &'static [u8]| BufReader::new(repeat(b'a').take(bytes).chain(end));
        let why = "a message is larger than 16777216 bytes".to_string();
        assert_eq!(line(&mut many(LARGEST, b"")), Err(why.clone()));
        assert_eq!(line(&mut many(LARGEST, b"\n")), Err(why));
        let full = "a".repeat(usize::try_from(LARGEST - 1).unwrap());
        assert_eq!(line(&mut many(LARGEST - 1, b"\n")), Ok(Some(full.clone())));
        assert_eq!(line(&mut many(LARGEST - 1, b"")), Ok(Some(full)));
    }

    /// A client that fails to read or to write.
    struct Broken;

    impl std::io::Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("gone"))
        }
    }

    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("gone"))
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn what_stops_the_input_or_the_output_is_said() {
        let mut input = std::io::BufReader::new(Broken);
        assert_eq!(line(&mut input), Err("cannot read stdin: gone".to_string()));
        assert_eq!(
            send(&mut Broken, "x"),
            Err("cannot write to stdout: gone".to_string())
        );
        let mut output = Vec::new();
        assert_eq!(send(&mut output, "x"), Ok(()));
        assert_eq!(output, b"x");
    }
}
