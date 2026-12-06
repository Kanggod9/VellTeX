//! The control API inside the running app: an HTTP server on 127.0.0.1 that forwards tool calls to
//! the webview (the app's `agent-request` event) and returns what `agent/webview/handlers.ts` answers
//! (through the app's `agent_respond` command → [`respond`]). It has no Tauri dependency: the app
//! passes the function that emits the event to [`init`], and wraps the public functions as commands. Running the actions in the webview means an agent edits the same editor
//! buffers (with undo), compiles through the same pipeline and sees the same state as the user.
//!
//! Security: loopback only; every request needs the random bearer token from the discovery file
//! (readable only by the user); requests with an `Origin` header (browsers) or a foreign `Host`
//! header (DNS rebinding) are refused.

use crate::discovery::{self, Instance};
use crate::http::{self, Request, Response};
use crate::tools;
use once_cell::sync::{Lazy, OnceCell};
use parking_lot::{Condvar, Mutex};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::Duration;

pub const PROTOCOL: u32 = 1;

#[derive(Debug, Clone, Deserialize)]
pub struct Reply {
    pub ok: bool,
    pub result: Option<Value>,
    pub error: Option<String>,
}

struct Running {
    port: u16,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

/// Sends a request (`{ id, tool, args }`) to the webview.
pub type Emit = Box<dyn Fn(&Value) -> Result<(), String> + Send + Sync>;

static EMIT: OnceCell<Emit> = OnceCell::new();
static RUNNING: Lazy<Mutex<Option<Running>>> = Lazy::new(|| Mutex::new(None));
static PENDING: Lazy<Mutex<HashMap<u64, mpsc::SyncSender<Reply>>>> = Lazy::new(|| Mutex::new(HashMap::new()));
static SEQ: AtomicU64 = AtomicU64::new(1);
static READY: Lazy<(Mutex<bool>, Condvar)> = Lazy::new(|| (Mutex::new(false), Condvar::new()));

/// Call once at startup with the function that delivers requests to the webview. Starts the API when
/// `enabled` (the `agent.enabled` setting) unless `VELLTEX_AGENT=0`.
pub fn init(emit: Emit, enabled: bool) {
    let _ = EMIT.set(emit);
    if enabled && std::env::var("VELLTEX_AGENT").map(|v| v != "0").unwrap_or(true) {
        if let Err(e) = start() {
            eprintln!("VellTeX agent API not started: {e}");
        }
    }
}

/// Call when the app exits: removes the discovery file.
pub fn shutdown() {
    stop();
}

pub fn start() -> anyhow::Result<u16> {
    let mut running = RUNNING.lock();
    if let Some(r) = running.as_ref() {
        return Ok(r.port);
    }
    let port: u16 = std::env::var("VELLTEX_AGENT_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(0);
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    let port = listener.local_addr()?.port();
    let token = discovery::new_token();
    let stop = Arc::new(AtomicBool::new(false));
    let inst = Instance {
        pid: std::process::id(),
        port,
        token: token.clone(),
        version: crate::app_version().into(),
        exe: std::env::current_exe().map(|p| crate::configs::strip_win_verbatim(&p.to_string_lossy())).unwrap_or_default(),
        started: discovery::now_ms(),
        protocol: PROTOCOL,
        release: crate::is_release(),
    };
    discovery::write(&inst)?;
    let tok = token;
    let handler: http::Handler = Arc::new(move |req| handle(port, &tok, req));
    let stop2 = stop.clone();
    let handle = match std::thread::Builder::new().name("vt-agent-api".into()).spawn(move || http::serve(listener, stop2, handler)) {
        Ok(h) => h,
        Err(e) => {
            discovery::remove(std::process::id());
            return Err(e.into());
        }
    };
    *running = Some(Running { port, stop, handle: Some(handle) });
    Ok(port)
}

pub fn stop() {
    let stopped = RUNNING.lock().take();
    // Unblock any in-flight tool calls immediately instead of letting them wait for their full timeout.
    let pending: HashMap<u64, mpsc::SyncSender<Reply>> = std::mem::take(&mut *PENDING.lock());
    for (_, tx) in pending {
        let _ = tx.send(Reply { ok: false, result: None, error: Some("VellTeX agent API was stopped".into()) });
    }
    if let Some(mut r) = stopped {
        r.stop.store(true, Ordering::SeqCst);
        // Wake the accept loop so it sees the flag.
        let _ = std::net::TcpStream::connect(("127.0.0.1", r.port));
        if let Some(h) = r.handle.take() {
            let _ = h.join();
        }
        discovery::remove(std::process::id());
    }
}

pub fn port() -> Option<u16> {
    RUNNING.lock().as_ref().map(|r| r.port)
}

fn handle(port: u16, token: &str, req: Request) -> Response {
    if let Some(refused) = http::check_access(port, token, &req) {
        return refused;
    }
    let path = req.path.split('?').next().unwrap_or("").to_string();
    match (req.method.as_str(), path.as_str()) {
        ("GET", "/v1/hello") => Response::json(
            200,
            &json!({
                "ok": true, "app": "VellTeX", "version": crate::app_version(), "pid": std::process::id(),
                "protocol": PROTOCOL, "ready": *READY.0.lock(),
            }),
        ),
        ("GET", "/v1/tools") => Response::json(200, &tools::CATALOG),
        ("POST", "/v1/call") => {
            let v: Value = match serde_json::from_slice(&req.body) {
                Ok(v) => v,
                Err(e) => return Response::error(400, &format!("invalid JSON: {e}")),
            };
            let name = v["tool"].as_str().unwrap_or("").to_string();
            let args = match v.get("arguments") {
                None | Some(Value::Null) => json!({}),
                Some(a) => a.clone(),
            };
            call(&name, args)
        }
        ("POST", p) if p.starts_with("/v1/tools/") => {
            let name = p.strip_prefix("/v1/tools/").unwrap_or("").to_string();
            let args: Value = if req.body.iter().all(|b| b.is_ascii_whitespace()) {
                json!({})
            } else {
                match serde_json::from_slice(&req.body) {
                    Ok(v) => v,
                    Err(e) => return Response::error(400, &format!("invalid JSON: {e}")),
                }
            };
            call(&name, args)
        }
        (_, p) if matches!(p, "/v1/hello" | "/v1/tools" | "/v1/call") || p.starts_with("/v1/tools/") => {
            Response::error(405, "method not allowed")
        }
        _ => Response::error(404, "unknown endpoint; see GET /v1/tools and POST /v1/tools/<name>"),
    }
}

fn wait_ready(timeout: Duration) -> bool {
    let (m, cv) = &*READY;
    let mut ready = m.lock();
    if !*ready {
        cv.wait_while_for(&mut ready, |r| !*r, timeout);
    }
    *ready
}

fn call(name: &str, args: Value) -> Response {
    if tools::find(name).is_none() {
        return Response::error(404, &format!("unknown tool {name:?}; GET /v1/tools lists them"));
    }
    if !args.is_object() {
        return Response::error(400, "arguments must be a JSON object");
    }
    if !wait_ready(Duration::from_secs(45)) {
        return Response::error(503, "the VellTeX window is not ready yet; try again in a few seconds");
    }
    let Some(emit) = EMIT.get() else { return Response::error(503, "app not initialised") };
    let id = SEQ.fetch_add(1, Ordering::SeqCst);
    let (tx, rx) = mpsc::sync_channel::<Reply>(1);
    PENDING.lock().insert(id, tx);
    if let Err(e) = emit(&json!({ "id": id, "tool": name, "args": args })) {
        PENDING.lock().remove(&id);
        return Response::error(503, &format!("cannot reach the VellTeX window: {e}"));
    }
    let timeout = Duration::from_secs(tools::timeout_secs(name) + 15);
    match rx.recv_timeout(timeout) {
        Ok(r) if r.ok => Response::json(200, &json!({ "ok": true, "result": r.result.unwrap_or(Value::Null) })),
        Ok(r) => Response::json(422, &json!({ "ok": false, "error": r.error.unwrap_or_else(|| "failed".into()) })),
        Err(_) => {
            PENDING.lock().remove(&id);
            Response::error(504, &format!("{name} did not finish within {} s", timeout.as_secs()))
        }
    }
}

// ------------------------------------------------------------------ called by the app's commands

/// The webview's answer to an `agent-request`.
pub fn respond(id: u64, ok: bool, result: Option<Value>, error: Option<String>) {
    if let Some(tx) = PENDING.lock().remove(&id) {
        let _ = tx.send(Reply { ok, result, error });
    }
}

/// The webview's handlers are listening.
pub fn ready() {
    let (m, cv) = &*READY;
    *m.lock() = true;
    cv.notify_all();
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentInfo {
    pub running: bool,
    pub port: Option<u16>,
    pub exe: String,
    pub discovery_dir: String,
    pub tool_count: usize,
    pub configs: Vec<crate::configs::Snippet>,
}

pub fn info() -> AgentInfo {
    let exe = crate::configs::mcp_command();
    AgentInfo {
        running: port().is_some(),
        port: port(),
        configs: crate::configs::snippets(&exe),
        exe,
        discovery_dir: discovery::dir().to_string_lossy().to_string(),
        tool_count: tools::all().len(),
    }
}

/// Turn the API on or off now (the caller also stores the `agent.enabled` setting).
pub fn set_enabled(enabled: bool) -> Result<AgentInfo, String> {
    if enabled {
        start().map_err(|e| e.to_string())?;
    } else {
        stop();
    }
    Ok(info())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Full path: HTTP request → emit → a fake "webview" answers through respond() → HTTP response.
    #[test]
    fn relays_calls_to_the_webview() {
        let dir = std::env::temp_dir().join(format!("vt-agent-relay-test-{}", std::process::id()));
        std::env::set_var("VELLTEX_AGENT_DIR", &dir); // only this test touches the discovery folder
        init(
            Box::new(|req: &Value| {
                let id = req["id"].as_u64().unwrap();
                let tool = req["tool"].as_str().unwrap().to_string();
                let args = req["args"].clone();
                std::thread::spawn(move || match tool.as_str() {
                    "read_file" if args["file"] == "missing.tex" => respond(id, false, None, Some("missing.tex not found".into())),
                    _ => respond(id, true, Some(json!({ "tool": tool, "args": args })), None),
                });
                Ok(())
            }),
            true,
        );
        ready();
        let inst = discovery::list().into_iter().find(|i| i.pid == std::process::id()).expect("discovery file written");
        let c = crate::client::Conn { inst };
        assert_eq!(c.hello(Duration::from_secs(5)).unwrap()["ready"], true);
        let ok = c.call("read_file", &json!({ "file": "main.tex" })).unwrap().unwrap();
        assert_eq!(ok["tool"], "read_file");
        assert_eq!(ok["args"]["file"], "main.tex");
        let err = c.call("read_file", &json!({ "file": "missing.tex" })).unwrap().unwrap_err();
        assert!(err.contains("not found"));
        let unknown = c.call("no_such_tool", &json!({})).unwrap().unwrap_err();
        assert!(unknown.contains("unknown tool"));
        set_enabled(false).unwrap();
        assert!(discovery::list().iter().all(|i| i.pid != std::process::id()), "discovery file removed when turned off");
        assert!(c.hello(Duration::from_secs(2)).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn route_method_and_prefix_validation() {
        let mk = |method: &str, path: &str, body: &[u8]| Request {
            method: method.into(),
            path: path.into(),
            headers: vec![("Host".into(), "127.0.0.1:5000".into()), ("Authorization".into(), "Bearer tok".into())],
            body: body.to_vec(),
        };
        // Non-POST to /v1/tools/<name> must return 405, not 404.
        assert_eq!(handle(5000, "tok", mk("GET", "/v1/tools/get_state", b"")).status, 405);
        // Repeated prefix must not match via trim_start_matches.
        assert_eq!(handle(5000, "tok", mk("POST", "/v1/tools//v1/tools/get_state", b"{}")).status, 404);
        // POST /v1/call with null arguments treats them as {} instead of 400 (returns 404 for unknown tool, not 400).
        let r = handle(5000, "tok", mk("POST", "/v1/call", br#"{"tool":"no_such_tool","arguments":null}"#));
        assert_eq!(r.status, 404);
    }
}
