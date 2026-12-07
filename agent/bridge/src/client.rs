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
        self.call_with_timeout(tool, args, crate::tools::timeout_secs(tool))
    }

    /// Like [`call`](Self::call) with the tool's timeout from another catalogue (the running app's).
    pub fn call_with_timeout(&self, tool: &str, args: &Value, tool_timeout_secs: u64) -> anyhow::Result<ToolOutcome> {
        let body = serde_json::to_vec(args)?;
        // Strictly exceeds relay's `wait_ready (45s) + (timeout_secs + 15s)`.
        let timeout = Duration::from_secs(tool_timeout_secs + 75);
        let (st, resp) = http::request(self.inst.port, "POST", &format!("/v1/tools/{tool}"), &self.inst.token, Some(&body), timeout)?;
        let v: Value = serde_json::from_slice(&resp).unwrap_or_else(|_| json!({ "ok": false, "error": String::from_utf8_lossy(&resp) }));
        if st == 200 && v["ok"] == true {
            Ok(Ok(v["result"].clone()))
        } else {
            Ok(Err(v["error"].as_str().map(String::from).unwrap_or_else(|| format!("HTTP {st}"))))
        }
    }
}

/// The running app's tool catalogue (`agent/protocol/tools.json` of its version).
impl Conn {
    pub fn catalog(&self) -> anyhow::Result<Value> {
        let (st, body) = http::request(self.inst.port, "GET", "/v1/tools", &self.inst.token, None, Duration::from_secs(5))?;
        if st != 200 {
            anyhow::bail!("VellTeX answered HTTP {st}");
        }
        let v: Value = serde_json::from_slice(&body)?;
        if !v["tools"].is_array() {
            anyhow::bail!("no tool list in the answer");
        }
        Ok(v)
    }
}

/// Order of preference among running instances: releases before development builds, then the
/// newest version, then the most recently started.
pub(crate) fn rank(i: &Instance) -> (bool, crate::release::VersionKey, u64) {
    (i.is_release(), crate::release::version_key(&i.version), i.started)
}

/// The preferred running instance that answers (see [`rank`]), removing discovery files of
/// instances that are gone.
pub fn find() -> Option<Conn> {
    let mut live: Vec<Conn> = Vec::new();
    for (file_path, inst) in discovery::list_with_paths() {
        let c = Conn { inst };
        match c.hello(Duration::from_secs(3)) {
            Ok(_) => live.push(c),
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
    live.into_iter().max_by(|a, b| rank(&a.inst).cmp(&rank(&b.inst)))
}

pub const NOT_RUNNING: &str = "VellTeX is not running, or its agent access is turned off (Settings → AI agents).";

/// Connect to the running VellTeX; if there is none and `launch` is set, start it and wait.
///
/// Agents always work with the newest release: when only a development build is running and a
/// release is installed, the release is started (unless `VELLTEX_AGENT_DIR` isolates a test setup).
pub fn connect(launch: bool) -> anyhow::Result<Conn> {
    let explicit_app = std::env::var("VELLTEX_APP").ok().filter(|s| !s.trim().is_empty()).is_some();
    let release_installed = !explicit_app && std::env::var_os("VELLTEX_AGENT_DIR").is_none() && crate::release::installed().is_some();
    let found = find();
    match found {
        Some(c) if c.inst.is_release() || !release_installed || !launch => return Ok(c),
        None if !launch => anyhow::bail!("{NOT_RUNNING}"),
        _ => {}
    }
    // Wait for a release if we start one; for whatever starts otherwise.
    let want_release = release_installed;
    launch_app()?;
    let end = Instant::now() + Duration::from_secs(90);
    while Instant::now() < end {
        std::thread::sleep(Duration::from_millis(400));
        if let Some(c) = find().filter(|c| !want_release || c.inst.is_release()) {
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
    let exe = crate::configs::launch_target();
    if crate::release::is_launcher_exe(&exe) {
        anyhow::bail!("VellTeX was moved or uninstalled since it was registered. Open VellTeX once so agents know where to find it.");
    }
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
