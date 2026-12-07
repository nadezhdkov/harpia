//! The language server (`harpia lsp`), driven the way an editor drives it: JSON-RPC messages with
//! `Content-Length` headers on its stdin and stdout.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

use harpia::driver::WorkDir;
use serde_json::{Value, json};

struct Client {
    child: Child,
    stdin: ChildStdin,
    messages: Receiver<Value>,
    next_id: i64,
}

impl Client {
    fn start() -> Client {
        let mut child = Command::new(env!("CARGO_BIN_EXE_harpia"))
            .arg("lsp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let (sender, messages) = mpsc::channel();
        thread::spawn(move || {
            loop {
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    if stdout.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    let line = line.trim_end();
                    if line.is_empty() {
                        break;
                    }
                    if let Some(value) = line.strip_prefix("Content-Length: ") {
                        length = value.parse().unwrap();
                    }
                }
                let mut body = vec![0; length];
                if stdout.read_exact(&mut body).is_err() {
                    return;
                }
                if sender.send(serde_json::from_slice(&body).unwrap()).is_err() {
                    return;
                }
            }
        });
        Client {
            child,
            stdin,
            messages,
            next_id: 0,
        }
    }

    fn send(&mut self, message: Value) {
        let body = message.to_string();
        write!(self.stdin, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        self.stdin.flush().unwrap();
    }

    fn notify(&mut self, method: &str, params: Value) {
        self.send(json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    /// Sends a request and returns the whole response, skipping the notifications that come before it.
    fn request_raw(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        loop {
            let message = self.next_message();
            if message["id"] == json!(id) {
                return message;
            }
        }
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.request_raw(method, params)["result"].clone()
    }

    fn next_message(&mut self) -> Value {
        self.messages
            .recv_timeout(Duration::from_secs(20))
            .expect("the server did not answer")
    }

    /// The errors published for `uri`, waiting for the next publication for it.
    fn diagnostics(&mut self, uri: &str) -> Vec<Value> {
        loop {
            let message = self.next_message();
            if message["method"] == "textDocument/publishDiagnostics"
                && message["params"]["uri"] == uri
            {
                return message["params"]["diagnostics"].as_array().unwrap().clone();
            }
        }
    }

    fn initialize(&mut self) -> Value {
        let result = self.request(
            "initialize",
            json!({"processId": null, "rootUri": null, "capabilities": {}}),
        );
        self.notify("initialized", json!({}));
        result
    }

    fn open(&mut self, uri: &str, text: &str) {
        self.notify(
            "textDocument/didOpen",
            json!({"textDocument": {"uri": uri, "languageId": "harpia", "version": 1, "text": text}}),
        );
    }

    fn change(&mut self, uri: &str, text: &str) {
        self.notify(
            "textDocument/didChange",
            json!({"textDocument": {"uri": uri, "version": 2}, "contentChanges": [{"text": text}]}),
        );
    }

    fn at(&mut self, method: &str, uri: &str, line: u32, character: u32) -> Value {
        self.request(
            method,
            json!({"textDocument": {"uri": uri}, "position": {"line": line, "character": character}}),
        )
    }

    fn finish(mut self) -> i32 {
        self.request("shutdown", Value::Null);
        self.notify("exit", Value::Null);
        self.child.wait().unwrap().code().unwrap()
    }
}

fn uri(path: &Path) -> String {
    harpia::lsp::uri_of(path)
}

fn folder() -> (WorkDir, PathBuf) {
    let work = WorkDir::new()
        .ok()
        .expect("cannot create a temporary directory");
    let path = work.path.canonicalize().unwrap();
    (work, path)
}

const PROGRAM: &str = "fn add(a: int, b: int) -> int {\n    return a + b\n}\n\nfn main() {\n    let total = add(1, 2)\n    print(total)\n}\n";

#[test]
fn it_says_what_it_can_do() {
    let mut client = Client::start();
    let result = client.initialize();
    assert_eq!(result["capabilities"]["hoverProvider"], json!(true));
    assert_eq!(result["capabilities"]["definitionProvider"], json!(true));
    assert_eq!(
        result["capabilities"]["documentFormattingProvider"],
        json!(true)
    );
    assert_eq!(
        result["capabilities"]["completionProvider"]["triggerCharacters"],
        json!(["."])
    );
    assert_eq!(
        result["capabilities"]["textDocumentSync"]["change"],
        json!(1)
    );
    assert_eq!(client.finish(), 0);
}

#[test]
fn errors_come_as_the_file_is_typed_and_go_when_it_is_fixed() {
    let (_work, dir) = folder();
    let file = dir.join("a.hp");
    fs::write(&file, "").unwrap();
    let uri = uri(&file);
    let mut client = Client::start();
    client.initialize();

    client.open(&uri, "fn main() {\n    let x: string = 1 + 2\n}\n");
    let errors = client.diagnostics(&uri);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0]["code"], "E0202");
    assert_eq!(errors[0]["severity"], 1);
    assert_eq!(errors[0]["source"], "harpia");
    assert_eq!(
        errors[0]["range"]["start"],
        json!({"line": 1, "character": 20})
    );
    assert!(errors[0]["message"].as_str().unwrap().contains("`string`"));

    // A file with no `main` is not a mistake while it is typed.
    client.change(&uri, "fn add(a: int) -> int = a\n");
    assert!(client.diagnostics(&uri).is_empty());

    // A syntax error has a place too.
    client.change(&uri, "fn main() {\n    let x = \n}\n");
    let errors = client.diagnostics(&uri);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0]["range"]["start"]["line"], 2);
    assert_eq!(client.finish(), 0);
}

