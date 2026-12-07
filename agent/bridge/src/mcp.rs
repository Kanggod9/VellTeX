//! MCP server over stdio (`velltex mcp`): newline-delimited JSON-RPC 2.0. It lists the tools of
//! `agent/protocol/tools.json` and forwards calls to the running VellTeX, starting it on the first
//! call if needed (listing tools never starts the app, so hosts that start every MCP server at
//! launch do not open a window). When VellTeX runs, its own catalogue is listed instead of the one
//! built in here, and hosts are told when it changes, so agents always get the tools of the newest
//! release even from an older copy of this server (see `release.rs`).

use crate::client::{self, Conn};
use crate::tools;
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub const SUPPORTED_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const INSTRUCTIONS: &str = "VellTeX is a local LaTeX editor running on the user's computer; these tools act in its window, \
which the user may be watching. Start with get_state: it reports the open project, the active file, the cursor and the \
user's selection (\"this paragraph\" usually means that selection). Edit with edit_file (exact text replacement) or \
write_file: edits to open files go into the editor as undoable changes and are saved and kept in local history. Then \
call compile: it returns errors and warnings with file:line and a suggested fix. Look at the typeset result with \
pdf_page_image or pdf_text, and map between source and PDF with sync_to_pdf / sync_to_source. Before large changes, \
call history_checkpoint so the user can go back. Paths are project-relative (e.g. chapters/intro.tex).";

pub struct Options {
    pub groups: Option<Vec<String>>,
    pub launch: bool,
}

impl Options {
    pub fn from_args(args: &[String]) -> Options {
        let mut groups = std::env::var("VELLTEX_MCP_TOOLSETS").ok();
        let mut launch = std::env::var("VELLTEX_MCP_NO_LAUNCH").map(|v| v != "1").unwrap_or(true);
        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "--toolsets" | "--tools" => {
                    if let Some(val) = args.get(i + 1) {
                        groups = Some(val.clone());
                        i += 1;
                    }
                }
                s if s.starts_with("--toolsets=") => groups = Some(s["--toolsets=".len()..].to_string()),
                s if s.starts_with("--tools=") => groups = Some(s["--tools=".len()..].to_string()),
                "--no-launch" => launch = false,
                _ => {}
            }
            i += 1;
        }
        let groups = groups.map(|g| g.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect::<Vec<_>>()).filter(|g| !g.is_empty());
        Options { groups, launch }
    }
}

struct Server {
    opts: Options,
    conn: Mutex<Option<Conn>>,
    out: Mutex<std::io::Stdout>,
    /// Tool calls still running (answered from their own threads).
    in_flight: Mutex<Vec<std::thread::JoinHandle<()>>>,
    /// The catalogue offered to the host: the running VellTeX's once known, else the built-in one.
    catalog: Mutex<Arc<Value>>,
    /// The host has asked for the tool list (so a change is worth announcing).
    listed: AtomicBool,
}

impl Server {
    fn send(&self, v: &Value) {
        let mut line = serde_json::to_string(v).unwrap_or_default();
        line.push('\n');
        let mut out = self.out.lock();
        let _ = out.write_all(line.as_bytes());
        let _ = out.flush();
    }

