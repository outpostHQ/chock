//! `chock lsp --with PROGRAM`: another server, such as rust-analyzer, behind chock's for an editor
//! that starts one per language. Each message passes through; chock adds its own to the other's.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::sync::mpsc;

use serde_json::{Value, json};

use super::server::{OPEN, Server, able};
use super::{message, published, written};

/// Where a message comes from or goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Side {
    Editor,
    Behind,
}

/// What an answer from the server behind takes, by the id of the editor's request.
enum Waiting {
    /// The capabilities, which chock's join.
    Start,
    /// A list, with chock's items for the same request after it.
    List(Vec<Value>),
}

/// A message from one side, or `None` at its end.
type Heard = (Side, Option<String>);

#[derive(Default)]
pub(super) struct Bridge {
    pub(super) server: Server,
    waiting: BTreeMap<String, Waiting>,
    /// The last diagnostics of each server for a document, which the editor sees as one list.
    ours: BTreeMap<String, Vec<Value>>,
    theirs: BTreeMap<String, Vec<Value>>,
}

impl Bridge {
    /// Where a message from the editor goes, and what chock says to the editor for it.
    pub(super) fn editor_said(&mut self, message: Value) -> Vec<(Side, Value)> {
        let method = message
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let id = message.get("id").map(Value::to_string);
        let mut said = Vec::new();
        match (method, id) {
            // The answers to chock's own requests, whose ids it names, carry nothing it needs.
            ("", Some(id)) if id.starts_with("\"chock-") => return said,
            ("initialize", Some(id)) => {
                self.server.replied(&message);
                self.waiting.insert(id, Waiting::Start);
            }
            ("textDocument/codeAction" | "textDocument/codeLens", Some(id)) => {
                let reply = self.server.replied(&message);
                let items = reply
                    .as_ref()
                    .and_then(|reply| reply.get("result")?.as_array());
                self.waiting
                    .insert(id, Waiting::List(items.cloned().unwrap_or_default()));
            }
            ("workspace/executeCommand", Some(_))
                if message.pointer("/params/command").and_then(Value::as_str) == Some(OPEN) =>
            {
                said.extend(
                    self.server
                        .replied(&message)
                        .map(|reply| (Side::Editor, reply)),
                );
                let asks = std::mem::take(&mut self.server.asks);
                said.extend(asks.into_iter().map(|ask| (Side::Editor, ask)));
                return said;
            }
            (opened, None) if opened.starts_with("textDocument/did") => {
                let ours = self.server.replied(&message);
                said.extend(ours.and_then(|ours| self.joined(&ours, Side::Editor)));
            }
            _ => {}
        }
        said.insert(0, (Side::Behind, message));
        said
    }

    /// What the editor gets for a message from the server behind.
    pub(super) fn behind_said(&mut self, message: Value) -> Value {
        if message.get("method").and_then(Value::as_str) == Some("textDocument/publishDiagnostics")
        {
            return self
                .joined(&message, Side::Behind)
                .map_or(message, |(_, joined)| joined);
        }
        let id = message
            .get("id")
            .filter(|_| message.get("method").is_none());
        match id.and_then(|id| self.waiting.remove(&id.to_string())) {
            Some(Waiting::Start) => started(message),
            Some(Waiting::List(ours)) => {
                let theirs = message.get("result").and_then(Value::as_array);
                let all = [theirs.cloned().unwrap_or_default(), ours].concat();
                json!({"jsonrpc": "2.0", "id": message.get("id"), "result": all})
            }
            None => message,
        }
    }

    /// One side's diagnostics for a document kept, and both sides' for it as the editor sees them.
    fn joined(&mut self, published_by: &Value, side: Side) -> Option<(Side, Value)> {
        let uri = published_by.pointer("/params/uri")?.as_str()?.to_string();
        let listed = published_by
            .pointer("/params/diagnostics")?
            .as_array()?
            .clone();
        let kept = if side == Side::Editor {
            &mut self.ours
        } else {
            &mut self.theirs
        };
        kept.insert(uri.clone(), listed);
        let each =
            [&self.theirs, &self.ours].map(|kept| kept.get(&uri).cloned().unwrap_or_default());
        Some((Side::Editor, published(&uri, &each.concat())))
    }
}

