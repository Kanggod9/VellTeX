//! Client side of the control API, used by the MCP server and the CLI: find the running VellTeX
//! (discovery files), start it if needed, and call tools.

use crate::discovery::{self, Instance};
use crate::http;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

pub struct Conn {
    pub inst: Instance,
}

/// Result of a tool call that reached VellTeX: `Ok(result)` or the tool's error message.
pub type ToolOutcome = Result<Value, String>;

impl Conn {
    pub fn hello(&self, timeout: Duration) -> anyhow::Result<Value> {
        let (st, body) = http::request(self.inst.port, "GET", "/v1/hello", &self.inst.token, None, timeout)?;
        if st != 200 {
            anyhow::bail!("VellTeX answered HTTP {st}");
        }
        let v: Value = serde_json::from_slice(&body)?;
        if v["app"].as_str() != Some("VellTeX") || v["pid"].as_u64() != Some(self.inst.pid as u64) {
            anyhow::bail!("unexpected instance identity on port {}", self.inst.port);
        }
        Ok(v)
    }

    pub fn call(&self, tool: &str, args: &Value) -> anyhow::Result<ToolOutcome> {
        let body = serde_json::to_vec(args)?;
        // Strictly exceeds relay's `wait_ready (45s) + (timeout_secs + 15s)`.
        let timeout = Duration::from_secs(crate::tools::timeout_secs(tool) + 75);
        let (st, resp) = http::request(self.inst.port, "POST", &format!("/v1/tools/{tool}"), &self.inst.token, Some(&body), timeout)?;
        let v: Value = serde_json::from_slice(&resp).unwrap_or_else(|_| json!({ "ok": false, "error": String::from_utf8_lossy(&resp) }));
        if st == 200 && v["ok"] == true {
            Ok(Ok(v["result"].clone()))
        } else {
            Ok(Err(v["error"].as_str().map(String::from).unwrap_or_else(|| format!("HTTP {st}"))))
        }
    }
}

/// The newest running instance that answers, removing discovery files of instances that are gone.
pub fn find() -> Option<Conn> {
    for (file_path, inst) in discovery::list_with_paths() {
        let c = Conn { inst };
        match c.hello(Duration::from_secs(3)) {
            Ok(_) => return Some(c),
            Err(e) => {
                let stale = e.downcast_ref::<http::ConnectRefused>().is_some()
                    || e.downcast_ref::<std::io::Error>()
                        .map(|io| matches!(io.kind(), std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::ConnectionReset))
                        .unwrap_or(false)
                    || {
                        let msg = e.to_string();
                        msg.contains("HTTP 401")
                            || msg.contains("HTTP 403")
                            || msg.contains("HTTP 404")
                            || msg.contains("unexpected instance identity")
                    };
                if stale {
                    let _ = std::fs::remove_file(&file_path);
                }
            }
        }
    }
    None
}

pub const NOT_RUNNING: &str = "VellTeX is not running, or its agent access is turned off (Settings → AI agents).";

/// Connect to the running VellTeX; if there is none and `launch` is set, start it and wait.
pub fn connect(launch: bool) -> anyhow::Result<Conn> {
    if let Some(c) = find() {
        return Ok(c);
    }
    if !launch {
        anyhow::bail!("{NOT_RUNNING}");
    }
    launch_app()?;
    let end = Instant::now() + Duration::from_secs(90);
    while Instant::now() < end {
        std::thread::sleep(Duration::from_millis(400));
        if let Some(c) = find() {
            // Wait until the window's handlers are listening (the relay would also wait, but a
            // clear error is better than a timeout on the first call).
            while Instant::now() < end {
                if c.hello(Duration::from_secs(3)).map(|h| h["ready"] == true).unwrap_or(false) {
                    return Ok(c);
                }
                std::thread::sleep(Duration::from_millis(300));
            }
            anyhow::bail!("Started VellTeX, but its window did not become ready within 90 s.");
        }
    }
    anyhow::bail!("Started VellTeX but it did not register within 90 s. {NOT_RUNNING}")
}

/// Start the VellTeX app (the executable this process runs from, or `VELLTEX_APP`) detached from us,
/// so it keeps running when the agent exits.
pub fn launch_app() -> anyhow::Result<()> {
    let exe = crate::configs::app_command();
    let direct = std::env::var("VELLTEX_AGENT_LAUNCH").map(|v| v == "direct").unwrap_or(false) || std::env::var("VELLTEX_AGENT_DIR").is_ok();
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Our stdin/stdout/stderr are the agent's pipes and were inherited as inheritable handles;
        // Windows would pass them on to VellTeX too (all inheritable handles are inherited), so the
        // agent would never see our pipes close. VellTeX gets null stdio, so stop them inheriting.
        #[link(name = "kernel32")]
        extern "system" {
            fn GetStdHandle(n: u32) -> isize;
            fn SetHandleInformation(h: isize, mask: u32, flags: u32) -> i32;
        }
        const HANDLE_FLAG_INHERIT: u32 = 1;
        for n in [-10i32, -11, -12] {
            unsafe {
                let h = GetStdHandle(n as u32);
                if h != 0 && h != -1 {
                    SetHandleInformation(h, HANDLE_FLAG_INHERIT, 0);
                }
            }
        }
        if !direct {
            // Started by Explorer, VellTeX runs as if the user had opened it: outside the agent's job
            // object (which may kill children when the agent exits) and outside a packaged agent
            // app's AppData redirection (which would show the user different settings).
            std::process::Command::new("explorer.exe")
                .arg(&exe)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()?;
            return Ok(());
        }
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        let mk = |flags: u32| {
            std::process::Command::new(&exe)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .creation_flags(flags)
                .spawn()
        };
        mk(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB).or_else(|_| mk(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP))?;
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        if !direct {
            if let Some(i) = exe.find(".app/Contents/MacOS/") {
                std::process::Command::new("open").arg(&exe[..i + 4]).spawn()?;
                return Ok(());
            }
        }
        spawn_unix(&exe)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = direct;
        spawn_unix(&exe)
    }
}

#[cfg(unix)]
fn spawn_unix(exe: &str) -> anyhow::Result<()> {
    use std::os::unix::process::CommandExt;
    std::process::Command::new(exe)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .process_group(0)
        .spawn()?;
    Ok(())
}
