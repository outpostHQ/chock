//! What `chock lsp` knows between two messages: the root, the text that the editor holds for each
//! open file, and the tree as it read it.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::OnceLock;

use serde_json::{Value, json};

use super::{path, published, range, root, under, uri};
use crate::copies::{At, LIMITS, Tree, groups};
use crate::serve::{NO_METHOD, Refused, WRONG_WORDS, answered};

/// The `Information` severity: a copy is something to know, and not an error.
const INFORMATION: u8 = 3;

/// How many other places one diagnostic names.
const PLACES: usize = 10;

/// The command that opens another place of a copy, in an action and in a lens.
pub(super) const OPEN: &str = "chock.open";

/// The protocol's number for a request that the server understood and cannot do.
const FAILED: i64 = -32803;

/// The editor sends the whole text of a file at each change.
const WHOLE_TEXT: u8 = 1;

/// The places of a copy with a place in the file, and how alike they are.
struct Found {
    places: Vec<At>,
    /// The number of each place that is in the file.
    ours: Vec<usize>,
    likeness: &'static str,
}

/// One place of the file that other places say too.
struct Copied<'a> {
    here: &'a At,
    /// The other places, from the one after this place in the tree.
    others: Vec<&'a At>,
    likeness: &'static str,
}

/// What the server says about the copies of a file.
#[derive(Clone, Copy)]
enum Asked {
    Diagnostics,
    /// The actions for the copies that meet these lines, the first and the last.
    Actions(u64, u64),
    Lenses,
}

#[derive(Default)]
pub(super) struct Server {
    pub(super) root: PathBuf,
    /// The text of each open file as the editor holds it, by its path in the tree.
    drafts: BTreeMap<String, String>,
    /// The tree as the disk held it at the last read, with each draft in place of its file.
    tree: Option<Tree>,
    /// Whether the editor opens a document that the server names.
    shows: bool,
    /// How many requests the server sent to the editor.
    asked: u64,
    /// Requests to the editor, sent after the answer to the message that asked for them.
    pub(super) asks: Vec<Value>,
}

impl Server {
    /// What the server says to one message; none where the client waits for nothing.
    pub(super) fn replied(&mut self, message: &Value) -> Option<Value> {
        let params = message.get("params").unwrap_or(&Value::Null);
        let uri = params.pointer("/textDocument/uri").and_then(Value::as_str);
        let line = |at: &str| params.pointer(at).and_then(Value::as_u64);
        let lines = (line("/range/start/line"), line("/range/end/line"));
        let asked = Asked::Actions(lines.0.unwrap_or(0), lines.1.unwrap_or(u64::MAX));
        match (message.get("method")?.as_str()?, message.get("id")) {
            ("initialize", Some(id)) => {
                self.root = root(params).unwrap_or(std::mem::take(&mut self.root));
                let shows = params.pointer("/capabilities/window/showDocument/support");
                self.shows = shows == Some(&Value::Bool(true));
                self.tree = None;
                Some(answered(id, Ok(able())))
            }
            ("shutdown", Some(id)) => Some(answered(id, Ok(Value::Null))),
            ("textDocument/didOpen" | "textDocument/didChange", None) => {
                let uri = uri?;
                self.drafted(uri, params);
                Some(published(uri, &self.said(uri, Asked::Diagnostics)))
            }
            ("textDocument/didSave", None) => {
                let uri = uri?;
                self.tree = None;
                self.drafted(uri, params);
                Some(published(uri, &self.said(uri, Asked::Diagnostics)))
            }
            ("textDocument/didClose", None) => {
                let uri = uri?;
                let shown = self.shown(uri);
                self.drafts.retain(|draft, _| shown.as_ref() != Some(draft));
                self.tree = None;
                Some(published(uri, &[]))
            }
            ("textDocument/codeAction", Some(id)) => {
                let actions = uri.map(|uri| self.said(uri, asked));
                Some(answered(id, Ok(json!(actions.unwrap_or_default()))))
            }
            ("textDocument/codeLens", Some(id)) => {
                let lenses = uri.map(|uri| self.said(uri, Asked::Lenses));
                Some(answered(id, Ok(json!(lenses.unwrap_or_default()))))
            }
            ("workspace/executeCommand", Some(id)) => Some(answered(id, self.opened(params))),
            (method, Some(id)) => {
                let why = format!("chock has no method `{method}`");
                Some(answered(id, Err((NO_METHOD, why))))
            }
            (_, None) => None,
        }
    }

