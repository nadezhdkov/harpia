//! The language server: `harpia lsp` speaks the Language Server Protocol on stdin and stdout.
//!
//! It shows the errors of the program as the file is typed, the type or signature of a name on hover, and goes to
//! where a name is declared. The text of every file an editor has open is the text the program is read from; the
//! rest of the program is read from the disk. The protocol (JSON-RPC with `Content-Length` headers) is written by
//! hand on top of `serde_json`.

mod analysis;

use std::collections::{HashMap, HashSet};
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::formatter;
use crate::project::Project;
pub use analysis::Analysis;

/// Runs the server until the editor says `exit`. Returns the process exit code the protocol asks for.
pub fn run() -> i32 {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut server = Server::new(Box::new(stdout.lock()));
    let mut input = stdin.lock();
    while let Some(message) = read_message(&mut input) {
        if let Some(code) = server.handle(&message) {
            return code;
        }
    }
    // The editor went away without `exit`.
    1
}

/// Reads one message: the headers, then that many bytes of JSON. `None` at the end of the input.
fn read_message(input: &mut impl BufRead) -> Option<Value> {
    loop {
        let mut length = None;
        loop {
            let mut line = String::new();
            if input.read_line(&mut line).ok()? == 0 {
                return None;
            }
            let line = line.trim_end();
            if line.is_empty() {
                break;
            }
            if let Some((name, value)) = line.split_once(':')
                && name.eq_ignore_ascii_case("content-length")
            {
                length = value.trim().parse::<usize>().ok();
            }
        }
        let Some(length) = length else {
            // Headers with no length: not a message; look for the next one.
            continue;
        };
        let mut body = vec![0; length];
        input.read_exact(&mut body).ok()?;
        match serde_json::from_slice(&body) {
            Ok(value) => return Some(value),
            // A body that is not JSON is skipped, not fatal.
            Err(_) => continue,
        }
    }
}

struct Server {
    out: Box<dyn Write>,
    /// The files the editor has open, by real path, with their text.
    docs: HashMap<PathBuf, String>,
    /// For each open file, the analysis of the program it belongs to.
    analyses: HashMap<PathBuf, Analysis>,
    /// The files each open file's analysis has published errors for, to clear them when they are gone.
    published: HashMap<PathBuf, HashSet<String>>,
    shutdown: bool,
}

impl Server {
    fn new(out: Box<dyn Write>) -> Server {
        Server {
            out,
            docs: HashMap::new(),
            analyses: HashMap::new(),
            published: HashMap::new(),
            shutdown: false,
        }
    }

    fn send(&mut self, message: Value) {
        let body = message.to_string();
        // A write that fails means the editor is gone; the next read ends the loop.
        let _ = write!(self.out, "Content-Length: {}\r\n\r\n{body}", body.len());
        let _ = self.out.flush();
    }

    fn reply(&mut self, id: &Value, result: Value) {
        self.send(json!({"jsonrpc": "2.0", "id": id, "result": result}));
    }

