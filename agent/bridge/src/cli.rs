//! Command-line entry points of the VellTeX executable, checked before the window starts:
//!
//! ```text
//! velltex mcp [--toolsets core,pdf,…] [--no-launch]     MCP server on stdio
//! velltex agent tools [--json]                           list tools
//! velltex agent status                                   is VellTeX running, which port/version
//! velltex agent call <tool> [<json> | @file | -] [--no-launch] [--save-image out.png]
//! velltex agent config [<agent id>]                      MCP config snippets for agents
//! ```

use crate::{client, configs, discovery, mcp, tools};
use serde_json::{json, Value};
use std::io::Read;

/// Like `println!`, but a closed pipe (`velltex agent tools | head`) ends the output quietly instead
/// of panicking.
macro_rules! out {
    ($($t:tt)*) => {{
        use std::io::Write;
        let _ = writeln!(std::io::stdout().lock(), $($t)*);
    }};
}

const HELP: &str = "VellTeX agent interface

  velltex mcp [--toolsets core,editor,pdf,check,history,git,refs,io,packages,settings] [--no-launch]
      Run the MCP server on stdin/stdout (for Claude Code, Codex, Cursor, Gemini CLI, VS Code…).

  velltex agent tools [--json]         List the tools.
  velltex agent status                 Show whether VellTeX is running and reachable.
  velltex agent call <tool> [<json-arguments> | @file.json | -] [--no-launch] [--save-image out.png]
      Call a tool and print its JSON result (starts VellTeX if needed). Exit code 1 on error.
  velltex agent config [<agent>]       Print MCP configuration snippets (claude-code, codex, gemini,
                                       cursor, vscode, claude-desktop, cli).

HTTP: POST http://127.0.0.1:<port>/v1/tools/<tool> with header `Authorization: Bearer <token>`;
port and token are in ~/.velltex/agent/instances/<pid>.json. See agent/README.md.";

/// Handle `mcp` / `agent …`; returns the exit code, or `None` to start the app normally.
pub fn dispatch(args: &[String]) -> Option<i32> {
    match args.get(1).map(String::as_str) {
        Some("mcp") => Some(mcp::run(mcp::Options::from_args(&args[2..]))),
        Some("agent") => {
            attach_console();
            Some(match agent(&args[2..]) {
                Ok(code) => code,
                Err(e) => {
                    eprintln!("error: {e}");
                    1
                }
            })
        }
        _ => None,
    }
}