#[test]
fn hover_says_the_type_of_a_variable_and_the_signature_of_a_function() {
    let (_work, dir) = folder();
    let file = dir.join("a.hp");
    fs::write(&file, PROGRAM).unwrap();
    let uri = uri(&file);
    let mut client = Client::start();
    client.initialize();
    client.open(&uri, PROGRAM);
    client.diagnostics(&uri);

    // `total` in `print(total)`, and where it is declared.
    let hover = client.at("textDocument/hover", &uri, 6, 11);
    assert_eq!(hover["contents"]["value"], "```harpia\nlet total: int\n```");
    assert_eq!(hover["range"]["start"], json!({"line": 6, "character": 10}));
    let def = client.at("textDocument/definition", &uri, 6, 11);
    assert_eq!(def["uri"], json!(uri));
    assert_eq!(def["range"]["start"], json!({"line": 5, "character": 8}));

    // A parameter, in the body of the function.
    let hover = client.at("textDocument/hover", &uri, 1, 11);
    assert_eq!(hover["contents"]["value"], "```harpia\nparam a: int\n```");

    // `add` in the call: its signature, and the function it is.
    let hover = client.at("textDocument/hover", &uri, 5, 17);
    assert_eq!(
        hover["contents"]["value"],
        "```harpia\nfn add(a: int, b: int) -> int\n```"
    );
    let def = client.at("textDocument/definition", &uri, 5, 17);
    assert_eq!(def["range"]["start"], json!({"line": 0, "character": 3}));
    assert_eq!(def["range"]["end"], json!({"line": 0, "character": 6}));

    // Nothing to say about a keyword, a number or a place with no code.
    assert_eq!(client.at("textDocument/hover", &uri, 4, 1), Value::Null);
    assert_eq!(client.at("textDocument/hover", &uri, 5, 22), Value::Null);
    assert_eq!(
        client.at("textDocument/definition", &uri, 40, 0),
        Value::Null
    );
    assert_eq!(client.finish(), 0);
}

#[test]
fn a_variable_keeps_its_type_when_the_file_has_errors() {
    let (_work, dir) = folder();
    let file = dir.join("a.hp");
    fs::write(&file, "").unwrap();
    let uri = uri(&file);
    let mut client = Client::start();
    client.initialize();
    let text = "fn main() {\n    let name = \"ana\"\n    let n: int = name\n    print(name)\n}\n";
    client.open(&uri, text);
    assert_eq!(client.diagnostics(&uri).len(), 1);
    let hover = client.at("textDocument/hover", &uri, 3, 11);
    assert_eq!(
        hover["contents"]["value"],
        "```harpia\nlet name: string\n```"
    );
    assert_eq!(client.finish(), 0);
}