    fn fail(&mut self, id: &Value, code: i64, message: &str) {
        self.send(json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}));
    }

    /// Handles one message; `Some(code)` when the server must stop.
    fn handle(&mut self, message: &Value) -> Option<i32> {
        let method = message.get("method").and_then(Value::as_str)?;
        let id = message.get("id");
        let params = message.get("params").unwrap_or(&Value::Null);
        match (method, id) {
            ("initialize", Some(id)) => {
                let result = json!({
                    "capabilities": {
                        "textDocumentSync": {"openClose": true, "change": 1, "save": {}},
                        "hoverProvider": true,
                        "definitionProvider": true,
                        "documentFormattingProvider": true,
                        "completionProvider": {"triggerCharacters": ["."]},
                    },
                    "serverInfo": {"name": "harpia", "version": env!("CARGO_PKG_VERSION")},
                });
                self.reply(id, result);
            }
            ("shutdown", Some(id)) => {
                self.shutdown = true;
                self.reply(id, Value::Null);
            }
            ("exit", _) => return Some(if self.shutdown { 0 } else { 1 }),
            ("textDocument/didOpen", None) => {
                let doc = &params["textDocument"];
                if let (Some(uri), Some(text)) = (doc["uri"].as_str(), doc["text"].as_str()) {
                    self.change(uri, text.to_string());
                }
            }
            ("textDocument/didChange", None) => {
                // The server asks for the whole text on every change, so the last one is the text.
                let text = params["contentChanges"]
                    .as_array()
                    .and_then(|changes| changes.last())
                    .and_then(|change| change["text"].as_str());
                if let (Some(uri), Some(text)) = (params["textDocument"]["uri"].as_str(), text) {
                    self.change(uri, text.to_string());
                }
            }
            ("textDocument/didSave", None) => {
                // The text may come with the save; else it is what the server already has.
                if let Some(uri) = params["textDocument"]["uri"].as_str() {
                    if let Some(text) = params["text"].as_str() {
                        self.change(uri, text.to_string());
                    } else if let Some(path) = path_of(uri)
                        && let Some(text) = self.docs.get(&path).cloned()
                    {
                        self.change(uri, text);
                    }
                }
            }
            ("textDocument/didClose", None) => {
                if let Some(uri) = params["textDocument"]["uri"].as_str() {
                    self.close(uri);
                }
            }
            ("textDocument/hover", Some(id)) => {
                let result = self.hover(params).unwrap_or(Value::Null);
                self.reply(id, result);
            }
            ("textDocument/completion", Some(id)) => {
                let result = self.completion(params).unwrap_or(Value::Null);
                self.reply(id, result);
            }
            ("textDocument/formatting", Some(id)) => {
                let result = self.formatting(params).unwrap_or(Value::Null);
                self.reply(id, result);
            }
            ("textDocument/definition", Some(id)) => {
                let result = self.definition(params).unwrap_or(Value::Null);
                self.reply(id, result);
            }
            (_, Some(id)) => {
                let text = format!("the method `{method}` is not supported");
                self.fail(id, -32601, &text);
            }
            // A notification the server does not know (`initialized`, `$/...`) is ignored.
            _ => {}
        }
        None
    }

    fn change(&mut self, uri: &str, text: String) {
        let Some(path) = path_of(uri) else { return };
        self.docs.insert(path.clone(), text);
        self.analyse(&path);
    }

    fn close(&mut self, uri: &str) {
        let Some(path) = path_of(uri) else { return };
        self.docs.remove(&path);
        self.analyses.remove(&path);
        if let Some(uris) = self.published.remove(&path) {
            for uri in uris {
                self.publish(&uri, Vec::new());
            }
        }
    }

    /// Analyses the program `path` belongs to and publishes its errors.
    fn analyse(&mut self, path: &Path) {
        let entry = self.entry_of(path);
        let analysis = self.analyse_from(&entry);
        let analysis = if entry != path && !analysis.paths().iter().any(|p| same_file(p, path)) {
            // The file is in a project but no import reaches it: it is a program of its own.
            self.analyse_from(path)
        } else {
            analysis
        };

        let mut by_file: HashMap<String, Vec<Value>> = HashMap::new();
        for file in analysis.paths() {
            by_file.entry(file).or_default();
        }
        for diagnostic in &analysis.diagnostics {
            let file = analysis.path_at(diagnostic.span.start).to_string();
            let mut message = diagnostic.message.clone();
            if let Some(help) = &diagnostic.help {
                message.push_str(&format!("\nhelp: {help}"));
            }
            by_file.entry(file).or_default().push(json!({
                "range": range_of(&analysis, diagnostic.span.start, diagnostic.span.end),
                "severity": 1,
                "code": diagnostic.code,
                "source": "harpia",
                "message": message,
            }));
        }
        let mut now = HashSet::new();
        for (file, diagnostics) in by_file {
            let uri = uri_of(Path::new(&file));
            now.insert(uri.clone());
            self.publish(&uri, diagnostics);
        }
        let before = self.published.insert(path.to_path_buf(), now.clone());
        for gone in before
            .into_iter()
            .flatten()
            .filter(|uri| !now.contains(uri))
        {
            self.publish(&gone, Vec::new());
        }
        self.analyses.insert(path.to_path_buf(), analysis);
    }

    fn analyse_from(&self, entry: &Path) -> Analysis {
        self.analyse_with(entry, None)
    }

    /// Analyses the program read from `entry`, with another text for one open file if `instead` has one.
    fn analyse_with(&self, entry: &Path, instead: Option<(&Path, &str)>) -> Analysis {
        let mut docs = self.docs.clone();
        if let Some((path, text)) = instead {
            docs.insert(path.to_path_buf(), text.to_string());
        }
        let text = match docs.get(entry) {
            Some(text) => text.clone(),
            None => std::fs::read_to_string(entry).unwrap_or_default(),
        };
        docs.remove(entry);
        Analysis::new(&entry.display().to_string(), text, docs)
    }

    /// The file a program is read from when `path` is open: the entry file of the project it is in, else itself.
    fn entry_of(&self, path: &Path) -> PathBuf {
        let Some(folder) = path.parent() else {
            return path.to_path_buf();
        };
        match Project::find(folder) {
            Ok(project)
                if project.entry().is_file() || self.docs.contains_key(&project.entry()) =>
            {
                project.entry()
            }
            _ => path.to_path_buf(),
        }
    }

    fn publish(&mut self, uri: &str, diagnostics: Vec<Value>) {
        self.send(json!({
            "jsonrpc": "2.0",
            "method": "textDocument/publishDiagnostics",
            "params": {"uri": uri, "diagnostics": diagnostics},
        }));
    }

    /// The analysis that has the file of `params`, and the offset of its position in the merged text.
    fn locate(&self, params: &Value) -> Option<(&Analysis, usize)> {
        let path = path_of(params["textDocument"]["uri"].as_str()?)?;
        let analysis = self.analyses.get(&path)?;
        let line = params["position"]["line"].as_u64()? as usize;
        let character = params["position"]["character"].as_u64()? as usize;
        let part = analysis.paths().into_iter().find(|p| same_file(p, &path))?;
        let start = analysis.start_of(&part)?;
        Some((
            analysis,
            start + offset_in(analysis.text_of(&part)?, line, character),
        ))
    }

    fn hover(&self, params: &Value) -> Option<Value> {
        let (analysis, offset) = self.locate(params)?;
        let found = analysis.find(offset)?;
        Some(json!({
            "contents": {"kind": "markdown", "value": format!("```harpia\n{}\n```", found.detail)},
            "range": range_of(analysis, found.span.start, found.span.end),
        }))
    }

    /// What can be written at the cursor. The text is analysed with a name put at the cursor when none is being
    /// typed, so `value.` and a blank place in a function are programs the checker can read.
    fn completion(&self, params: &Value) -> Option<Value> {
        let path = path_of(params["textDocument"]["uri"].as_str()?)?;
        let text = self.docs.get(&path)?;
        let line = params["position"]["line"].as_u64()? as usize;
        let character = params["position"]["character"].as_u64()? as usize;
        let offset = offset_in(text, line, character);
        let before = &text[..offset];
        if in_comment(&before[before.rfind('\n').map_or(0, |i| i + 1)..]) {
            return None;
        }
        let typing = before
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || c == '_');
        let mut patched = text.clone();
        if !typing {
            patched.insert_str(offset, "__w");
        }
        let entry = self.entry_of(&path);
        let mut analysis = self.analyse_with(&entry, Some((&path, &patched)));
        if entry != path && !analysis.paths().iter().any(|p| same_file(p, &path)) {
            analysis = self.analyse_with(&path, Some((&path, &patched)));
        }
        let part = analysis.paths().into_iter().find(|p| same_file(p, &path))?;
        let at = analysis.start_of(&part)? + offset;
        let items: Vec<Value> = analysis
            .complete(at)
            .into_iter()
            .map(|c| {
                json!({
                    "label": c.label,
                    "kind": c.kind.lsp(),
                    "detail": c.detail,
                })
            })
            .collect();
        Some(json!({"isIncomplete": false, "items": items}))
    }

    /// The edit that formats the whole file, as `harpia fmt` would; none when it is formatted or cannot be.
    fn formatting(&self, params: &Value) -> Option<Value> {
        let path = path_of(params["textDocument"]["uri"].as_str()?)?;
        let text = self.docs.get(&path)?;
        let formatted = formatter::format(text).ok()?;
        if &formatted == text {
            return Some(json!([]));
        }
        let end_line = text.matches('\n').count();
        let last = text.rfind('\n').map_or(0, |i| i + 1);
        let end_character: usize = text[last..].chars().map(char::len_utf16).sum();
        Some(json!([{
            "range": {
                "start": {"line": 0, "character": 0},
                "end": {"line": end_line, "character": end_character},
            },
            "newText": formatted,
        }]))
    }

    fn definition(&self, params: &Value) -> Option<Value> {
        let (analysis, offset) = self.locate(params)?;
        let found = analysis.find(offset)?;
        Some(json!({
            "uri": uri_of(Path::new(analysis.path_at(found.def.start))),
            "range": range_of(analysis, found.def.start, found.def.end),
        }))
    }
}