fn flag(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

fn agent(args: &[String]) -> anyhow::Result<i32> {
    match args.first().map(String::as_str) {
        Some("tools") => {
            let live = client::find().and_then(|c| c.catalog().ok());
            let cat: &Value = live.as_ref().unwrap_or(&*tools::CATALOG);
            if flag(args, "--json") {
                out!("{}", serde_json::to_string_pretty(cat)?);
            } else {
                let mut group = "";
                for t in cat["tools"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
                    let g = t["group"].as_str().unwrap_or("");
                    if g != group {
                        group = g;
                        out!("\n[{g}] {}", cat["groups"][g].as_str().unwrap_or(""));
                    }
                    let props: Vec<String> = t["inputSchema"]["properties"]
                        .as_object()
                        .map(|m| {
                            let req: Vec<&str> = t["inputSchema"]["required"].as_array().map(|r| r.iter().filter_map(|x| x.as_str()).collect()).unwrap_or_default();
                            m.keys().map(|k| if req.contains(&k.as_str()) { k.clone() } else { format!("{k}?") }).collect()
                        })
                        .unwrap_or_default();
                    out!("  {:<20} {}", t["name"].as_str().unwrap_or(""), props.join(", "));
                }
            }
            Ok(0)
        }
        Some("status") => {
            match client::find() {
                Some(c) => {
                    let h = c.hello(std::time::Duration::from_secs(3))?;
                    out!("{}", serde_json::to_string_pretty(&json!({ "running": true, "port": c.inst.port, "pid": c.inst.pid, "version": h["version"], "ready": h["ready"], "exe": c.inst.exe }))?);
                }
                None => out!("{}", serde_json::to_string_pretty(&json!({ "running": false, "message": client::NOT_RUNNING, "discoveryDir": discovery::dir() }))?),
            }
            Ok(0)
        }
        Some("call") => {
            let tool = args.get(1).ok_or_else(|| anyhow::anyhow!("usage: velltex agent call <tool> [<json>|@file|-]"))?;
            let mut no_launch = false;
            let mut save_image: Option<String> = None;
            let mut raw_arg: Option<String> = None;
            let mut idx = 2usize;
            while idx < args.len() {
                match args[idx].as_str() {
                    "--no-launch" => no_launch = true,
                    "--save-image" => {
                        let p = args.get(idx + 1).ok_or_else(|| anyhow::anyhow!("--save-image requires a file path"))?;
                        save_image = Some(p.clone());
                        idx += 1;
                    }
                    s if s.starts_with("--save-image=") => {
                        let p = &s["--save-image=".len()..];
                        if p.is_empty() {
                            anyhow::bail!("--save-image requires a file path");
                        }
                        save_image = Some(p.to_string());
                    }
                    s if s.starts_with("--") => anyhow::bail!("unknown flag {s:?}"),
                    s => {
                        if raw_arg.is_some() {
                            anyhow::bail!("unexpected extra argument {s:?}");
                        }
                        raw_arg = Some(s.to_string());
                    }
                }
                idx += 1;
            }
            let raw = match raw_arg.as_deref() {
                None => "{}".to_string(),
                Some("-") => {
                    let mut s = String::new();
                    std::io::stdin().read_to_string(&mut s)?;
                    s
                }
                Some(s) if s.starts_with('@') => std::fs::read_to_string(&s[1..])?,
                Some(s) => s.to_string(),
            };
            let params: Value = serde_json::from_str(if raw.trim().is_empty() { "{}" } else { &raw }).map_err(|e| anyhow::anyhow!("arguments are not valid JSON: {e}"))?;
            let conn = client::connect(!no_launch)?;
            let live = conn.catalog().ok();
            let cat: &Value = live.as_ref().unwrap_or(&*tools::CATALOG);
            let exists = cat["tools"].as_array().is_some_and(|list| list.iter().any(|t| t["name"] == tool.as_str()));
            if !exists {
                anyhow::bail!("unknown tool {tool:?} (see `velltex agent tools`)");
            }
            let timeout = tools::timeout_secs_in(cat, tool);
            match conn.call_with_timeout(tool, &params, timeout)? {
                Ok(mut v) => {
                    if let (Some(path), Some(img)) = (save_image, v.get_mut("_image")) {
                        let data = img["data"].as_str().unwrap_or("");
                        std::fs::write(&path, base64_decode(data)?)?;
                        *img = json!({ "savedTo": path });
                    }
                    match v {
                        Value::String(s) => out!("{s}"),
                        other => out!("{}", serde_json::to_string_pretty(&other)?),
                    }
                    Ok(0)
                }
                Err(e) => {
                    eprintln!("{tool} failed: {e}");
                    Ok(1)
                }
            }
        }
        Some("config") => {
            let exe = configs::mcp_command();
            let all = configs::snippets(&exe);
            let want = args.get(1);
            let matched: Vec<_> = all.iter().filter(|s| want.map(|w| w == s.id).unwrap_or(true)).collect();
            if matched.is_empty() {
                let ids: Vec<&str> = all.iter().map(|s| s.id).collect();
                anyhow::bail!("unknown agent config {:?}; expected one of: {}", want.map(String::as_str).unwrap_or(""), ids.join(", "));
            }
            for s in matched {
                out!("# {} ({}) — {}\n{}\n", s.name, s.id, s.location, s.text);
            }
            Ok(0)
        }
        _ => {
            out!("{HELP}");
            Ok(if args.is_empty() || flag(args, "--help") || flag(args, "help") { 0 } else { 2 })
        }
    }
}

fn base64_decode(s: &str) -> anyhow::Result<Vec<u8>> {
    let mut map = [255u8; 256];
    for (i, c) in b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/".iter().enumerate() {
        map[*c as usize] = i as u8;
    }
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for &c in s.as_bytes() {
        if c == b'=' || c.is_ascii_whitespace() {
            continue;
        }
        let v = map[c as usize];
        if v == 255 {
            anyhow::bail!("invalid base64");
        }
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Ok(out)
}

/// A release build on Windows is a GUI program without a console; when run from a terminal, attach
/// to the terminal's console so `velltex agent …` output is visible. (Pipes, as agents use, work anyway.)
fn attach_console() {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn GetStdHandle(n: u32) -> isize;
            fn AttachConsole(pid: u32) -> i32;
        }
        const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
        const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
        unsafe {
            let h = GetStdHandle(STD_OUTPUT_HANDLE);
            if h == 0 || h == -1 {
                AttachConsole(ATTACH_PARENT_PROCESS);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64() {
        assert_eq!(base64_decode("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(base64_decode("aGk=").unwrap(), b"hi");
        assert!(base64_decode("a$b").is_err());
    }
}