    /// The path in the tree of the file at `uri`.
    fn shown(&self, uri: &str) -> Option<String> {
        path(uri).and_then(|path| under(&self.root, &path))
    }

    /// Keeps the whole text of the file that a message carries, in place of the text on the disk:
    /// the text of an open, of the last change, or of a save.
    fn drafted(&mut self, uri: &str, params: &Value) {
        let changes = params.get("contentChanges").and_then(Value::as_array);
        let last = changes.and_then(|changes| changes.last());
        let whole = last.filter(|change| change.get("range").is_none());
        let carried = [
            params.pointer("/textDocument/text"),
            whole.and_then(|last| last.get("text")),
        ];
        let text = carried
            .into_iter()
            .chain([params.get("text")])
            .flatten()
            .find_map(Value::as_str);
        let (Some(shown), Some(text)) = (self.shown(uri), text) else {
            return;
        };
        if let Some(tree) = &mut self.tree {
            tree.put(&shown, text);
        }
        self.drafts.insert(shown, text.to_string());
    }

    /// Each copy with a place in the file, from the tree with each draft in place of its file. A
    /// tree that cannot be read has none: the gate and the command say why.
    fn found(&mut self, uri: &str) -> Vec<Found> {
        let Some(shown) = self.shown(uri) else {
            return Vec::new();
        };
        if self.tree.is_none() {
            let read = Tree::read(&OnceLock::new(), &self.root).ok();
            self.tree = read.map(|mut tree| {
                self.drafts
                    .iter()
                    .for_each(|(file, text)| tree.put(file, text));
                tree
            });
        }
        let Some(tree) = &self.tree else {
            return Vec::new();
        };
        let Some(of) = tree.files.iter().position(|file| file.shown == shown) else {
            return Vec::new();
        };
        let pairs = tree.pairs(LIMITS, Some(of));
        let each = groups(tree, &pairs).into_iter().map(|group| {
            let places: Vec<At> = group.places.iter().map(|at| At::of(tree, at)).collect();
            let ours = places.iter().enumerate().filter(|(_, at)| at.file == shown);
            let ours = ours.map(|(number, _)| number).collect();
            Found {
                places,
                ours,
                likeness: group.likeness.word(),
            }
        });
        each.collect()
    }

    /// A diagnostic, the actions or a lens for each place of the file that other places say too.
    fn said(&mut self, uri: &str, asked: Asked) -> Vec<Value> {
        let found = self.found(uri);
        let mut said = Vec::new();
        for copied in found.iter().flat_map(Found::copied) {
            match asked {
                Asked::Diagnostics => said.push(self.diagnostic(&copied)),
                Asked::Actions(from, last) => said.extend(self.actions(&copied, from, last)),
                Asked::Lenses => said.extend(self.lens(&copied)),
            }
        }
        said
    }

    /// An action for each other place of a copy that meets the lines `from` to `last`.
    fn actions(&self, copied: &Copied<'_>, from: u64, last: u64) -> Vec<Value> {
        let first = u64::from(copied.here.line.saturating_sub(1));
        let (diagnostic, mut actions) = (self.diagnostic(copied), Vec::new());
        let meets = |_: &&&At| first <= last && from < u64::from(copied.here.end_line);
        for at in copied.others.iter().take(PLACES).filter(meets) {
            let title = format!("Open the copy at {}", at.said());
            let command = self.open(&title, at);
            actions.push(json!({"title": title, "kind": "quickfix", "diagnostics": [diagnostic], "command": command}));
        }
        actions
    }