/// Whether the end of a line, up to the cursor, is inside a `//` comment.
fn in_comment(line: &str) -> bool {
    let mut in_string = false;
    let mut escaped = false;
    let mut previous = ' ';
    for c in line.chars() {
        if in_string {
            match (escaped, c) {
                (true, _) => escaped = false,
                (false, '\\') => escaped = true,
                (false, '"') => in_string = false,
                _ => {}
            }
        } else if c == '"' {
            in_string = true;
        } else if c == '/' && previous == '/' {
            return true;
        }
        previous = c;
    }
    // Inside a string, nothing is a name either.
    in_string
}

/// The LSP range of the bytes `start..end` of the merged text: lines from 0, columns in UTF-16 units.
fn range_of(analysis: &Analysis, start: usize, end: usize) -> Value {
    let (file_start, _) = analysis.part_range(start);
    let text = &analysis.file.text;
    let position = |offset: usize| {
        let offset = offset.clamp(file_start, text.len());
        let before = &text[file_start..offset];
        let line = before.matches('\n').count();
        let line_start = before.rfind('\n').map_or(0, |i| i + 1);
        let column: usize = before[line_start..].chars().map(char::len_utf16).sum();
        json!({"line": line, "character": column})
    };
    json!({"start": position(start), "end": position(end.max(start))})
}