    fn reply(&self, id: &Value, result: Value) {
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "result": result }));
    }

    fn error(&self, id: &Value, code: i64, message: &str) {
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }));
    }

    fn catalog(&self) -> Arc<Value> {
        self.catalog.lock().clone()
    }

    fn allowed(&self, name: &str) -> bool {
        tools::selected_in(&self.catalog(), self.opts.groups.as_deref()).iter().any(|t| t["name"] == name)
    }

    /// Adopt the catalogue of the running VellTeX `c`; returns whether it differed. Announces the
    /// change to a host that has already listed the tools when `notify` is true.
    fn adopt_catalog(&self, c: &Conn, notify: bool) -> bool {
        let Ok(cat) = c.catalog() else { return false };
        let changed = {
            let mut cur = self.catalog.lock();
            if **cur == cat {
                false
            } else {
                *cur = Arc::new(cat);
                true
            }
        };
        if notify && changed && self.listed.load(Ordering::SeqCst) {
            self.send(&json!({ "jsonrpc": "2.0", "method": "notifications/tools/list_changed" }));
        }
        changed
    }

    fn call_tool(&self, name: &str, args: &Value) -> Result<Value, String> {
        // Reuse the connection; only retry once if connecting was refused BEFORE any request bytes
        // were sent (VellTeX restarted), or if an older pinned instance returned `unknown tool`
        // while a newer preferred instance is now available.
        for attempt in 0..2 {
            let mut guard = self.conn.lock();
            let fresh = guard.is_none();
            if fresh {
                *guard = Some(client::connect(self.opts.launch).map_err(|e| e.to_string())?);
            }
            let c = guard.as_ref().unwrap();
            let inst = Conn { inst: c.inst.clone() };
            drop(guard); // don't hold the lock during a long call (compile)
            if fresh {
                self.adopt_catalog(&inst, true);
            }
            let timeout = tools::timeout_secs_in(&self.catalog(), name);
            match inst.call_with_timeout(name, args, timeout) {
                Ok(Err(ref msg)) if attempt == 0 && msg.starts_with("unknown tool") => {
                    // A newer release may have started while `self.conn` was pinned to an older window.
                    if let Some(better) = client::find() {
                        if (better.inst.pid, better.inst.port) != (inst.inst.pid, inst.inst.port) {
                            *self.conn.lock() = Some(better);
                            continue;
                        }
                    }
                    return Err(msg.clone());
                }
                Ok(outcome) => return outcome,
                Err(e) => {
                    let can_retry = attempt == 0 && e.downcast_ref::<crate::http::ConnectRefused>().is_some();
                    // Only clear `self.conn` if it still holds the failed instance (avoid clobbering
                    // a healthy connection concurrently established by another thread).
                    let mut guard = self.conn.lock();
                    if guard.as_ref().map(|c| (c.inst.pid, c.inst.port)) == Some((inst.inst.pid, inst.inst.port)) {
                        *guard = None;
                    }
                    drop(guard);
                    if !can_retry {
                        return Err(format!("lost the connection to VellTeX: {e}"));
                    }
                }
            }
        }
        unreachable!()
    }

    fn handle(self: &Arc<Self>, msg: Value) {
        let id = msg.get("id").cloned();
        let method = msg["method"].as_str().unwrap_or("").to_string();
        let Some(id) = id else { return }; // notifications (initialized, cancelled…) need no answer
        if method.is_empty() {
            return; // a response to something we never sent
        }
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        match method.as_str() {
            "initialize" => {
                let asked = params["protocolVersion"].as_str().unwrap_or("");
                let version = if SUPPORTED_VERSIONS.contains(&asked) { asked } else { SUPPORTED_VERSIONS[0] };
                self.reply(
                    &id,
                    json!({
                        "protocolVersion": version,
                        "capabilities": { "tools": { "listChanged": true } },
                        "serverInfo": { "name": "velltex", "title": "VellTeX", "version": crate::app_version() },
                        "instructions": INSTRUCTIONS,
                    }),
                );
            }
            "ping" => self.reply(&id, json!({})),
            "tools/list" => {
                // Use the running VellTeX's catalogue when it already runs (never start it here).
                if let Some(c) = client::find() {
                    // Don't emit a redundant `list_changed` right before returning the fresh list.
                    self.adopt_catalog(&c, false);
                    // Also refresh pinned connection if a higher-ranked instance is now running.
                    let mut guard = self.conn.lock();
                    if guard.as_ref().is_none_or(|cur| client::rank(&c.inst) > client::rank(&cur.inst)) {
                        *guard = Some(c);
                    }
                }
                self.listed.store(true, Ordering::SeqCst);
                let cat = self.catalog();
                let list: Vec<Value> = tools::selected_in(&cat, self.opts.groups.as_deref()).into_iter().map(tools::to_mcp).collect();
                self.reply(&id, json!({ "tools": list }));
            }
            "tools/call" => {
                let name = params["name"].as_str().unwrap_or("").to_string();
                let args = match params.get("arguments") {
                    None | Some(Value::Null) => json!({}),
                    Some(a) => a.clone(),
                };
                let me = self.clone();
                let handle = std::thread::spawn(move || {
                    // Refresh catalogue off the stdin loop so slow/hung probes never block other requests.
                    if !me.allowed(&name) {
                        if let Some(c) = client::find() {
                            me.adopt_catalog(&c, true);
                        } else if me.opts.launch {
                            // If a newer installed release exists and isn't running yet, start it
                            // so tools added in that release are recognised on the very first call.
                            let newer_installed = crate::release::installed().is_some_and(|r| {
                                !r.version.is_empty()
                                    && crate::release::version_key(&r.version) > crate::release::version_key(crate::app_version())
                            });
                            if newer_installed {
                                if let Ok(c) = client::connect(true) {
                                    me.adopt_catalog(&c, true);
                                    *me.conn.lock() = Some(c);
                                }
                            }
                        }
                    }
                    if !me.allowed(&name) {
                        me.error(&id, -32602, &format!("Unknown tool: {name}"));
                        return;
                    }
                    let result = match me.call_tool(&name, &args) {
                        Ok(v) => to_content(v),
                        Err(e) => json!({ "content": [{ "type": "text", "text": e }], "isError": true }),
                    };
                    me.reply(&id, result);
                });
                let mut running = self.in_flight.lock();
                running.retain(|h| !h.is_finished());
                running.push(handle);
            }
            "resources/list" => self.reply(&id, json!({ "resources": [] })),
            "resources/templates/list" => self.reply(&id, json!({ "resourceTemplates": [] })),
            "prompts/list" => self.reply(&id, json!({ "prompts": [] })),
            _ => self.error(&id, -32601, &format!("Method not found: {method}")),
        }
    }
}

