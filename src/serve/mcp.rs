//! `chock mcp`: the copies of one tree as tools for an agent, one JSON message per line.

use std::io::{BufRead, Write};
use std::path::Path;

use serde_json::{Map, Value, json};

use super::{NO_METHOD, NO_REQUEST, NOT_JSON, Refused, WRONG_WORDS, answered, line, send};
use crate::copies::{Asked, answer};

/// The versions of the protocol that the server speaks, newest first.
const VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// Text that the server holds from the start.
type Text = &'static str;

/// One tool: its name, what it is for, and its arguments.
struct Tool {
    name: Text,
    about: Text,
    takes: &'static [Takes],
}

/// One argument: its name, the words of `chock copies` for it, its kind, and what it is.
struct Takes {
    name: Text,
    words: Text,
    kind: Text,
    needed: bool,
    about: Text,
}

impl Takes {
    /// The schema of the argument, under its name.
    fn property(&self) -> (String, Value) {
        let said = json!({"type": self.kind, "description": self.about});
        (self.name.to_string(), said)
    }
}

/// An argument that the agent can leave out.
const fn takes(name: Text, words: Text, kind: Text, about: Text) -> Takes {
    let needed = false;
    Takes {
        name,
        words,
        kind,
        needed,
        about,
    }
}

/// A text that the agent must give.
const fn needs(name: Text, words: Text, about: Text) -> Takes {
    Takes {
        needed: true,
        ..takes(name, words, "string", about)
    }
}

const TOOLS: [Tool; 4] = [
    Tool {
        name: "copies",
        about: "Lists the code that this tree says more than once, the largest first, with a plan to merge each group.",
        takes: &[
            takes(
                "since",
                "--since",
                "string",
                "Only the lines changed since this git revision.",
            ),
            takes(
                "top",
                "--top",
                "integer",
                "How many groups; 0 for all of them.",
            ),
            takes(
                "min_lines",
                "--min-lines",
                "integer",
                "The fewest lines of a copy.",
            ),
            takes(
                "min_tokens",
                "--min-tokens",
                "integer",
                "The fewest tokens of a copy.",
            ),
            takes(
                "across",
                "--across",
                "boolean",
                "Compare code in different languages too.",
            ),
            takes(
                "shapes",
                "--shapes",
                "boolean",
                "Show places that agree only in shape too.",
            ),
        ],
    },
    Tool {
        name: "copies_like",
        about: "Finds code that is like some lines of a file. Ask before you change or copy them.",
        takes: &[needs(
            "place",
            "--like",
            "FILE:FIRST-LAST, from the root of the tree.",
        )],
    },
    Tool {
        name: "copies_like_draft",
        about: "Finds code that is like code not written yet. Ask before you write a function.",
        takes: &[
            needs("code", "", "The code."),
            needs("lang", "--lang", "Its file ending, such as rs or py."),
        ],
    },
    Tool {
        name: "copies_compare",
        about: "Says what two places have in common: the values and the lines that differ.",
        takes: &[
            needs(
                "left",
                "--compare",
                "FILE:FIRST-LAST, from the root of the tree.",
            ),
            needs("right", "", "FILE:FIRST-LAST, from the root of the tree."),
        ],
    },
];