/// The answer to `initialize` from behind, with chock's capabilities joined: the whole text at
/// each change, which chock reads and the other takes too, actions, lenses and chock's command.
fn started(mut answer: Value) -> Value {
    let caps = answer
        .pointer_mut("/result/capabilities")
        .and_then(Value::as_object_mut);
    let Some(theirs) = caps else { return answer };
    let ours = able()
        .get("capabilities")
        .and_then(Value::as_object)
        .cloned();
    for (name, value) in ours.unwrap_or_default() {
        let held = theirs.get(&name).is_some_and(|held| held != &json!(false));
        if name == "textDocumentSync" || !held {
            theirs.insert(name, value);
        }
    }
    let commands = theirs.get_mut("executeCommandProvider");
    let commands = commands.and_then(|provider| provider.get_mut("commands"));
    if let Some(commands) = commands.and_then(Value::as_array_mut)
        && !commands.contains(&json!(OPEN))
    {
        commands.push(json!(OPEN));
    }
    answer
}

/// Runs `with` behind chock's server until the editor says `exit` or either side stops.
///
/// # Errors
///
/// When the program cannot start, or a message cannot be written.
pub(crate) fn bridged(root: PathBuf, with: &[&str], output: &mut impl Write) -> Result<(), String> {
    let (program, args) = with.split_first().ok_or("`--with` names no program")?;
    let started = crate::exec::served(program, args, &root);
    let mut child = started.map_err(|why| format!("cannot start {program}: {why}"))?;
    let pipes = child.stdin.take().zip(child.stdout.take());
    let (mut behind, said) = pipes.ok_or_else(|| format!("{program} gave no pipes"))?;
    let mut bridge = Bridge::default();
    bridge.server.root = root;
    let (send, heard) = mpsc::channel();
    let editor = send.clone();
    // The editor's side is never joined: it ends when the editor closes stdin or the process ends.
    std::thread::spawn(move || pump(std::io::stdin().lock(), Side::Editor, &editor));
    std::thread::spawn(move || pump(BufReader::new(said), Side::Behind, &send));
    let done = relay(&mut bridge, &heard, output, &mut behind);
    drop(behind);
    // An `exit` ends the other server too; one that outlives it is stopped, and a kill that fails
    // finds it gone already.
    child.kill().and_then(|()| child.wait().map(drop)).ok();
    done
}

/// Each message from one side, then `None` at its end.
fn pump(mut input: impl BufRead, side: Side, to: &mpsc::Sender<Heard>) {
    let mut texts = std::iter::from_fn(|| message(&mut input).ok().flatten());
    // The relay that stopped listening needs no end.
    texts
        .try_for_each(|text| to.send((side, Some(text))))
        .and_then(|()| to.send((side, None)))
        .ok();
}

