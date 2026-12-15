//! AI assistant backends for Purple Studio.
//!
//! Three honest, working transports (pick in the panel):
//! - **OpenCode CLI**: spawns `opencode run <prompt>` (your local OpenCode
//!   installation, session, and config — output streams into chat).
//! - **MCP server (stdio)**: speaks line-delimited JSON-RPC 2.0 to any
//!   MCP server command you configure: `initialize`, `tools/list`, then
//!   `tools/call` (tool name configurable, default `chat`).
//! - **HTTP API**: OpenAI-compatible `POST {endpoint}/chat/completions`
//!   via the system `curl` (Authorization from `$OPENAI_API_KEY` if set;
//!   the key is never typed into or stored by the GUI).
//!
//! The assistant never fabricates replies: missing binaries/endpoints
//! produce explicit errors in the chat panel.

use crate::runner::UiEvent;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::Sender;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AiMode {
    OpenCode,
    Mcp,
    Http,
}

impl AiMode {
    pub fn label(&self) -> &'static str {
        match self {
            AiMode::OpenCode => "OpenCode CLI",
            AiMode::Mcp => "MCP server (stdio)",
            AiMode::Http => "HTTP API (OpenAI-compatible)",
        }
    }
    pub fn all() -> [AiMode; 3] {
        [AiMode::OpenCode, AiMode::Mcp, AiMode::Http]
    }
}

/// Spawn an MCP server process and run the JSON-RPC session on threads.
/// Returns (child, stdin_sender). Results/tool lists arrive as Ai events.
pub fn spawn_mcp_server(
    command_line: &str,
    tool_name: &str,
    tx: Sender<UiEvent>,
) -> Result<(Child, Sender<String>), String> {
    // Shell-word splitting (quotes honoured) so server paths/args with
    // spaces work; plain split_whitespace mangled them.
    let mut parts = crate::runner::shell_words(command_line).into_iter();
    let program = parts.next().ok_or("empty MCP server command")?;
    let mut cmd = Command::new(&program);
    cmd.args(parts)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("spawn MCP server {program}: {e}"))?;
    let mut stdin = child.stdin.take().ok_or("no stdin on MCP server")?;
    if let Some(err) = child.stderr.take() {
        let txe = tx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(err).lines().flatten() {
                let _ = txe.send(UiEvent::AiLine(format!("[mcp stderr] {line}")));
            }
        });
    }
    let stdout = child.stdout.take().ok_or("no stdout on MCP server")?;
    let (out_tx, out_rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        while let Ok(line) = out_rx.recv() {
            if stdin.write_all(format!("{line}\n").as_bytes()).is_err() {
                break;
            }
            let _ = stdin.flush();
        }
    });
    let tool = tool_name.to_string();
    let tx2 = tx.clone();
    std::thread::spawn(move || {
        let reader = BufReader::new(stdout);
        let mut first = true;
        for line in reader.lines() {
            let Ok(line) = line else { break };
            if first {
                first = false;
                let _ = tx2.send(UiEvent::AiLine("[mcp] server connected".into()));
            }
            handle_rpc_line(&line, &tool, &tx2);
        }
        let _ = tx2.send(UiEvent::AiDone("[mcp] server exited".into()));
    });
    // initialize handshake (id=1), then tools/list (id=2) is sent by caller
    // via mcp_send after connect; here we send initialize immediately.
    let _ = out_tx.send(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"purple-studio","version":"0.1.0"}}}"#.to_string(),
    );
    let _ = out_tx.send(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#.to_string());
    Ok((child, out_tx))
}

fn handle_rpc_line(line: &str, tool: &str, tx: &Sender<UiEvent>) {
    let Ok(value) = serde_json_lite::parse(line) else {
        // Non-JSON line from server: surface it verbatim.
        if !line.trim().is_empty() {
            let _ = tx.send(UiEvent::AiLine(line.to_string()));
        }
        return;
    };
    let id = value.get("id").and_then(|v| v.as_i64());
    match id {
        Some(1) => {
            let _ = tx.send(UiEvent::AiLine("[mcp] initialized".into()));
            // tools/list request is emitted by the caller thread through
            // the same stdin channel — see send_tools_list usage in main.
            let _ = tool;
        }
        Some(2) => {
            let tools = extract_tool_names(&value);
            let _ = tx.send(UiEvent::AiLine(format!("[mcp] tools: {}", tools.join(", "))));
        }
        _ => {
            if let Some(text) = extract_result_text(&value) {
                let _ = tx.send(UiEvent::AiDone(text));
            } else if let Some(err) = value.get("error") {
                let _ = tx.send(UiEvent::AiDone(format!("[mcp error] {err}")));
            }
        }
    }
}

pub fn tools_list_request() -> String {
    r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#.to_string()
}

