//! One language server: the program, and the JSON-RPC conversation with it.
//!
//! Messages go both ways as `Content-Length: N\r\n\r\n` and N bytes of JSON.
//! Output arrives in pieces of any size, so [`Server::read`] keeps what's
//! left until a whole message is there. Each request has an id and a
//! [`Pending`] saying what its answer is for; messages sent before the
//! server has answered `initialize` wait in a queue.

use std::collections::{BTreeMap, HashMap};

use serde_json::{Value, json};

use crate::arrow::plugin::process::{self, Command};

/// What a request's answer is for.
pub enum Pending {
    Initialize,
    Definition,
    References,
    Hover,
    /// Completion, replacing characters `start..end` (the word typed so far).
    Completion { start: usize, end: usize },
    CodeActions,
    DocumentSymbols,
    WorkspaceSymbols,
    Rename,
    Format,
    InlayHints(String),
    Highlights(String),
    /// Code lenses for this document.
    CodeLens(String),
    /// `codeLens/resolve` for lens `index` of a document, from request
    /// `generation` (answers for older requests are dropped).
    CodeLensResolve { uri: String, index: usize, generation: u64 },
    Signature,
    /// An answer nothing waits for.
    Ignore,
}

/// A server, as the configuration describes it.
#[derive(Clone, Debug, PartialEq)]
pub struct ServerConfig {
    pub command: String,
    pub args: Vec<String>,
    /// File extensions it's for, without the dot.
    pub extensions: Vec<String>,
    /// The LSP language id of its files ("rust").
    pub language_id: String,
    /// Answers to `workspace/configuration`, by section.
    pub settings: Value,
    pub initialization_options: Value,
}

impl ServerConfig {
    /// From the configuration's JSON. `None` if it names no command.
    pub fn parse(name: &str, value: &Value) -> Option<Self> {
        let strings = |key: &str| -> Vec<String> {
            value[key].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect()
        };
        let command = value["command"].as_str()?.to_string();
        let extensions = strings("extensions");
        Some(Self {
            command,
            args: strings("args"),
            extensions: if extensions.is_empty() { vec![name.to_string()] } else { extensions },
            language_id: value["language_id"].as_str().unwrap_or(name).to_string(),
            settings: value["settings"].clone(),
            initialization_options: value["initialization_options"].clone(),
        })
    }

    /// rust-analyzer, the default.
    pub fn rust() -> Self {
        Self {
            command: "rust-analyzer".to_string(),
            args: Vec::new(),
            extensions: vec!["rs".to_string()],
            language_id: "rust".to_string(),
            settings: Value::Null,
            initialization_options: Value::Null,
        }
    }
}

pub struct Server {
    /// The configuration's name for it ("rust").
    pub name: String,
    pub config: ServerConfig,
    pub process: u32,
    out: Vec<u8>,
    next_id: i64,
    pub pending: HashMap<i64, Pending>,
    /// It has answered `initialize`.
    pub ready: bool,
    queue: Vec<Value>,
    pub capabilities: Value,
    /// Columns are UTF-16 units (the server didn't take `utf-32`).
    pub utf16: bool,
    /// Documents it has open: version, and a hash of the text last sent.
    pub open: HashMap<String, (i64, u64)>,
    /// Work in progress, by token: what it says.
    pub progress: BTreeMap<String, String>,
}

impl Server {
    /// Start the program and ask it to `initialize`, for the project at
    /// `root` (a `file://` URI).
    pub fn start(name: &str, config: &ServerConfig, root: &str) -> Result<Self, String> {
        let command = Command {
            program: config.command.clone(),
            args: config.args.clone(),
            cwd: None,
            env: Vec::new(),
        };
        let process = process::spawn(&command)?;
        let mut server = Self {
            name: name.to_string(),
            config: config.clone(),
            process,
            out: Vec::new(),
            next_id: 0,
            pending: HashMap::new(),
            ready: false,
            queue: Vec::new(),
            capabilities: Value::Null,
            utf16: true,
            open: HashMap::new(),
            progress: BTreeMap::new(),
        };
        let folder_name = root.rsplit('/').next().unwrap_or("project");
        let params = json!({
            "processId": null,
            "clientInfo": {"name": "arrow"},
            "rootUri": root,
            "workspaceFolders": [{"uri": root, "name": folder_name}],
            "initializationOptions": config.initialization_options,
            "capabilities": capabilities(),
        });
        let id = server.next();
        server.pending.insert(id, Pending::Initialize);
        server.write(&json!({"jsonrpc": "2.0", "id": id, "method": "initialize", "params": params}));
        Ok(server)
    }

    fn next(&mut self) -> i64 {
        self.next_id += 1;
        self.next_id
    }

    fn write(&self, message: &Value) {
        let body = message.to_string();
        let framed = format!("Content-Length: {}\r\n\r\n{body}", body.len());
        let _ = process::write(self.process, framed.as_bytes());
    }

    /// Send now if it's ready, otherwise once it is.
    fn send(&mut self, message: Value) {
        if self.ready {
            self.write(&message);
        } else {
            self.queue.push(message);
        }
    }