/// Passes each message on until the editor says `exit` or a side ends.
fn relay(
    bridge: &mut Bridge,
    heard: &mpsc::Receiver<Heard>,
    output: &mut impl Write,
    behind: &mut impl Write,
) -> Result<(), String> {
    let texts = heard.iter().map_while(|(side, text)| Some((side, text?)));
    let read = |(side, text): (Side, String)| Some((side, serde_json::from_str(&text).ok()?));
    for (side, message) in texts.filter_map(read) {
        if side == Side::Behind {
            written(output, &bridge.behind_said(message))?;
            continue;
        }
        let exit = message.get("method").and_then(Value::as_str) == Some("exit");
        for (to, each) in bridge.editor_said(message) {
            let mut sink: &mut dyn Write = if to == Side::Editor {
                &mut *output
            } else {
                &mut *behind
            };
            written(&mut sink, &each)?;
        }
        if exit {
            return Ok(());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sides(bridge: &mut Bridge, message: Value) -> Vec<Side> {
        bridge
            .editor_said(message)
            .into_iter()
            .map(|(side, _)| side)
            .collect()
    }

    /// The editor sees one server: the other's capabilities with chock's joined, and the whole
    /// text at each change, which chock reads.
    #[test]
    fn the_start_joins_both_servers_capabilities() {
        let mut bridge = Bridge::default();
        let start = json!({"id": 1, "method": "initialize", "params": {"rootUri": "file:///w"}});
        assert_eq!(sides(&mut bridge, start), [Side::Behind]);
        let caps = json!({"textDocumentSync": 2, "codeActionProvider": {"resolveProvider": true},
                          "executeCommandProvider": {"commands": ["other.run"]}});
        let joined = bridge.behind_said(json!({"id": 1, "result": {"capabilities": caps}}));
        let caps = joined.pointer("/result/capabilities").unwrap();
        assert_eq!(caps.pointer("/textDocumentSync/change"), Some(&json!(1)));
        assert_eq!(caps["codeActionProvider"], json!({"resolveProvider": true}));
        assert_eq!(caps["codeLensProvider"], json!({"resolveProvider": false}));
        assert_eq!(
            caps.pointer("/executeCommandProvider/commands"),
            Some(&json!(["other.run", OPEN]))
        );
        let bare = started(json!({"id": 3, "result": {"capabilities": {}}}));
        let listed = bare.pointer("/result/capabilities/executeCommandProvider/commands");
        assert_eq!(
            listed,
            Some(&json!([OPEN])),
            "chock's command is listed once"
        );
        let refused = json!({"id": 2, "error": {"code": -32603}});
        assert_eq!(
            started(refused.clone()),
            refused,
            "an answer with no capabilities passes"
        );
    }

    /// Each server's diagnostics stay until that server says new ones, and the editor sees both.
    #[test]
    fn the_editor_sees_both_servers_diagnostics_for_a_document() {
        let mut bridge = Bridge::default();
        let uri = "file:///w/a.rs";
        let theirs = |listed: Value| {
            json!({"method": "textDocument/publishDiagnostics",
                   "params": {"uri": uri, "diagnostics": listed}})
        };
        let listed = |said: &Value| said.pointer("/params/diagnostics").cloned().unwrap();
        assert_eq!(
            listed(&bridge.behind_said(theirs(json!(["error"])))),
            json!(["error"])
        );
        let (side, both) = bridge
            .joined(&published(uri, &[json!("copy")]), Side::Editor)
            .unwrap();
        assert_eq!(
            (side, listed(&both)),
            (Side::Editor, json!(["error", "copy"]))
        );
        assert_eq!(
            listed(&bridge.behind_said(theirs(json!([])))),
            json!(["copy"])
        );
        let unlisted = json!({"params": {"uri": uri, "diagnostics": null}});
        assert_eq!(bridge.joined(&unlisted, Side::Behind), None);
    }

    /// An action or a lens list from behind gets chock's after it, an error from behind too.
    #[test]
    fn a_list_from_behind_gets_chock_s_items_and_other_answers_pass() {
        let mut bridge = Bridge::default();
        let asked = json!({"id": 5, "method": "textDocument/codeLens", "params": {}});
        assert_eq!(sides(&mut bridge, asked), [Side::Behind]);
        let held = bridge.waiting.get("5");
        assert!(
            matches!(held, Some(Waiting::List(_))),
            "the list waits for the answer"
        );
        let answers = [
            (5, json!(["theirs"]), json!(["theirs", "ours"])),
            (6, Value::Null, json!(["ours"])),
        ];
        for (id, result, all) in answers {
            bridge
                .waiting
                .insert(id.to_string(), Waiting::List(vec![json!("ours")]));
            let answer = &bridge.behind_said(json!({"id": id, "result": result}));
            assert_eq!(answer["result"], all, "{id}");
        }
        let other = json!({"id": 7, "result": {"x": 1}});
        assert_eq!(bridge.behind_said(other.clone()), other);
    }

    /// Answers to chock's own requests stop at chock; the rest, and other commands, go behind.
    #[test]
    fn only_what_chock_asked_or_runs_stays_with_chock() {
        let mut bridge = Bridge::default();
        assert_eq!(
            sides(&mut bridge, json!({"id": "chock-1", "result": null})),
            Vec::<Side>::new()
        );
        for message in [
            json!({"id": 3, "result": null}),
            json!({"id": 4, "method": "workspace/executeCommand", "params": {"command": "x"}}),
            json!({"method": "$/cancelRequest", "params": {"id": 4}}),
        ] {
            assert_eq!(
                sides(&mut bridge, message.clone()),
                [Side::Behind],
                "{message}"
            );
        }
        let ours =
            json!({"id": 9, "method": "workspace/executeCommand", "params": {"command": OPEN}});
        assert_eq!(sides(&mut bridge, ours), [Side::Editor]);
        let closed = json!({"method": "textDocument/didClose",
                            "params": {"textDocument": {"uri": "file:///w/a.rs"}}});
        assert_eq!(sides(&mut bridge, closed), [Side::Behind, Side::Editor]);
    }

    /// Each message reaches its side, an unreadable one is dropped, and `exit` ends the relay.
    #[test]
    fn the_relay_passes_each_side_on_until_the_editor_says_exit() {
        let (send, heard) = mpsc::channel();
        let said = |side, text: &str| send.send((side, Some(text.to_string()))).unwrap();
        let ours =
            json!({"id": 9, "method": "workspace/executeCommand", "params": {"command": OPEN}});
        said(Side::Editor, &ours.to_string());
        said(Side::Editor, r#"{"method": "initialized", "params": {}}"#);
        said(Side::Behind, "not json");
        said(
            Side::Behind,
            r#"{"method": "window/logMessage", "params": {}}"#,
        );
        said(Side::Editor, r#"{"method": "exit"}"#);
        said(Side::Editor, r#"{"method": "late"}"#);
        let (mut output, mut behind) = (Vec::new(), Vec::new());
        relay(&mut Bridge::default(), &heard, &mut output, &mut behind).unwrap();
        let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
        let (output, behind) = (text(output), text(behind));
        assert!(
            output.contains(r#""id":9"#)
                && output.ends_with(r#"{"method":"window/logMessage","params":{}}"#),
            "{output}"
        );
        assert!(
            behind.contains("initialized") && behind.contains("exit"),
            "{behind}"
        );
        assert!(!behind.contains("late"), "{behind}");
        drop(send);
        let ended = relay(
            &mut Bridge::default(),
            &heard,
            &mut Vec::new(),
            &mut Vec::new(),
        );
        assert_eq!(ended, Ok(()), "a side that ends ends the relay");
    }

    /// A side's messages reach the relay one by one, then its end. The relay takes at most three
    /// and then stops listening, so a pump that never ends fails rather than filling the memory.
    #[test]
    fn a_pump_sends_each_message_then_the_end() {
        let (send, heard) = mpsc::channel();
        let input = &b"Content-Length: 2\r\n\r\n{}"[..];
        let pumped = std::thread::spawn(move || pump(input, Side::Behind, &send));
        let got: Vec<Heard> = heard.iter().take(3).collect();
        drop(heard);
        pumped.join().unwrap();
        assert_eq!(
            got,
            [(Side::Behind, Some("{}".into())), (Side::Behind, None)]
        );
    }

    /// A program that cannot start, or none, is said; one that speaks no protocol ends the bridge.
    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn the_bridge_says_why_the_server_behind_cannot_start() {
        let dir = crate::testdir::make("bridge-root");
        let root = dir.to_path_buf();
        assert_eq!(
            bridged(root.clone(), &[], &mut Vec::new()),
            Err("`--with` names no program".into())
        );
        let missing =
            bridged(root.clone(), &["chock-no-such-server"], &mut Vec::new()).unwrap_err();
        assert!(
            missing.starts_with("cannot start chock-no-such-server: "),
            "{missing}"
        );
        assert_eq!(
            bridged(root, &["rustc", "--version"], &mut Vec::new()),
            Ok(())
        );
    }
}