/// Answers messages until the input ends.
///
/// # Errors
///
/// When the input cannot be read or the output cannot be written.
pub(crate) fn mcp(
    root: &Path,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> Result<(), String> {
    while let Some(line) = line(input)? {
        if let Some(reply) = replied(root, &line) {
            send(output, &format!("{reply}\n"))?;
        }
    }
    Ok(())
}

/// The reply to one line; none for a blank line and for a message that asks for no reply.
fn replied(root: &Path, line: &str) -> Option<Value> {
    if line.trim().is_empty() {
        return None;
    }
    let Ok(message) = serde_json::from_str::<Value>(line) else {
        let why = "the line is not JSON".to_string();
        return Some(answered(&Value::Null, Err((NOT_JSON, why))));
    };
    let Some(method) = message.get("method").and_then(Value::as_str) else {
        let why = "the message has no method".to_string();
        let answers = message.get("result").or(message.get("error")).is_some();
        return (!answers).then(|| answered(&Value::Null, Err((NO_REQUEST, why))));
    };
    let id = message.get("id")?;
    Some(answered(
        id,
        done(root, method, message.get("params").unwrap_or(&Value::Null)),
    ))
}

fn done(root: &Path, method: &str, params: &Value) -> Result<Value, Refused> {
    match method {
        "initialize" => Ok(initialized(params)),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": TOOLS.iter().map(listed).collect::<Vec<_>>()})),
        "tools/call" => called(root, params),
        _ => Err((NO_METHOD, format!("chock has no method `{method}`"))),
    }
}

/// The answer to the first message: the newest version of the protocol that both sides speak.
fn initialized(params: &Value) -> Value {
    let asked = params.get("protocolVersion").and_then(Value::as_str);
    let version = VERSIONS.into_iter().find(|known| Some(*known) == asked);
    json!({
        "protocolVersion": version.unwrap_or(VERSIONS[0]),
        "capabilities": {"tools": {}},
        "serverInfo": {"name": "chock", "version": env!("CARGO_PKG_VERSION")},
    })
}

fn listed(tool: &Tool) -> Value {
    let properties: Map<String, Value> = tool.takes.iter().map(Takes::property).collect();
    let needed = tool.takes.iter().filter(|takes| takes.needed);
    let needed: Vec<&str> = needed.map(|takes| takes.name).collect();
    let schema = json!({"type": "object", "properties": properties, "required": needed});
    let hints = json!({"readOnlyHint": true});
    json!({"name": tool.name, "description": tool.about, "inputSchema": schema, "annotations": hints})
}

/// Runs one tool. What the tool refuses is a result the agent reads, as the protocol asks.
fn called(root: &Path, params: &Value) -> Result<Value, Refused> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let tool = TOOLS.iter().find(|tool| tool.name == name);
    let tool = tool.ok_or((WRONG_WORDS, format!("chock has no tool `{name}`")))?;
    let found = asked(root, tool, params.get("arguments").unwrap_or(&Value::Null));
    let failed = found.is_err();
    let text = found.unwrap_or_else(|why| why);
    Ok(json!({"content": [{"type": "text", "text": text}], "isError": failed}))
}

/// Runs one tool with the arguments that the agent gave.
fn asked(root: &Path, tool: &Tool, given: &Value) -> Result<String, String> {
    known(tool, given)?;
    let flags = tool.takes.iter().map(|takes| flags_of(takes, given));
    let flags = flags.collect::<Result<Vec<_>, String>>()?.concat();
    let words: Vec<&str> = flags.iter().map(String::as_str).collect();
    let code = given.get("code").and_then(Value::as_str);
    let code = code.unwrap_or_default().to_string();
    let found = answer(root, &Asked::read(&words)?, || Ok(code))?;
    Ok(found.json())
}

/// Fails on the first argument that the tool does not take.
fn known(tool: &Tool, given: &Value) -> Result<(), String> {
    let mut names = given.as_object().into_iter().flat_map(Map::keys);
    let unknown = names.find(|name| tool.takes.iter().all(|takes| takes.name != name.as_str()));
    unknown.map_or(Ok(()), |name| {
        Err(format!("`{}` takes no `{name}`", tool.name))
    })
}

/// The words of `chock copies` for one argument that the agent gave.
fn flags_of(takes: &Takes, given: &Value) -> Result<Vec<String>, String> {
    let (name, value) = (takes.name, given.get(takes.name).unwrap_or(&Value::Null));
    let wrong = || format!("`{name}` takes one {}, and not {value}", takes.kind);
    match (value, name) {
        (Value::Null, _) if takes.needed => Err(format!("`{name}` is missing")),
        (Value::Null | Value::Bool(false), _) => Ok(Vec::new()),
        (Value::String(_), "code") => Ok(vec!["--like".to_string(), "-".to_string()]),
        _ => said(takes, value).ok_or_else(wrong),
    }
}