#[test]
fn columns_count_utf16_units() {
    let (_work, dir) = folder();
    let file = dir.join("a.hp");
    fs::write(&file, "").unwrap();
    let uri = uri(&file);
    let mut client = Client::start();
    client.initialize();
    // The emoji is two UTF-16 units and four bytes: `value` starts at column 22 (24 if bytes were counted).
    let text = "fn main() {\n    let s = \"😀\"; let value = 1\n    print(value)\n}\n";
    client.open(&uri, text);
    client.diagnostics(&uri);
    let hover = client.at("textDocument/hover", &uri, 2, 11);
    assert_eq!(hover["contents"]["value"], "```harpia\nlet value: int\n```");
    let def = client.at("textDocument/definition", &uri, 2, 11);
    assert_eq!(def["range"]["start"], json!({"line": 1, "character": 22}));
    assert_eq!(client.finish(), 0);
}

fn project() -> (WorkDir, PathBuf) {
    let (work, dir) = folder();
    let root = dir.join("demo");
    fs::create_dir_all(root.join("api")).unwrap();
    fs::write(
        root.join("harpia.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    fs::write(
        root.join("api").join("client.hp"),
        "pub fn fetch(id: int) -> string = \"item {id}\"\n\npub struct Item {\n    id: int\n}\n",
    )
    .unwrap();
    fs::write(
        root.join("main.hp"),
        "import ./api\n\nfn main() {\n    print(api.fetch(3))\n}\n",
    )
    .unwrap();
    (work, root)
}

#[test]
fn it_follows_imports_in_a_project() {
    let (_work, root) = project();
    let main = root.join("main.hp");
    let client_file = root.join("api").join("client.hp");
    let main_uri = uri(&main);
    let mut client = Client::start();
    client.initialize();
    client.open(&main_uri, &fs::read_to_string(&main).unwrap());
    assert!(client.diagnostics(&main_uri).is_empty());

    // `api.fetch`: the signature, and the file it is in.
    let hover = client.at("textDocument/hover", &main_uri, 3, 15);
    assert_eq!(
        hover["contents"]["value"],
        "```harpia\nfn fetch(id: int) -> string\n```"
    );
    let def = client.at("textDocument/definition", &main_uri, 3, 15);
    assert_eq!(def["uri"], json!(uri(&client_file)));
    assert_eq!(def["range"]["start"], json!({"line": 0, "character": 7}));

    // An error in the module is published for the module's file, from the text open in the editor.
    let client_uri = uri(&client_file);
    client.open(
        &client_uri,
        "pub fn fetch(id: int) -> string = id\n\npub struct Item {\n    id: int\n}\n",
    );
    let errors = client.diagnostics(&client_uri);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0]["code"], "E0202");
    assert_eq!(
        errors[0]["range"]["start"],
        json!({"line": 0, "character": 34})
    );

    // Fixed again: the error goes from the module's file.
    client.change(&client_uri, "pub fn fetch(id: int) -> string = \"{id}\"\n");
    assert!(client.diagnostics(&client_uri).is_empty());
    assert_eq!(client.finish(), 0);
}

#[test]
fn an_import_that_is_not_found_is_an_error_at_the_import() {
    let (_work, root) = project();
    let main = root.join("main.hp");
    let main_uri = uri(&main);
    let mut client = Client::start();
    client.initialize();
    client.open(
        &main_uri,
        "import ./api\nimport ./nothing\n\nfn main() {}\n",
    );
    let errors = client.diagnostics(&main_uri);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0]["code"], "E0259");
    assert_eq!(errors[0]["range"]["start"]["line"], 1);
    assert_eq!(client.finish(), 0);
}