/// Convert a handler result into MCP content: `_image` → image block, `_text` → raw text block,
/// remaining fields → a JSON text block.
pub fn to_content(v: Value) -> Value {
    let mut content = Vec::new();
    match v {
        Value::String(s) => content.push(json!({ "type": "text", "text": s })),
        Value::Object(mut o) => {
            if let Some(img) = o.remove("_image") {
                content.push(json!({ "type": "image", "data": img["data"], "mimeType": img["mimeType"].as_str().unwrap_or("image/png") }));
            }
            let text = o.remove("_text");
            if !o.is_empty() {
                content.push(json!({ "type": "text", "text": serde_json::to_string_pretty(&Value::Object(o)).unwrap_or_default() }));
            }
            if let Some(Value::String(t)) = text {
                content.push(json!({ "type": "text", "text": t }));
            }
        }
        Value::Null => content.push(json!({ "type": "text", "text": "Done." })),
        other => content.push(json!({ "type": "text", "text": serde_json::to_string_pretty(&other).unwrap_or_default() })),
    }
    if content.is_empty() {
        content.push(json!({ "type": "text", "text": "Done." }));
    }
    json!({ "content": content })
}

pub fn run(opts: Options) -> i32 {
    let server = Arc::new(Server {
        opts,
        conn: Mutex::new(None),
        out: Mutex::new(std::io::stdout()),
        in_flight: Mutex::new(Vec::new()),
        catalog: Mutex::new(Arc::new(tools::CATALOG.clone())),
        listed: AtomicBool::new(false),
    });
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        match serde_json::from_str::<Value>(line) {
            Ok(Value::Array(batch)) if !batch.is_empty() => batch.into_iter().for_each(|m| server.handle(m)),
            Ok(msg @ Value::Object(_)) => server.handle(msg),
            Ok(_) => server.error(&Value::Null, -32600, "Invalid Request"),
            Err(_) => server.error(&Value::Null, -32700, "Parse error"),
        }
    }
    // Input closed: wait briefly for fast in-flight calls to finish without hanging indefinitely on
    // long-running tools after the client exited.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let running: Vec<_> = std::mem::take(&mut *server.in_flight.lock());
    for h in running {
        while !h.is_finished() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        if h.is_finished() {
            let _ = h.join();
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_conversion() {
        let c = to_content(json!({ "_image": { "data": "AAA", "mimeType": "image/png" }, "page": 2 }));
        assert_eq!(c["content"][0]["type"], "image");
        assert_eq!(c["content"][1]["type"], "text");
        let c = to_content(json!({ "_text": "\\section{A}", "file": "main.tex" }));
        assert_eq!(c["content"].as_array().unwrap().len(), 2);
        assert_eq!(c["content"][1]["text"], "\\section{A}");
        let c = to_content(Value::Null);
        assert_eq!(c["content"][0]["text"], "Done.");
    }

    #[test]
    fn options() {
        let o = Options::from_args(&["--toolsets".into(), "core, pdf".into(), "--no-launch".into()]);
        assert_eq!(o.groups.unwrap(), vec!["core", "pdf"]);
        assert!(!o.launch);
        let o2 = Options::from_args(&["--tools=core,pdf".into()]);
        assert_eq!(o2.groups.unwrap(), vec!["core", "pdf"]);
    }
}