pub fn tools_call_request(tool: &str, message: &str, id: i64) -> String {
    format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"method\":\"tools/call\",\"params\":{{\"name\":{},\"arguments\":{{\"message\":{}}}}}}}",
        json_str(tool),
        json_str(message)
    )
}

pub fn json_str(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn extract_tool_names(value: &serde_json_lite::Value) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(tools) = value.pointer("/result/tools").and_then(|v| v.as_array()) {
        for t in tools {
            if let Some(name) = t.get("name").and_then(|v| v.as_str()) {
                out.push(name.to_string());
            }
        }
    }
    if out.is_empty() {
        out.push("(none reported)".into());
    }
    out
}

fn extract_result_text(value: &serde_json_lite::Value) -> Option<String> {
    // result.content[] {type:"text", text:"..."} (MCP standard shape)
    if let Some(contents) = value.pointer("/result/content").and_then(|v| v.as_array()) {
        let texts: Vec<&str> = contents.iter().filter_map(|c| c.get("text").and_then(|t| t.as_str())).collect();
        if !texts.is_empty() {
            return Some(texts.join("\n"));
        }
    }
    if let Some(s) = value.pointer("/result").and_then(|v| v.as_str()) {
        return Some(s.to_string());
    }
    None
}

/// Minimal JSON value parser (objects/arrays/strings/numbers/bools/null)
/// — just enough for MCP responses without pulling serde_json.
mod serde_json_lite {
    #[derive(Debug, Clone)]
    pub enum Value {
        Null,
        Bool(bool),
        Num(f64),
        Str(String),
        Arr(Vec<Value>),
        Obj(Vec<(String, Value)>),
    }
    impl Value {
        pub fn get(&self, key: &str) -> Option<&Value> {
            match self {
                Value::Obj(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
                _ => None,
            }
        }
        pub fn as_str(&self) -> Option<&str> {
            match self {
                Value::Str(s) => Some(s),
                _ => None,
            }
        }
        pub fn as_i64(&self) -> Option<i64> {
            match self {
                Value::Num(n) => Some(*n as i64),
                _ => None,
            }
        }
        pub fn as_array(&self) -> Option<&Vec<Value>> {
            match self {
                Value::Arr(a) => Some(a),
                _ => None,
            }
        }
        pub fn pointer(&self, pointer: &str) -> Option<&Value> {
            let mut cur = self;
            for part in pointer.trim_start_matches('/').split('/').filter(|s| !s.is_empty()) {
                let key = part.replace("~1", "/").replace("~0", "~");
                cur = match cur {
                    Value::Arr(items) => items.get(key.parse::<usize>().ok()?)?,
                    other => other.get(&key)?,
                };
            }
            Some(cur)
        }
    }
    impl std::fmt::Display for Value {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match self {
                Value::Null => write!(f, "null"),
                Value::Bool(b) => write!(f, "{b}"),
                Value::Num(n) => write!(f, "{n}"),
                Value::Str(s) => write!(f, "\"{s}\""),
                Value::Arr(a) => {
                    write!(f, "[")?;
                    for (i, v) in a.iter().enumerate() {
                        if i > 0 { write!(f, ",")?; }
                        write!(f, "{v}")?;
                    }
                    write!(f, "]")
                }
                Value::Obj(pairs) => {
                    write!(f, "{{")?;
                    for (i, (k, v)) in pairs.iter().enumerate() {
                        if i > 0 { write!(f, ",")?; }
                        write!(f, "\"{k}\":{v}")?;
                    }
                    write!(f, "}}")
                }
            }
        }
    }
    pub fn parse(text: &str) -> Result<Value, ()> {
        let mut p = Parser { bytes: text.as_bytes(), pos: 0 };
        p.skip_ws();
        let v = p.value()?;
        p.skip_ws();
        if p.pos == p.bytes.len() { Ok(v) } else { Err(()) }
    }
    struct Parser<'a> {
        bytes: &'a [u8],
        pos: usize,
    }
    impl<'a> Parser<'a> {
        fn skip_ws(&mut self) {
            while self.pos < self.bytes.len() && matches!(self.bytes[self.pos], b' ' | b'\t' | b'\n' | b'\r') {
                self.pos += 1;
            }
        }
        fn peek(&self) -> Option<u8> {
            self.bytes.get(self.pos).copied()
        }
        fn value(&mut self) -> Result<Value, ()> {
            match self.peek().ok_or(())? {
                b'{' => {
                    self.pos += 1;
                    let mut pairs = Vec::new();
                    self.skip_ws();
                    if self.peek() == Some(b'}') {
                        self.pos += 1;
                        return Ok(Value::Obj(pairs));
                    }
                    loop {
                        self.skip_ws();
                        let key = match self.value()? { Value::Str(s) => s, _ => return Err(()) };
                        self.skip_ws();
                        if self.peek() != Some(b':') { return Err(()); }
                        self.pos += 1;
                        self.skip_ws();
                        let v = self.value()?;
                        pairs.push((key, v));
                        self.skip_ws();
                        match self.peek().ok_or(())? {
                            b',' => { self.pos += 1; }
                            b'}' => { self.pos += 1; break; }
                            _ => return Err(()),
                        }
                    }
                    Ok(Value::Obj(pairs))
                }
                b'[' => {
                    self.pos += 1;
                    let mut items = Vec::new();
                    self.skip_ws();
                    if self.peek() == Some(b']') {
                        self.pos += 1;
                        return Ok(Value::Arr(items));
                    }
                    loop {
                        self.skip_ws();
                        items.push(self.value()?);
                        self.skip_ws();
                        match self.peek().ok_or(())? {
                            b',' => { self.pos += 1; }
                            b']' => { self.pos += 1; break; }
                            _ => return Err(()),
                        }
                    }
                    Ok(Value::Arr(items))
                }
                b'"' => Ok(Value::Str(self.string()?)),
                b't' => { self.lit("true")?; Ok(Value::Bool(true)) }
                b'f' => { self.lit("false")?; Ok(Value::Bool(false)) }
                b'n' => { self.lit("null")?; Ok(Value::Null) }
                _ => {
                    let start = self.pos;
                    while self.pos < self.bytes.len() && matches!(self.bytes[self.pos], b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E') {
                        self.pos += 1;
                    }
                    std::str::from_utf8(&self.bytes[start..self.pos])
                        .map_err(|_| ())?
                        .parse::<f64>()
                        .map(Value::Num)
                        .map_err(|_| ())
                }
            }
        }
        fn lit(&mut self, s: &str) -> Result<(), ()> {
            if self.bytes[self.pos..].starts_with(s.as_bytes()) {
                self.pos += s.len();
                Ok(())
            } else {
                Err(())
            }
        }
        fn string(&mut self) -> Result<String, ()> {
            if self.peek() != Some(b'"') { return Err(()); }
            self.pos += 1;
            let mut out = String::new();
            while let Some(b) = self.peek() {
                self.pos += 1;
                match b {
                    b'"' => return Ok(out),
                    b'\\' => {
                        let esc = self.peek().ok_or(())?;
                        self.pos += 1;
                        match esc {
                            b'"' => out.push('"'),
                            b'\\' => out.push('\\'),
                            b'/' => out.push('/'),
                            b'n' => out.push('\n'),
                            b'r' => out.push('\r'),
                            b't' => out.push('\t'),
                            b'b' => out.push('\u{8}'),
                            b'f' => out.push('\u{c}'),
                            b'u' => {
                                let read_hex4 = |p: &Parser| -> Result<u32, ()> {
                                    let hex = p.bytes.get(p.pos..p.pos + 4).ok_or(())?;
                                    let hex = std::str::from_utf8(hex).map_err(|_| ())?;
                                    u32::from_str_radix(hex, 16).map_err(|_| ())
                                };
                                let cp = read_hex4(self)?;
                                self.pos += 4;
                                if (0xD800..0xDC00).contains(&cp) {
                                    // High surrogate: combine with a following
                                    // \uDC00..\uDFFF low surrogate if present,
                                    // instead of emitting two replacement chars.
                                    let mut combined = None;
                                    if self.bytes.get(self.pos) == Some(&b'\\')
                                        && self.bytes.get(self.pos + 1) == Some(&b'u')
                                    {
                                        let save = self.pos;
                                        self.pos += 2;
                                        if let Ok(lo) = read_hex4(self) {
                                            if (0xDC00..0xE000).contains(&lo) {
                                                combined = Some(
                                                    0x10000 + ((cp - 0xD800) << 10) + (lo - 0xDC00),
                                                );
                                                self.pos += 4;
                                            } else {
                                                self.pos = save;
                                            }
                                        } else {
                                            self.pos = save;
                                        }
                                    }
                                    out.push(
                                        combined
                                            .and_then(char::from_u32)
                                            .unwrap_or('\u{fffd}'),
                                    );
                                } else {
                                    out.push(char::from_u32(cp).unwrap_or('\u{fffd}'));
                                }
                            }
                            _ => return Err(()),
                        }
                    }
                    _ => {
                        // Consume one UTF-8 char.
                        let start = self.pos - 1;
                        let len = if b < 0x80 { 1 } else if b >= 0xF0 { 4 } else if b >= 0xE0 { 3 } else { 2 };
                        let end = (start + len).min(self.bytes.len());
                        let slice: &[u8] = &self.bytes[start..end];
                        let s = std::str::from_utf8(slice).map_err(|_| ())?;
                        out.push_str(s);
                        self.pos = start + s.len();
                    }
                }
            }
            Err(())
        }
    }
}