#[test]
fn closing_a_file_clears_its_errors() {
    let (_work, dir) = folder();
    let file = dir.join("a.hp");
    fs::write(&file, "").unwrap();
    let uri = uri(&file);
    let mut client = Client::start();
    client.initialize();
    client.open(&uri, "fn main() {\n    let x: int = \"a\"\n}\n");
    assert_eq!(client.diagnostics(&uri).len(), 1);
    client.notify(
        "textDocument/didClose",
        json!({"textDocument": {"uri": uri}}),
    );
    assert!(client.diagnostics(&uri).is_empty());
    // A closed file has nothing to say.
    assert_eq!(client.at("textDocument/hover", &uri, 1, 8), Value::Null);
    assert_eq!(client.finish(), 0);
}

#[test]
fn what_it_does_not_know_is_an_error_not_a_crash() {
    let mut client = Client::start();
    client.initialize();
    let response = client.request_raw("textDocument/rename", json!({}));
    assert_eq!(response["error"]["code"], json!(-32601));
    // A notification it does not know is ignored, and a request with bad parameters has no answer, not a crash.
    client.notify("$/setTrace", json!({"value": "off"}));
    assert_eq!(client.request("textDocument/hover", json!({})), Value::Null);
    assert_eq!(client.finish(), 0);
}

#[test]
fn exit_without_shutdown_is_a_failure() {
    let mut client = Client::start();
    client.initialize();
    client.notify("exit", Value::Null);
    assert_eq!(client.child.wait().unwrap().code(), Some(1));
}

/// Half-typed code is what the server sees most: whatever prefix of a program it is given, analysing it and asking
/// about any place in it must not panic or hang.
#[test]
fn analysis_survives_every_truncation() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/modules");
    for case in ["scopes", "basic", "err_access"] {
        let path = root.join(case).join("main.hp");
        let text = fs::read_to_string(&path).unwrap();
        for (end, _) in text.char_indices() {
            let analysis = harpia::lsp::Analysis::new(
                &path.display().to_string(),
                text[..end].to_string(),
                Default::default(),
            );
            let _ = analysis.find(end);
            let _ = analysis.find(end / 2);
            let _ = analysis.find(end.saturating_sub(1));
        }
    }
}

#[test]
fn every_place_of_a_program_can_be_asked_about() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/modules/scopes/main.hp");
    let text = fs::read_to_string(&path).unwrap();
    let analysis = harpia::lsp::Analysis::new(
        &path.display().to_string(),
        text.clone(),
        Default::default(),
    );
    let mut found = 0;
    for offset in 0..=text.len() {
        if analysis.find(offset).is_some() {
            found += 1;
        }
    }
    assert!(found > 20, "only {found} places have something to show");
}

const TYPES: &str = "struct Point {
    x: int
    y: int

    fn norm() -> int = self.x + self.y
}

enum Shape {
    Circle(radius: float)
    Square(side: float)
}

fn helper() -> int = 1

fn main() {
    let p = Point(x: 1, y: 2)
    let s = Shape.Circle(radius: 1.0)
    print(p.x)
    print(p.norm())
    if true {
        let inner = 1
        print(inner)
    }
    let after = 2
    print(after)
    let _ = s
}
";