    pub fn notify(&mut self, method: &str, params: Value) {
        self.send(json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    pub fn request(&mut self, method: &str, params: Value, pending: Pending) {
        let id = self.next();
        self.pending.insert(id, pending);
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
    }

    /// Answer a request the server made.
    pub fn reply(&mut self, id: Value, result: Value) {
        self.write(&json!({"jsonrpc": "2.0", "id": id, "result": result}));
    }

    pub fn reply_error(&mut self, id: Value, message: &str) {
        self.write(&json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": message}}));
    }

    /// The answer to `initialize` came: it's ready.
    pub fn initialized(&mut self, result: &Value) {
        self.capabilities = result["capabilities"].clone();
        self.utf16 = self.capabilities["positionEncoding"].as_str() != Some("utf-32");
        self.ready = true;
        self.write(&json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}));
        if !self.config.settings.is_null() {
            let settings = json!({"settings": self.config.settings});
            self.write(&json!({"jsonrpc": "2.0", "method": "workspace/didChangeConfiguration", "params": settings}));
        }
        for message in std::mem::take(&mut self.queue) {
            self.write(&message);
        }
    }

    /// Whether the server offers a feature (`hoverProvider`, say).
    pub fn has(&self, capability: &str) -> bool {
        let value = &self.capabilities[capability];
        !value.is_null() && value != &Value::Bool(false)
    }

    /// The messages complete once `data` is added.
    pub fn read(&mut self, data: &[u8]) -> Vec<Value> {
        self.out.extend_from_slice(data);
        let mut messages = Vec::new();
        loop {
            let Some(header_end) = find(&self.out, b"\r\n\r\n") else {
                break;
            };
            let header = String::from_utf8_lossy(&self.out[..header_end]).to_string();
            let length = header
                .lines()
                .find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length:").map(|n| n.trim().parse::<usize>()))
                .and_then(Result::ok);
            let Some(length) = length else {
                // Not a header: skip to after it and carry on.
                self.out.drain(..header_end + 4);
                continue;
            };
            let body_start = header_end + 4;
            if self.out.len() < body_start + length {
                break;
            }
            let body: Vec<u8> = self.out.drain(..body_start + length).skip(body_start).collect();
            if let Ok(message) = serde_json::from_slice(&body) {
                messages.push(message);
            }
        }
        messages
    }

    /// The answer to `workspace/configuration`: each section asked for.
    pub fn configuration(&self, params: &Value) -> Value {
        let items = params["items"].as_array().cloned().unwrap_or_default();
        let answers = items
            .iter()
            .map(|item| {
                let mut value = &self.config.settings;
                for part in item["section"].as_str().unwrap_or_default().split('.').filter(|p| !p.is_empty()) {
                    value = &value[part];
                }
                value.clone()
            })
            .collect();
        Value::Array(answers)
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}

/// What Arrow can do with a server's answers.
fn capabilities() -> Value {
    json!({
        "general": {"positionEncodings": ["utf-32", "utf-16"]},
        "window": {"workDoneProgress": true},
        "workspace": {
            "applyEdit": true,
            "configuration": true,
            "workspaceFolders": true,
            "symbol": {},
            "workspaceEdit": {"documentChanges": true},
            "codeLens": {"refreshSupport": true},
            "executeCommand": {},
        },
        "textDocument": {
            "synchronization": {"didSave": true},
            "publishDiagnostics": {},
            "hover": {"contentFormat": ["markdown", "plaintext"]},
            "completion": {"completionItem": {"snippetSupport": true, "documentationFormat": ["markdown", "plaintext"]}},
            "signatureHelp": {"signatureInformation": {"parameterInformation": {"labelOffsetSupport": true}}},
            "definition": {},
            "references": {},
            "documentHighlight": {},
            "documentSymbol": {"hierarchicalDocumentSymbolSupport": true},
            "codeAction": {"codeActionLiteralSupport": {"codeActionKind": {"valueSet": [
                "", "quickfix", "refactor", "refactor.extract", "refactor.inline", "refactor.rewrite", "source",
                "source.organizeImports",
            ]}}},
            "formatting": {},
            "rename": {},
            "inlayHint": {},
            "codeLens": {},
        },
        // rust-analyzer only offers lenses whose commands the client says it
        // can carry out (see `features::run_lens`).
        "experimental": {
            "commands": {"commands": [
                "rust-analyzer.runSingle", "rust-analyzer.showReferences", "rust-analyzer.gotoLocation",
            ]},
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configuration_sections_are_looked_up() {
        let mut config = ServerConfig::rust();
        config.settings = json!({"rust-analyzer": {"check": {"command": "clippy"}}});
        let server = Server {
            name: "rust".into(),
            config,
            process: 0,
            out: Vec::new(),
            next_id: 0,
            pending: HashMap::new(),
            ready: true,
            queue: Vec::new(),
            capabilities: Value::Null,
            utf16: false,
            open: HashMap::new(),
            progress: BTreeMap::new(),
        };
        let asked = json!({"items": [{"section": "rust-analyzer"}, {"section": "rust-analyzer.check"}, {"section": "other"}]});
        assert_eq!(
            server.configuration(&asked),
            json!([{"check": {"command": "clippy"}}, {"command": "clippy"}, null])
        );
    }

    #[test]
    fn messages_are_split_however_they_arrive() {
        let mut server = Server {
            name: "x".into(),
            config: ServerConfig::rust(),
            process: 0,
            out: Vec::new(),
            next_id: 0,
            pending: HashMap::new(),
            ready: true,
            queue: Vec::new(),
            capabilities: Value::Null,
            utf16: false,
            open: HashMap::new(),
            progress: BTreeMap::new(),
        };
        let one = r#"{"jsonrpc":"2.0","id":1,"result":null}"#;
        let two = r#"{"jsonrpc":"2.0","method":"x","params":{"é":1}}"#;
        let stream = format!("Content-Length: {}\r\n\r\n{one}Content-Length: {}\r\n\r\n{two}", one.len(), two.len());
        let (a, b) = stream.as_bytes().split_at(30);
        assert!(server.read(a).is_empty(), "not a whole message yet");
        let messages = server.read(b);
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[1]["params"]["é"], 1);
    }
}