/// Extract choices[0].message.content from an OpenAI-compatible response.
pub fn extract_chat_content(json_text: &str) -> Option<String> {
    let value = serde_json_lite::parse(json_text).ok()?;
    value.pointer("/choices/0/message/content").and_then(|v| v.as_str()).map(|s| s.to_string())
}

pub fn chat_request_body(model: &str, history: &[(String, String)]) -> String {
    let msgs: Vec<String> = history
        .iter()
        .map(|(role, text)| format!("{{\"role\":{},\"content\":{}}}", json_str(role), json_str(text)))
        .collect();
    // Empty model: $OPENAI_MODEL if set, else the documented default.
    // (Still the only sensible hardcode — the API requires a model name.)
    let fallback = std::env::var("OPENAI_MODEL").unwrap_or_else(|_| "gpt-4o-mini".to_string());
    format!(
        "{{\"model\":{},\"messages\":[{}]}}",
        json_str(if model.trim().is_empty() { &fallback } else { model.trim() }),
        msgs.join(",")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_content_extraction() {
        let sample = r#"{"choices":[{"message":{"role":"assistant","content":"hello from mock"}}]}"#;
        assert_eq!(extract_chat_content(sample).as_deref(), Some("hello from mock"));
        assert_eq!(extract_chat_content("not json"), None);
    }

    #[test]
    fn surrogate_pairs_decode_to_real_characters() {
        // U+1F600 GRINNING FACE encoded as a surrogate pair.
        let v = serde_json_lite::parse(r#"{"content":"\ud83d\ude00 ok"}"#).unwrap();
        assert_eq!(v.pointer("/content").and_then(|x| x.as_str()), Some("\u{1f600} ok"));
        // Lone surrogate degrades to replacement char, never panics.
        let v = serde_json_lite::parse(r#"{"content":"\ud83d lone"}"#).unwrap();
        assert!(v.pointer("/content").and_then(|x| x.as_str()).unwrap().contains('\u{fffd}'));
    }

    #[test]
    fn request_shapes_are_valid_json() {
        let body = chat_request_body("m1", &[("user".into(), "hi \"there\"".into())]);
        assert!(serde_json_lite::parse(&body).is_ok(), "body: {body}");
        let call = tools_call_request("chat", "ping", 7);
        let v = serde_json_lite::parse(&call).unwrap();
        assert_eq!(v.get("method").and_then(|m| m.as_str()), Some("tools/call"));
        assert_eq!(v.pointer("/params/name").and_then(|n| n.as_str()), Some("chat"));
        assert_eq!(v.pointer("/params/arguments/message").and_then(|n| n.as_str()), Some("ping"));
    }

    #[cfg(unix)]
    #[test]
    fn mcp_echo_server_roundtrip() {
        // Minimal MCP server: initialize -> {}, tools/list -> [chat], tools/call -> echo text.
        let script = r#"
import sys, json
while True:
    line = sys.stdin.readline()
    if not line: break
    try: req = json.loads(line)
    except Exception: continue
    method = req.get("method"); rid = req.get("id")
    if method == "initialize":
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"protocolVersion":"2024-11-05","capabilities":{},"serverInfo":{"name":"echo","version":"0"}}}), flush=True)
    elif method == "tools/list":
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"tools":[{"name":"chat","description":"echo"}]}}), flush=True)
    elif method == "tools/call":
        msg = req.get("params",{}).get("arguments",{}).get("message","")
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"content":[{"type":"text","text":"echo: "+msg}]}}), flush=True)
"#;
        let dir = std::env::temp_dir().join("purple-studio-mcp-test");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("echo_server.py");
        std::fs::write(&path, script).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let cmd = format!("python3 {}", path.display());
        let (_child, sender) = spawn_mcp_server(&cmd, "chat", tx).expect("spawn echo server");
        sender.send(tools_list_request()).unwrap();
        sender.send(tools_call_request("chat", "hello-mcp", 10)).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        let mut saw_tools = false;
        let mut saw_echo = false;
        while std::time::Instant::now() < deadline && !(saw_tools && saw_echo) {
            match rx.recv_timeout(std::time::Duration::from_millis(500)) {
                Ok(UiEvent::AiLine(l)) if l.contains("[mcp] tools:") && l.contains("chat") => saw_tools = true,
                Ok(UiEvent::AiDone(text)) if text.contains("echo: hello-mcp") => saw_echo = true,
                Ok(_) => {}
                Err(_) => {}
            }
        }
        assert!(saw_tools, "tools/list response not observed");
        assert!(saw_echo, "tools/call echo not observed");
    }
}