fn labels(result: &Value) -> Vec<String> {
    result["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["label"].as_str().unwrap().to_string())
        .collect()
}

/// Opens `text` and asks for completion at the first `|` of it, which is taken out.
fn complete(client: &mut Client, uri: &str, text: &str) -> Value {
    let at = text.find('|').unwrap();
    let before = &text[..at];
    let line = before.matches('\n').count() as u32;
    let character = before
        .rsplit('\n')
        .next()
        .unwrap()
        .chars()
        .map(|c| c.len_utf16())
        .sum::<usize>() as u32;
    client.open(uri, &text.replacen('|', "", 1));
    client.diagnostics(uri);
    client.at("textDocument/completion", uri, line, character)
}

fn file_in(dir: &Path) -> String {
    let file = dir.join("a.hp");
    fs::write(&file, "").unwrap();
    uri(&file)
}

#[test]
fn it_completes_the_fields_and_methods_of_a_value() {
    let (_work, dir) = folder();
    let uri = file_in(&dir);
    let mut client = Client::start();
    client.initialize();
    // Nothing typed after the dot, and a name started: both give the members of `Point`.
    for call in ["print(p.|)", "print(p.no|)"] {
        let text = TYPES.replace("print(p.x)", call);
        let labels = labels(&complete(&mut client, &uri, &text));
        assert_eq!(labels, ["norm", "x", "y"], "{call}");
    }
    let result = complete(
        &mut client,
        &uri,
        &TYPES.replace("print(p.x)", "print(p.|)"),
    );
    let norm = result["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["label"] == "norm")
        .unwrap();
    assert_eq!(norm["detail"], "fn norm() -> int");
    assert_eq!(norm["kind"], 2);
    let x = result["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["label"] == "x")
        .unwrap();
    assert_eq!(x["detail"], "x: int");
    assert_eq!(x["kind"], 5);
    assert_eq!(client.finish(), 0);
}

#[test]
fn it_completes_the_variants_of_an_enum() {
    let (_work, dir) = folder();
    let uri = file_in(&dir);
    let mut client = Client::start();
    client.initialize();
    let text = TYPES.replace("print(p.x)", "let t = Shape.|");
    let result = complete(&mut client, &uri, &text);
    assert_eq!(labels(&result), ["Circle", "Square"]);
    let circle = &result["items"][0];
    assert_eq!(circle["kind"], 20);
    assert_eq!(circle["detail"], "Circle(radius: float)");
    assert_eq!(client.finish(), 0);
}

#[test]
fn it_completes_the_names_in_scope() {
    let (_work, dir) = folder();
    let uri = file_in(&dir);
    let mut client = Client::start();
    client.initialize();

    // After the block: `p`, `s` and `after`, the functions and types, but not `inner`, which is gone.
    let names = labels(&complete(
        &mut client,
        &uri,
        &TYPES.replace("print(after)", "print(|)"),
    ));
    for expected in [
        "p", "s", "after", "helper", "main", "Point", "Shape", "print", "if", "return",
    ] {
        assert!(
            names.contains(&expected.to_string()),
            "{expected} is missing from {names:?}"
        );
    }
    assert!(!names.contains(&"inner".to_string()), "{names:?}");

    // Inside the block: `inner` is there, and `after`, which comes later, is not.
    let names = labels(&complete(
        &mut client,
        &uri,
        &TYPES.replace("print(inner)", "print(|)"),
    ));
    assert!(names.contains(&"inner".to_string()), "{names:?}");
    assert!(names.contains(&"p".to_string()), "{names:?}");
    assert!(!names.contains(&"after".to_string()), "{names:?}");

    // A name started.
    let names = labels(&complete(
        &mut client,
        &uri,
        &TYPES.replace("print(after)", "print(af|)"),
    ));
    assert!(names.contains(&"after".to_string()), "{names:?}");

    // In a comment or in a string there is nothing to complete.
    let text = TYPES.replace("print(after)", "// sh|");
    assert_eq!(complete(&mut client, &uri, &text), Value::Null);
    let text = TYPES.replace("print(after)", "print(\"sh|\")");
    assert_eq!(complete(&mut client, &uri, &text), Value::Null);
    assert_eq!(client.finish(), 0);
}

#[test]
fn it_completes_the_members_of_modules() {
    let (_work, root) = project();
    let main = root.join("main.hp");
    let main_uri = uri(&main);
    let mut client = Client::start();
    client.initialize();
    // A module of the project: what it declares `pub`.
    let text = "import ./api\nimport std.math\n\nfn main() {\n    api.|\n}\n";
    fs::write(&main, text.replacen('|', "", 1)).unwrap();
    let result = complete(&mut client, &main_uri, text);
    assert_eq!(labels(&result), ["Item", "fetch"]);
    let fetch = result["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["label"] == "fetch")
        .unwrap();
    assert_eq!(fetch["detail"], "fn fetch(id: int) -> string");

    // A module of the standard library.
    let text = "import std.math\n\nfn main() {\n    math.s|\n}\n";
    let result = complete(&mut client, &main_uri, text);
    let labels = labels(&result);
    assert!(labels.contains(&"sqrt".to_string()), "{labels:?}");
    let sqrt = result["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["label"] == "sqrt")
        .unwrap();
    assert_eq!(sqrt["detail"], "sqrt(float) -> float");

    // The names of a module are offered where the module is named.
    let text = "import ./api\n\nfn main() {\n    |\n}\n";
    let names = self::labels(&complete(&mut client, &main_uri, text));
    assert!(names.contains(&"api".to_string()), "{names:?}");
    assert_eq!(client.finish(), 0);
}

#[test]
fn hover_and_definition_know_fields_methods_and_variants() {
    let (_work, dir) = folder();
    let uri = file_in(&dir);
    let mut client = Client::start();
    client.initialize();
    client.open(&uri, TYPES);
    assert!(client.diagnostics(&uri).is_empty());

    // `x` in `print(p.x)`.
    let hover = client.at("textDocument/hover", &uri, 17, 12);
    assert_eq!(hover["contents"]["value"], "```harpia\nx: int\n```");
    let def = client.at("textDocument/definition", &uri, 17, 12);
    assert_eq!(def["range"]["start"], json!({"line": 1, "character": 4}));

    // `norm` in `p.norm()`.
    let hover = client.at("textDocument/hover", &uri, 18, 12);
    assert_eq!(
        hover["contents"]["value"],
        "```harpia\nfn norm() -> int\n```"
    );
    let def = client.at("textDocument/definition", &uri, 18, 12);
    assert_eq!(def["range"]["start"], json!({"line": 4, "character": 7}));

    // `Circle` in `Shape.Circle(radius: 1.0)`.
    let hover = client.at("textDocument/hover", &uri, 16, 20);
    assert_eq!(
        hover["contents"]["value"],
        "```harpia\nCircle(radius: float)\n```"
    );
    let def = client.at("textDocument/definition", &uri, 16, 20);
    assert_eq!(def["range"]["start"], json!({"line": 8, "character": 4}));
    assert_eq!(client.finish(), 0);
}

#[test]
fn formatting_is_one_edit_that_formats_the_file() {
    let (_work, dir) = folder();
    let uri = file_in(&dir);
    let mut client = Client::start();
    client.initialize();
    let params =
        json!({"textDocument": {"uri": uri}, "options": {"tabSize": 4, "insertSpaces": true}});

    client.open(&uri, "fn main(){\nprint(1)\n}\n");
    client.diagnostics(&uri);
    let edits = client.request("textDocument/formatting", params.clone());
    assert_eq!(edits.as_array().unwrap().len(), 1);
    assert_eq!(edits[0]["newText"], "fn main() {\n    print(1)\n}\n");
    assert_eq!(
        edits[0]["range"]["start"],
        json!({"line": 0, "character": 0})
    );
    assert_eq!(edits[0]["range"]["end"], json!({"line": 3, "character": 0}));

    // Already formatted: nothing to change.
    client.change(&uri, "fn main() {\n    print(1)\n}\n");
    client.diagnostics(&uri);
    assert_eq!(
        client.request("textDocument/formatting", params.clone()),
        json!([])
    );

    // A file with a syntax error is left as it is.
    client.change(&uri, "fn main() {\n    let x = \n}\n");
    client.diagnostics(&uri);
    assert_eq!(
        client.request("textDocument/formatting", params),
        Value::Null
    );
    assert_eq!(client.finish(), 0);
}

#[test]
fn completion_survives_every_truncation() {
    let (_work, dir) = folder();
    let path = dir.join("a.hp");
    for (end, _) in TYPES.char_indices() {
        let text = format!("{}__w{}", &TYPES[..end], &TYPES[end..]);
        fs::write(&path, &text).unwrap();
        let analysis =
            harpia::lsp::Analysis::new(&path.display().to_string(), text, Default::default());
        let _ = analysis.complete(end);
        let _ = analysis.complete(end + 3);
        let _ = analysis.find(end);
    }
}