/// The byte offset in `text` of a line and a UTF-16 column; past the end of the line is its end.
fn offset_in(text: &str, line: usize, character: usize) -> usize {
    let mut start = 0;
    for _ in 0..line {
        match text[start..].find('\n') {
            Some(i) => start += i + 1,
            None => return text.len(),
        }
    }
    let rest = &text[start..];
    let line_end = rest.find('\n').unwrap_or(rest.len());
    let mut units = 0;
    for (i, c) in rest[..line_end].char_indices() {
        if units >= character {
            return start + i;
        }
        units += c.len_utf16();
    }
    start + line_end
}

fn same_file(a: &str, b: &Path) -> bool {
    let a = Path::new(a);
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// The real path of a `file://` URI.
fn path_of(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    // `file://localhost/...` and `file:///...`
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let mut bytes = Vec::new();
    let raw = rest.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%'
            && i + 2 < raw.len()
            && let Ok(digits) = std::str::from_utf8(&raw[i + 1..i + 3])
            && let Ok(byte) = u8::from_str_radix(digits, 16)
        {
            bytes.push(byte);
            i += 3;
            continue;
        }
        bytes.push(raw[i]);
        i += 1;
    }
    let mut path = String::from_utf8(bytes).ok()?;
    // `/C:/dir/file.hp` on Windows.
    let b = path.as_bytes();
    if b.len() >= 3 && b[0] == b'/' && b[2] == b':' && b[1].is_ascii_alphabetic() {
        path.remove(0);
    }
    let path = PathBuf::from(path);
    Some(path.canonicalize().unwrap_or(path))
}

/// The `file://` URI of a path.
pub fn uri_of(path: &Path) -> String {
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let text = path.display().to_string().replace('\\', "/");
    // Windows writes a real path as `\\?\C:\dir`; the URI is `file:///C:/dir`.
    let text = text.strip_prefix("//?/").unwrap_or(&text);
    let mut uri = String::from("file://");
    if !text.starts_with('/') {
        uri.push('/');
    }
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' | b':' => {
                uri.push(byte as char)
            }
            _ => uri.push_str(&format!("%{byte:02X}")),
        }
    }
    uri
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_position_is_a_line_and_utf16_units() {
        let text = "ab\n😀x\n\nlast";
        assert_eq!(offset_in(text, 0, 0), 0);
        assert_eq!(offset_in(text, 0, 2), 2);
        assert_eq!(offset_in(text, 1, 0), 3);
        // The emoji is two units and four bytes.
        assert_eq!(offset_in(text, 1, 2), 7);
        assert_eq!(offset_in(text, 1, 3), 8);
        // Past the end of a line is its end; past the last line is the end of the text.
        assert_eq!(offset_in(text, 1, 40), 8);
        assert_eq!(offset_in(text, 2, 5), 9);
        assert_eq!(offset_in(text, 9, 0), text.len());
    }

    #[test]
    fn uris_and_paths_go_both_ways() {
        let path = path_of("file:///tmp/my%20dir/a%C3%A3.hp").unwrap();
        assert_eq!(path, PathBuf::from("/tmp/my dir/aã.hp"));
        assert_eq!(uri_of(&path), "file:///tmp/my%20dir/a%C3%A3.hp");
        assert!(path_of("http://example.com/a.hp").is_none());
        // A `%` that is not an escape is kept.
        assert_eq!(
            path_of("file:///tmp/100%").unwrap(),
            PathBuf::from("/tmp/100%")
        );
    }

    #[test]
    fn messages_are_read_by_their_length() {
        let body = r#"{"jsonrpc":"2.0","method":"exit"}"#;
        let framed = format!(
            "Content-Length: {}\r\n\r\n{body}Content-Length: 2\r\n\r\n{{}}",
            body.len()
        );
        let mut input = framed.as_bytes();
        assert_eq!(read_message(&mut input).unwrap()["method"], "exit");
        assert_eq!(read_message(&mut input).unwrap(), json!({}));
        assert!(read_message(&mut input).is_none());
    }
}