    /// The lens above a copy: it opens the next place.
    fn lens(&self, copied: &Copied<'_>) -> Option<Value> {
        let next = copied.others.first()?;
        let count = copied.others.len().saturating_add(1);
        let title = format!(
            "copied code ({}), {count} places: open {}",
            copied.likeness,
            next.said()
        );
        let at = json!({"line": copied.here.line.saturating_sub(1), "character": 0});
        Some(json!({"range": {"start": at, "end": at}, "command": self.open(&title, next)}))
    }

    fn diagnostic(&self, copied: &Copied<'_>) -> Value {
        let same = |at: &&At| json!({"location": self.location(at), "message": "the same code"});
        let related: Vec<Value> = copied.others.iter().take(PLACES).map(same).collect();
        let first = copied
            .others
            .first()
            .map_or_else(String::new, |at| at.said());
        let more = copied.others.len().saturating_sub(1);
        let also = if more == 0 {
            first
        } else {
            format!("{first} and {more} more")
        };
        json!({
            "range": range(copied.here), "severity": INFORMATION, "source": "chock",
            "code": "copies", "message": format!("copied code ({}): also at {also}", copied.likeness),
            "relatedInformation": related,
        })
    }

    /// Asks the editor to open the place that the command names; the answer carries nothing.
    fn opened(&mut self, params: &Value) -> Result<Value, Refused> {
        let command = params.pointer("/command").and_then(Value::as_str);
        let place = params.pointer("/arguments/0");
        let place = place.filter(|place| place.pointer("/uri").is_some_and(Value::is_string));
        let (Some(OPEN), Some(place)) = (command, place) else {
            let named = command.unwrap_or_default();
            return Err((
                WRONG_WORDS,
                format!("chock has no command `{named}` with a place"),
            ));
        };
        if !self.shows {
            let why = "the editor cannot open a document that chock names".to_string();
            return Err((FAILED, why));
        }
        let mut show = json!({"uri": place.get("uri"), "takeFocus": true});
        if let (Some(range), Some(show)) = (place.get("range"), show.as_object_mut()) {
            show.insert("selection".to_string(), range.clone());
        }
        self.asked = self.asked.saturating_add(1);
        let id = format!("chock-{}", self.asked);
        let ask =
            json!({"jsonrpc": "2.0", "id": id, "method": "window/showDocument", "params": show});
        self.asks.push(ask);
        Ok(Value::Null)
    }

    /// One place, as the protocol names a place in a file.
    fn location(&self, at: &At) -> Value {
        json!({"uri": uri(&self.root.join(&at.file)), "range": range(at)})
    }

    fn open(&self, title: &str, at: &At) -> Value {
        json!({"title": title, "command": OPEN, "arguments": [self.location(at)]})
    }
}

impl Found {
    /// Each place of the copy that is in the file, with the other places.
    fn copied(&self) -> impl Iterator<Item = Copied<'_>> {
        self.ours.iter().filter_map(|number| {
            let here = self.places.get(*number)?;
            let after = self.places.iter().skip(number.saturating_add(1));
            let others = after.chain(self.places.iter().take(*number)).collect();
            Some(Copied {
                here,
                others,
                likeness: self.likeness,
            })
        })
    }
}

