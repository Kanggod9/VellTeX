//! Ready-to-paste MCP configurations for common agents, shown in Settings → AI agents and by
//! `velltex agent config`. They all start the same stdio server: `<VellTeX executable> mcp`.

use serde::Serialize;
use serde_json::json;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snippet {
    pub id: &'static str,
    pub name: &'static str,
    /// Where it goes (file or "terminal").
    pub location: &'static str,
    pub text: String,
}

/// Strip Windows extended-length prefixes (`\\?\` and `\\?\UNC\`) without corrupting UNC paths.
pub(crate) fn strip_win_verbatim(s: &str) -> String {
    let b = s.as_bytes();
    if b.len() >= 8 && b[..4] == *br"\\?\" && b[4..8].eq_ignore_ascii_case(b"UNC\\") {
        return format!(r"\\{}", &s[8..]);
    }
    s.strip_prefix(r"\\?\").unwrap_or(s).to_string()
}

/// This process's own executable (or `VELLTEX_APP`).
pub fn app_command() -> String {
    std::env::var("VELLTEX_APP")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| crate::release::current_app_exe().ok())
        .unwrap_or_else(|| "velltex".into())
}

/// The VellTeX to start when an agent needs it: `VELLTEX_APP`, else the newest installed release,
/// else this executable (a development setup without an installed release).
pub fn launch_target() -> String {
    if let Some(app) = std::env::var("VELLTEX_APP").ok().filter(|s| !s.trim().is_empty()) {
        return app;
    }
    crate::release::installed().map(|r| r.exe).unwrap_or_else(app_command)
}

/// What agents should run as their MCP server, so that it always follows the newest release:
/// on Windows the launcher copy (`~/.velltex/agent/bin/velltex-mcp.exe`, which survives updates),
/// elsewhere the installed release itself; this executable when no release is installed.
pub fn mcp_command() -> String {
    let installed = crate::release::installed();
    let launcher = crate::release::launcher_path();
    if cfg!(windows) && installed.is_some() && launcher.is_file() {
        return launcher.to_string_lossy().to_string();
    }
    installed.map(|r| r.exe).unwrap_or_else(app_command)
}

fn mcp_servers(exe: &str) -> String {
    serde_json::to_string_pretty(&json!({ "mcpServers": { "velltex": { "command": exe, "args": ["mcp"] } } })).unwrap_or_default()
}

/// `exe` quoted for a terminal: PowerShell/cmd on Windows, POSIX shells elsewhere.
fn shell_quote(exe: &str) -> String {
    if cfg!(windows) {
        if exe.contains(['$', '`', '"', '%', '|', '^', '!']) {
            // Single quotes in PowerShell prevent `$`/`` ` `` expansion; double single-quotes inside.
            format!("'{}'", exe.replace('\'', "''"))
        } else if exe.contains([' ', '&', '(', ')', ';', '\'']) || exe.contains('\\') {
            format!("\"{exe}\"")
        } else {
            exe.to_string()
        }
    } else if exe.chars().all(|c| c.is_ascii_alphanumeric() || "/._-+".contains(c)) {
        exe.to_string()
    } else {
        format!("'{}'", exe.replace('\'', r"'\''"))
    }
}

pub fn snippets(exe: &str) -> Vec<Snippet> {
    let q = serde_json::to_string(exe).unwrap_or_default(); // quoted + escaped; valid in TOML basic strings too
    let sh = shell_quote(exe);
    // In PowerShell a quoted command must be invoked with `&`.
    let run = if cfg!(windows) && (sh.starts_with('"') || sh.starts_with('\'')) { format!("& {sh}") } else { sh.clone() };
    vec![
        Snippet {
            id: "claude-code",
            name: "Claude Code",
            location: "terminal",
            text: format!("claude mcp add --scope user velltex -- {sh} mcp"),
        },
        Snippet {
            id: "codex",
            name: "OpenAI Codex CLI / IDE",
            location: "~/.codex/config.toml",
            text: format!("[mcp_servers.velltex]\ncommand = {q}\nargs = [\"mcp\"]\nstartup_timeout_sec = 20\ntool_timeout_sec = 900"),
        },
        Snippet { id: "gemini", name: "Gemini CLI", location: "~/.gemini/settings.json", text: mcp_servers(exe) },
        Snippet { id: "cursor", name: "Cursor", location: "~/.cursor/mcp.json", text: mcp_servers(exe) },
        Snippet {
            id: "vscode",
            name: "VS Code (GitHub Copilot)",
            location: ".vscode/mcp.json, or \"MCP: Open User Configuration\"",
            text: serde_json::to_string_pretty(&json!({ "servers": { "velltex": { "type": "stdio", "command": exe, "args": ["mcp"] } } })).unwrap_or_default(),
        },
        Snippet {
            id: "claude-desktop",
            name: "Claude Desktop, Windsurf, Cline and other mcpServers JSON",
            location: "the app's MCP config file",
            text: mcp_servers(exe),
        },
        Snippet {
            id: "cli",
            name: "Any agent with a shell (no MCP)",
            location: "terminal",
            text: format!("{run} agent tools\n{run} agent call get_state\n{run} agent call compile"),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_paths_are_escaped() {
        let s = snippets(r"C:\Program Files\VellTeX\velltex.exe");
        let codex = s.iter().find(|x| x.id == "codex").unwrap();
        assert!(codex.text.contains(r#"command = "C:\\Program Files\\VellTeX\\velltex.exe""#));
        let cursor = s.iter().find(|x| x.id == "cursor").unwrap();
        let v: serde_json::Value = serde_json::from_str(&cursor.text).unwrap();
        assert_eq!(v["mcpServers"]["velltex"]["command"], r"C:\Program Files\VellTeX\velltex.exe");
        assert_eq!(v["mcpServers"]["velltex"]["args"][0], "mcp");
        let claude = s.iter().find(|x| x.id == "claude-code").unwrap();
        if cfg!(windows) {
            assert!(claude.text.ends_with(r#"-- "C:\Program Files\VellTeX\velltex.exe" mcp"#), "{}", claude.text);
        }
    }

    #[test]
    fn unix_quoting() {
        if !cfg!(windows) {
            assert_eq!(shell_quote("/usr/bin/velltex"), "/usr/bin/velltex");
            assert_eq!(shell_quote("/home/a b/VellTeX.AppImage"), "'/home/a b/VellTeX.AppImage'");
        }
    }

    #[test]
    fn strip_win_verbatim_and_powershell_metachar_quoting() {
        assert_eq!(strip_win_verbatim(r"\\?\UNC\server\share\velltex.exe"), r"\\server\share\velltex.exe");
        assert_eq!(strip_win_verbatim(r"\\?\C:\VellTeX\velltex.exe"), r"C:\VellTeX\velltex.exe");
        if cfg!(windows) {
            let quoted = shell_quote(r"C:\Users\me$test\velltex.exe");
            assert!(quoted.starts_with('\'') && quoted.ends_with('\''), "expected PowerShell single-quoted path, got {quoted}");
        }
    }
}