/// The words of `chock copies` for one argument; none where the value is of the wrong kind.
fn said(takes: &Takes, value: &Value) -> Option<Vec<String>> {
    let word = match (takes.kind, value) {
        ("boolean", Value::Bool(true)) => None,
        ("integer", Value::Number(number)) => Some(number.as_u64()?.to_string()),
        ("string", Value::String(text)) => Some(text.clone()),
        _ => return None,
    };
    let flag = (!takes.words.is_empty()).then(|| takes.words.to_string());
    Some(flag.into_iter().chain(word).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir;

    const COPY: &str = "let total = add(price, tax);\nif total > limit { refuse(total); }\n\
                        store.put(total + fee * 3);\nfor row in rows { print(row, \"paid\"); }\n";

    fn here() -> &'static Path {
        Path::new(".")
    }

    fn asks(method: &str, params: &Value) -> Value {
        let message = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        replied(here(), &message.to_string()).unwrap()
    }

    /// What a tool says: its text, and whether it is an error.
    fn calls(root: &Path, name: &str, arguments: &Value) -> (String, bool) {
        let params = json!({"name": name, "arguments": arguments});
        let found = called(root, &params).unwrap();
        let content = found.pointer("/content/0").unwrap();
        assert_eq!(content.get("type"), Some(&json!("text")));
        let text = content
            .get("text")
            .and_then(Value::as_str)
            .unwrap()
            .to_string();
        (text, found.get("isError").and_then(Value::as_bool).unwrap())
    }

    #[test]
    fn a_client_that_starts_learns_the_version_and_the_tools() {
        for (asked, spoken) in [
            ("2025-11-25", "2025-11-25"),
            ("2025-06-18", "2025-06-18"),
            ("2024-11-05", "2024-11-05"),
            ("1999-01-01", "2025-11-25"),
        ] {
            assert_eq!(
                asks("initialize", &json!({"protocolVersion": asked})).get("result"),
                Some(&json!({
                    "protocolVersion": spoken,
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "chock", "version": env!("CARGO_PKG_VERSION")},
                }))
            );
        }
        assert_eq!(asks("ping", &json!({})).get("result"), Some(&json!({})));
        let listed = asks("tools/list", &json!({}));
        let tools = listed
            .pointer("/result/tools")
            .and_then(Value::as_array)
            .unwrap();
        let names: Vec<&str> = tools
            .iter()
            .filter_map(|tool| tool.get("name")?.as_str())
            .collect();
        assert_eq!(
            names,
            [
                "copies",
                "copies_like",
                "copies_like_draft",
                "copies_compare"
            ]
        );
        assert_eq!(
            tools.get(1),
            Some(&json!({
                "name": "copies_like",
                "description": "Finds code that is like some lines of a file. Ask before you change or copy them.",
                "inputSchema": {
                    "type": "object",
                    "properties": {"place": {
                        "type": "string",
                        "description": "FILE:FIRST-LAST, from the root of the tree.",
                    }},
                    "required": ["place"],
                },
                "annotations": {"readOnlyHint": true},
            }))
        );
        let copies = tools.first().unwrap();
        assert_eq!(copies.pointer("/inputSchema/required"), Some(&json!([])));
        let made = (needs("a", "--a", "b"), takes("c", "--c", "integer", "d"));
        assert_eq!(
            (made.0.kind, made.0.needed, made.1.needed),
            ("string", true, false)
        );
        assert_eq!(
            copies.pointer("/inputSchema/properties/top/type"),
            Some(&json!("integer"))
        );
    }

    #[test]
    fn a_message_that_asks_for_nothing_has_no_reply() {
        let notice = json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string();
        let result = json!({"jsonrpc": "2.0", "id": 1, "result": {}}).to_string();
        let error = json!({"jsonrpc": "2.0", "id": 1, "error": {}}).to_string();
        for line in ["", "  ", &notice, &result, &error] {
            assert_eq!(replied(here(), line), None, "{line}");
        }
    }

    #[test]
    fn a_message_that_is_wrong_has_the_protocols_number() {
        let error =
            |line: &str| replied(here(), line).and_then(|reply| reply.get("error").cloned());
        let refused = |code: i64, message: &str| Some(json!({"code": code, "message": message}));
        assert_eq!(error("{"), refused(-32700, "the line is not JSON"));
        assert_eq!(
            error("{\"id\": 1}"),
            refused(-32600, "the message has no method")
        );
        let nope = asks("nope", &json!({}));
        assert_eq!(
            nope.get("error").cloned(),
            refused(-32601, "chock has no method `nope`")
        );
        let tool = asks("tools/call", &json!({"name": "nope"}));
        assert_eq!(
            tool.get("error").cloned(),
            refused(-32602, "chock has no tool `nope`")
        );
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn each_tool_answers_as_the_command_does() {
        let root = testdir::tree("mcp-tools", &[("a.rs", COPY), ("b.rs", COPY)]);
        let found = |name: &str, arguments: Value, path: &str| {
            let (text, failed) = calls(&root, name, &arguments);
            assert!(!failed, "{text}");
            serde_json::from_str::<Value>(&text)
                .unwrap()
                .pointer(path)
                .cloned()
                .unwrap()
        };
        assert_eq!(found("copies", json!({}), "/copied_lines"), 8);
        assert_eq!(found("copies", Value::Null, "/copied_lines"), 8);
        assert_eq!(
            found("copies", json!({"min_lines": 5, "top": 1}), "/copied_lines"),
            0
        );
        assert_eq!(
            found("copies", json!({"min_tokens": 99}), "/copied_lines"),
            0
        );
        assert_eq!(
            found(
                "copies",
                json!({"across": true, "shapes": false}),
                "/groups"
            ),
            1
        );
        assert_eq!(
            found(
                "copies_like",
                json!({"place": "a.rs:1-4"}),
                "/places/0/file"
            ),
            "b.rs"
        );
        let draft = found(
            "copies_like_draft",
            json!({"code": COPY, "lang": "rs"}),
            "/places",
        );
        let places = draft
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|place| place.get("file"));
        assert_eq!(places.collect::<Vec<_>>(), [&json!("a.rs"), &json!("b.rs")]);
        let two = json!({"left": "a.rs:1-4", "right": "b.rs:1-4"});
        assert_eq!(found("copies_compare", two, "/likeness"), "identical");
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn what_a_tool_refuses_is_a_result_that_the_agent_reads() {
        let root = testdir::tree("mcp-refuses", &[("a.rs", COPY)]);
        for (name, arguments, why) in [
            ("copies", json!({"html": "x"}), "`copies` takes no `html`"),
            ("copies", json!({"dir": "/"}), "`copies` takes no `dir`"),
            (
                "copies",
                json!({"top": -1}),
                "`top` takes one integer, and not -1",
            ),
            (
                "copies",
                json!({"top": 1.5}),
                "`top` takes one integer, and not 1.5",
            ),
            (
                "copies",
                json!({"top": "1"}),
                "`top` takes one integer, and not \"1\"",
            ),
            (
                "copies",
                json!({"shapes": 1}),
                "`shapes` takes one boolean, and not 1",
            ),
            (
                "copies",
                json!({"since": ["a"]}),
                "`since` takes one string, and not [\"a\"]",
            ),
            (
                "copies",
                json!({"since": "--output=x"}),
                "`--output=x` is not a revision",
            ),
            ("copies_like", json!({}), "`place` is missing"),
            (
                "copies_like",
                json!({"place": ""}),
                "`` is not a place; write FILE:FIRST-LAST",
            ),
            (
                "copies_like",
                json!({"place": "../a.rs:1-2"}),
                "`../a.rs` is not a path from the root of the tree",
            ),
            (
                "copies_like_draft",
                json!({"lang": "rs"}),
                "`code` is missing",
            ),
            (
                "copies_like_draft",
                json!({"code": COPY}),
                "`lang` is missing",
            ),
            (
                "copies_like_draft",
                json!({"code": 1, "lang": "rs"}),
                "`code` takes one string, and not 1",
            ),
            (
                "copies_compare",
                json!({"left": "a.rs:1-2", "right": ""}),
                "`` is not a place; write FILE:FIRST-LAST",
            ),
        ] {
            let (said, failed) = calls(&root, name, &arguments);
            assert!(failed && said == why, "{arguments}: {said}");
        }
    }

    #[test]
    fn each_argument_is_the_words_of_the_command() {
        let all: Vec<&Takes> = TOOLS.iter().flat_map(|tool| tool.takes).collect();
        for (name, given, words) in [
            ("code", json!("x"), Ok(vec!["--like", "-"])),
            ("shapes", json!(true), Ok(vec!["--shapes"])),
            ("across", json!(false), Ok(vec![])),
            ("top", json!(3), Ok(vec!["--top", "3"])),
            ("top", Value::Null, Ok(vec![])),
            ("since", json!(""), Ok(vec!["--since", ""])),
            ("right", json!("a.rs:1"), Ok(vec!["a.rs:1"])),
            ("place", Value::Null, Err("`place` is missing")),
        ] {
            let takes = all.iter().find(|takes| takes.name == name).unwrap();
            let said = flags_of(takes, &json!({ name: given }));
            let owned = |words: Vec<&str>| words.iter().map(ToString::to_string).collect();
            assert_eq!(
                said,
                words.map(owned).map_err(ToString::to_string),
                "{name}"
            );
        }
    }

    #[test]
    fn the_server_answers_line_by_line_until_the_input_ends() {
        let mut input =
            &b"{\"id\": 1, \"method\": \"ping\"}\n\n{\"id\": \"b\", \"method\": \"ping\"}"[..];
        let mut output = Vec::new();
        mcp(here(), &mut input, &mut output).unwrap();
        let text = String::from_utf8(output).unwrap();
        let replies: Vec<Value> = text
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(
            replies,
            [
                json!({"jsonrpc": "2.0", "id": 1, "result": {}}),
                json!({"jsonrpc": "2.0", "id": "b", "result": {}})
            ]
        );
        assert!(mcp(here(), &mut &b"\xff\n"[..], &mut Vec::new()).is_err());
    }
}