pub(super) fn able() -> Value {
    json!({
        "capabilities": {
            "textDocumentSync": {"openClose": true, "change": WHOLE_TEXT, "save": true},
            "codeActionProvider": {"codeActionKinds": ["quickfix"]},
            "codeLensProvider": {"resolveProvider": false},
            "executeCommandProvider": {"commands": [OPEN]},
        },
        "serverInfo": {"name": "chock", "version": env!("CARGO_PKG_VERSION")},
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::copies::{File, lang};
    use crate::testdir;

    const COPY: &str = "let total = add(price, tax);\nif total > limit { refuse(total); }\n\
                        store.put(total + fee * 3);\nfor row in rows { print(row, \"paid\"); }\n";

    const OPENS: &str = "textDocument/didOpen";

    /// Three files that say the same.
    const THREE: [(&str, &str); 3] = [("a.rs", COPY), ("b.rs", COPY), ("c.rs", COPY)];

    fn rooted(root: &Path) -> Server {
        Server {
            root: root.to_path_buf(),
            ..Server::default()
        }
    }

    /// A server at `/r` that holds a tree of these files, sorted by path, as if it had read it.
    fn held(files: &[(&str, &str)]) -> Server {
        let each = files
            .iter()
            .map(|(shown, text)| File::of(shown, lang(shown).unwrap(), (*text).to_string()));
        let tree = Some(Tree {
            files: each.collect(),
            left_out: 0,
        });
        Server {
            tree,
            ..rooted(Path::new("/r"))
        }
    }

    fn named(file: &str) -> String {
        uri(&Path::new("/r").join(file))
    }

    /// A message about the file at `uri` with `more` among its params: a request, but for a notice.
    fn about(method: &str, uri: &str, more: &Value) -> Value {
        let mut params = json!({"textDocument": {"uri": uri}});
        if let (Some(params), Some(more)) = (params.as_object_mut(), more.as_object()) {
            params.extend(more.clone());
        }
        let mut message = json!({"method": method, "params": params});
        let request = message.as_object_mut().filter(|_| !method.contains("/did"));
        request.map(|request| request.insert("id".to_string(), json!(9)));
        message
    }

    /// The `key` of each row of the list at `rows` in a reply.
    fn listed(reply: Option<Value>, rows: &str, key: &str) -> Vec<String> {
        let reply = reply.unwrap_or_default();
        let rows = reply
            .pointer(rows)
            .and_then(Value::as_array)
            .into_iter()
            .flatten();
        rows.filter_map(|row| Some(row.pointer(key)?.as_str()?.to_string()))
            .collect()
    }

    fn told(server: &mut Server, message: &Value) -> Vec<String> {
        listed(server.replied(message), "/params/diagnostics", "/message")
    }

    /// The answer to the request `id`, as the server sends it.
    fn answer(id: u32, result: &Value) -> Value {
        json!({"jsonrpc": "2.0", "id": id, "result": result})
    }

    fn lines(from: u32, to: u32) -> Value {
        json!({"start": {"line": from, "character": 0}, "end": {"line": to, "character": 0}})
    }

    #[test]
    fn the_others_of_a_place_start_after_it_and_a_diagnostic_names_them() {
        let spot = |file: &str, line, end_line| At {
            file: file.into(),
            line,
            end_line,
        };
        let (one, two, three) = (spot("a.rs", 1, 4), spot("b.rs", 2, 5), spot("a.rs", 9, 12));
        let places = vec![one.clone(), two.clone(), three.clone()];
        let found = Found {
            places,
            ours: vec![0, 2],
            likeness: "renamed",
        };
        let each: Vec<(&At, Vec<&At>)> = found
            .copied()
            .map(|copied| (copied.here, copied.others))
            .collect();
        assert_eq!(
            each,
            [(&one, vec![&two, &three]), (&three, vec![&one, &two])]
        );
        let server = rooted(Path::new("/r"));
        let first = found
            .copied()
            .next()
            .map(|copied| server.diagnostic(&copied));
        let message = first.as_ref().and_then(|first| first.get("message"));
        assert_eq!(
            message,
            Some(&json!("copied code (renamed): also at b.rs:2-5 and 1 more"))
        );
        let copied = found.copied().next().unwrap();
        let titles = |from, last| {
            listed(
                Some(json!(server.actions(&copied, from, last))),
                "",
                "/title",
            )
        };
        let both = ["Open the copy at b.rs:2-5", "Open the copy at a.rs:9-12"];
        assert_eq!(titles(0, 0), both, "its first line");
        assert_eq!(titles(3, 3), both, "its last line");
        assert_eq!(
            titles(4, 9),
            Vec::<String>::new(),
            "the place ends before line 4"
        );
        let lens = server
            .lens(&copied)
            .and_then(|lens| lens.pointer("/command/title").cloned());
        assert_eq!(
            lens,
            Some(json!("copied code (renamed), 3 places: open b.rs:2-5"))
        );
        let pair = Found {
            places: vec![one, two],
            ours: vec![1],
            likeness: "identical",
        };
        let only = pair
            .copied()
            .next()
            .map(|copied| server.diagnostic(&copied));
        let same = json!({"location": {"uri": named("a.rs"), "range": lines(0, 4)}, "message": "the same code"});
        let diagnostic = json!({
            "range": lines(1, 5), "severity": 3, "source": "chock", "code": "copies",
            "message": "copied code (identical): also at a.rs:1-4", "relatedInformation": [same],
        });
        assert_eq!(only, Some(diagnostic));
    }

    #[test]
    fn each_place_of_the_open_file_has_a_diagnostic_and_the_others_follow_it() {
        let twice = [COPY, "two(3);\n", COPY].concat();
        let other = "fn other(rows: &[u8]) -> usize {\n    let kept = rows.iter().filter(|row| **row > 3);\n    kept.map(|row| usize::from(*row) * 7).sum()\n}\n";
        let files = [
            ("c.rs", twice.as_str()),
            ("in/a b.rs", COPY),
            ("x.rs", other),
            ("y.rs", other),
        ];
        let mut server = held(&files);
        let spaced = named("in/a b.rs");
        assert!(spaced.ends_with("/in/a%20b.rs"), "{spaced}");
        let first = told(&mut server, &about(OPENS, &spaced, &json!({})));
        assert_eq!(
            first,
            ["copied code (identical): also at c.rs:1-4 and 1 more"]
        );
        let ours: Vec<Vec<usize>> = server
            .found(&named("c.rs"))
            .into_iter()
            .map(|found| found.ours)
            .collect();
        assert_eq!(ours, [vec![0, 1]]);
        let apart = told(&mut server, &about(OPENS, &named("x.rs"), &json!({})));
        assert_eq!(
            apart,
            ["copied code (identical): also at y.rs:1-4"],
            "a copy that c.rs is not in"
        );
        let next = [
            "copied code (identical): also at c.rs:6-9 and 1 more",
            "copied code (identical): also at in/a b.rs:1-4 and 1 more",
        ];
        assert_eq!(
            told(
                &mut server,
                &about("textDocument/didChange", &named("c.rs"), &json!({}))
            ),
            next
        );
    }

    #[test]
    fn a_copy_names_at_most_ten_other_places() {
        assert_eq!(
            told(
                &mut held(&THREE[..2]),
                &about(OPENS, &named("a.rs"), &json!({}))
            ),
            ["copied code (identical): also at b.rs:1-4"]
        );
        let files: Vec<String> = (0..13).map(|at| format!("f{at:02}.rs")).collect();
        let tree: Vec<(&str, &str)> = files.iter().map(|name| (name.as_str(), COPY)).collect();
        let (mut server, first) = (held(&tree), named("f00.rs"));
        let opened = server.replied(&about(OPENS, &first, &json!({})));
        let related = listed(
            opened.clone(),
            "/params/diagnostics/0/relatedInformation",
            "/location/uri",
        );
        let ends: Vec<&str> = related
            .iter()
            .filter_map(|uri| uri.rsplit('/').next())
            .collect();
        let ten = files.get(1..=PLACES).unwrap();
        assert_eq!(ends, ten);
        let message = "copied code (identical): also at f01.rs:1-4 and 11 more";
        assert_eq!(listed(opened, "/params/diagnostics", "/message"), [message]);
        let titles: Vec<String> = ten
            .iter()
            .map(|name| format!("Open the copy at {name}:1-4"))
            .collect();
        let actions = json!(server.said(&first, Asked::Actions(0, u64::MAX)));
        assert_eq!(listed(Some(actions), "", "/title"), titles);
    }

    #[test]
    fn a_file_out_of_the_tree_or_with_no_code_has_no_diagnostic() {
        let mut server = held(&THREE);
        for uri in [
            named("c.md"),
            named("d.rs"),
            uri(Path::new("/elsewhere/a.rs")),
            "untitled:1".to_string(),
        ] {
            assert_eq!(
                told(&mut server, &about(OPENS, &uri, &json!({}))),
                Vec::<String>::new(),
                "{uri}"
            );
        }
    }

    #[test]
    fn the_client_names_the_root_and_an_unknown_request_is_refused() {
        let mut server = rooted(Path::new("/first"));
        let starts = |params: Value| json!({"id": 1, "method": "initialize", "params": params});
        assert_eq!(
            server.replied(&starts(json!({"rootUri": "file:///a%20b"}))),
            Some(answer(1, &able()))
        );
        let sync = json!({"openClose": true, "change": 1, "save": true});
        assert_eq!(
            able().pointer("/capabilities/textDocumentSync"),
            Some(&sync)
        );
        let commands = json!({"commands": ["chock.open"]});
        assert_eq!(
            able().pointer("/capabilities/executeCommandProvider"),
            Some(&commands)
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
            Some(answer(2, &Value::Null))
        );
        let hover = server.replied(&json!({"id": 3, "method": "textDocument/hover"}));
        let refused =
            json!({"code": -32601, "message": "chock has no method `textDocument/hover`"});
        assert_eq!(
            hover,
            Some(json!({"jsonrpc": "2.0", "id": 3, "error": refused}))
        );
        for message in [
            json!({"method": "initialized"}),
            json!({"id": 4, "result": null}),
            json!({"method": OPENS, "params": {}}),
            json!({"method": "textDocument/didChange", "params": {}}),
            json!({"method": "textDocument/didSave", "params": {}}),
            json!({"method": "textDocument/didClose", "params": {}}),
        ] {
            assert_eq!(server.replied(&message), None, "{message}");
        }
        for method in ["textDocument/codeAction", "textDocument/codeLens"] {
            let asked = json!({"id": 5, "method": method, "params": {}});
            assert_eq!(
                server.replied(&asked),
                Some(answer(5, &json!([]))),
                "{method}"
            );
        }
    }

    #[test]
    fn a_message_with_the_whole_text_of_a_file_keeps_it_as_its_draft() {
        let mut server = held(&[("a.rs", COPY), ("b.rs", "let b = 2;\n")]);
        for (params, text) in [
            (json!({"textDocument": {"text": "a"}}), "a"),
            (
                json!({"contentChanges": [{"text": "b"}, {"text": "c"}]}),
                "c",
            ),
            (
                json!({"contentChanges": [{"text": "d"}, {"range": lines(0, 0), "text": "e"}]}),
                "c",
            ),
            (json!({"text": "f"}), "f"),
            (json!({"textDocument": {}}), "f"),
        ] {
            server.drafted(&named("b.rs"), &params);
            assert_eq!(
                server.drafts.get("b.rs").map(String::as_str),
                Some(text),
                "{params}"
            );
        }
        server.drafted(&uri(Path::new("/elsewhere/b.rs")), &json!({"text": "g"}));
        let drafted: Vec<&String> = server.drafts.keys().collect();
        assert_eq!(drafted, ["b.rs"], "a file out of the tree has no draft");
        let change = |text: &str| {
            about(
                "textDocument/didChange",
                &named("b.rs"),
                &json!({"contentChanges": [{"text": text}]}),
            )
        };
        let said = ["copied code (identical): also at a.rs:1-4"];
        assert_eq!(told(&mut server, &change(COPY)), said);
        assert_eq!(told(&mut server, &change("x();\n")), Vec::<String>::new());
        assert_eq!(told(&mut server, &change(COPY)), said);
        let kept = ["copied code (identical): also at b.rs:1-4"];
        assert_eq!(
            told(&mut server, &about(OPENS, &named("a.rs"), &json!({}))),
            kept,
            "every draft counts"
        );
    }

    #[test]
    fn an_action_opens_each_other_place_of_a_copy_that_the_range_meets() {
        let first = format!("one();\n{COPY}");
        let mut server = held(&[("a.rs", first.as_str()), THREE[1], THREE[2]]);
        let file = named("a.rs");
        let both = ["Open the copy at b.rs:1-4", "Open the copy at c.rs:1-4"];
        for (start, end, opened) in [
            (0, 1, &both[..]),
            (2, 2, &both),
            (4, 9, &both),
            (0, 0, &[]),
            (5, 9, &[]),
        ] {
            let actions = json!(server.said(&file, Asked::Actions(start, end)));
            assert_eq!(listed(Some(actions), "", "/title"), opened, "{start}-{end}");
        }
        for (range, opened) in [(lines(0, 1), &both[..]), (lines(5, 9), &[])] {
            let asked = server.replied(&about(
                "textDocument/codeAction",
                &file,
                &json!({"range": range}),
            ));
            assert_eq!(
                listed(asked, "/result", "/title"),
                opened,
                "the request names the lines"
            );
        }
        let all = server.replied(&about("textDocument/codeAction", &file, &json!({})));
        let action = all.as_ref().and_then(|all| all.pointer("/result/1"));
        let place = json!({"uri": named("c.rs"), "range": lines(0, 4)});
        let command = json!({"title": both[1], "command": "chock.open", "arguments": [place]});
        assert_eq!(
            action.and_then(|action| action.get("command")),
            Some(&command)
        );
        assert_eq!(
            action.and_then(|action| action.get("kind")),
            Some(&json!("quickfix"))
        );
        let diagnostic = action.and_then(|action| action.pointer("/diagnostics/0/message"));
        assert_eq!(
            diagnostic,
            Some(&json!(
                "copied code (identical): also at b.rs:1-4 and 1 more"
            ))
        );
    }

    #[test]
    fn a_lens_above_each_copy_opens_the_next_place() {
        let mut server = held(&THREE);
        let lens = |next: &str| {
            let at = json!({"line": 0, "character": 0});
            let title = format!("copied code (identical), 3 places: open {next}:1-4");
            let place = json!({"uri": named(next), "range": lines(0, 4)});
            let command = json!({"title": title, "command": "chock.open", "arguments": [place]});
            vec![json!({"range": {"start": at, "end": at}, "command": command})]
        };
        assert_eq!(server.said(&named("b.rs"), Asked::Lenses), lens("c.rs"));
        assert_eq!(
            server.said(&named("c.rs"), Asked::Lenses),
            lens("a.rs"),
            "after the last place comes the first"
        );
        let asked = server.replied(&about("textDocument/codeLens", &named("a.rs"), &json!({})));
        assert_eq!(asked, Some(answer(9, &json!(lens("b.rs")))));
    }

    #[test]
    fn the_open_command_asks_an_editor_that_can_to_show_the_place() {
        let mut server = rooted(Path::new("/a"));
        let place = json!({"uri": "file:///a/b.rs", "range": lines(1, 2)});
        let run = |command: &str, place: &Value| json!({"command": command, "arguments": [place]});
        let starts = |able: bool| {
            let window = json!({"window": {"showDocument": {"support": able}}});
            json!({"id": 1, "method": "initialize", "params": {"capabilities": window}})
        };
        let cannot = Err((
            FAILED,
            "the editor cannot open a document that chock names".to_string(),
        ));
        assert_eq!(server.opened(&run(OPEN, &place)), cannot);
        server.replied(&starts(false));
        assert_eq!(server.opened(&run(OPEN, &place)), cannot);
        server.replied(&starts(true));
        assert_eq!(server.opened(&run(OPEN, &place)), Ok(Value::Null));
        let bare = json!({"uri": "file:///a/c.rs"});
        let ran =
            json!({"id": 8, "method": "workspace/executeCommand", "params": run(OPEN, &bare)});
        assert_eq!(server.replied(&ran), Some(answer(8, &Value::Null)));
        let request = |id: &str, params: Value| json!({"jsonrpc": "2.0", "id": id, "method": "window/showDocument", "params": params});
        let selected =
            json!({"uri": "file:///a/b.rs", "takeFocus": true, "selection": lines(1, 2)});
        let expected = [
            request("chock-1", selected),
            request(
                "chock-2",
                json!({"uri": "file:///a/c.rs", "takeFocus": true}),
            ),
        ];
        assert_eq!(server.asks, expected);
        let wrong = |named: &str| {
            Err((
                WRONG_WORDS,
                format!("chock has no command `{named}` with a place"),
            ))
        };
        assert_eq!(
            server.opened(&run("chock.close", &place)),
            wrong("chock.close")
        );
        assert_eq!(server.opened(&run(OPEN, &json!({"uri": 3}))), wrong(OPEN));
        assert_eq!(server.opened(&json!({})), wrong(""));
        assert_eq!(server.asks, expected, "a refused command asks for nothing");
    }

    #[test]
    #[cfg_attr(all(miri, windows), ignore = "Miri cannot make a directory on Windows")]
    fn the_tree_is_read_at_the_first_need_and_again_after_a_save_or_a_close() {
        let before = [("a.rs", COPY), ("b.rs", "let b = 2;\n")];
        let root = testdir::tree("lsp-reads", &before);
        let mut server = rooted(&root);
        let (kept, typed) = (uri(&root.join("a.rs")), uri(&root.join("b.rs")));
        let opened = json!({"textDocument": {"uri": typed, "text": COPY}});
        let said = ["copied code (identical): also at a.rs:1-4"];
        assert_eq!(
            told(&mut server, &about(OPENS, &typed, &opened)),
            said,
            "the draft and the disk"
        );
        std::fs::write(root.join("c.rs"), COPY).unwrap();
        let change = about(
            "textDocument/didChange",
            &typed,
            &json!({"contentChanges": [{"text": COPY}]}),
        );
        assert_eq!(
            told(&mut server, &change),
            said,
            "a change reads nothing from the disk"
        );
        let three = ["copied code (identical): also at c.rs:1-4 and 1 more"];
        let notice =
            |server: &mut Server, method: &str| told(server, &about(method, &typed, &json!({})));
        let saved = notice(&mut server, "textDocument/didSave");
        assert_eq!(
            saved, three,
            "a save reads the disk again and keeps the draft"
        );
        let closed = server.replied(&about("textDocument/didClose", &typed, &json!({})));
        let cleared = json!({"uri": typed, "diagnostics": []});
        let wanted = json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": cleared});
        assert_eq!(closed, Some(wanted), "a close clears what the file showed");
        assert_eq!(server.drafts, BTreeMap::new());
        let alone = ["copied code (identical): also at c.rs:1-4"];
        assert_eq!(
            told(&mut server, &about(OPENS, &kept, &json!({}))),
            alone,
            "a closed file is its disk text"
        );
        server.root = root.join("none");
        server.tree = None;
        let lost = about(OPENS, &uri(&root.join("none/a.rs")), &json!({}));
        assert_eq!(
            told(&mut server, &lost),
            Vec::<String>::new(),
            "a tree that cannot be read has none"
        );
    }
}
