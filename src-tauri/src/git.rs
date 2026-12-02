//! Git / GitHub collaboration through the system `git` (and optional `gh`) executables.
//! Authentication is delegated to git's credential helper (Git Credential Manager on Windows, the
//! macOS keychain helper, or whatever the user configured), so GitHub sign-in uses the normal flow.

use serde::Serialize;
use std::path::{Path, PathBuf};

fn git_exe() -> anyhow::Result<PathBuf> {
    static GIT: once_cell::sync::OnceCell<Option<PathBuf>> = once_cell::sync::OnceCell::new();
    GIT.get_or_init(|| crate::util::which("git"))
        .clone()
        .ok_or_else(|| anyhow::anyhow!("{GIT_MISSING}"))
}

#[cfg(windows)]
const GIT_MISSING: &str = "Git is not installed. Install it from https://git-scm.com/download/win";
#[cfg(target_os = "macos")]
const GIT_MISSING: &str = "Git is not installed. Install the Xcode Command Line Tools (run `xcode-select --install` in Terminal) or `brew install git`.";
#[cfg(not(any(windows, target_os = "macos")))]
const GIT_MISSING: &str = "Git is not installed. Install it with your package manager (e.g. `sudo apt install git`).";

fn gh_exe() -> Option<PathBuf> {
    static GH: once_cell::sync::OnceCell<Option<PathBuf>> = once_cell::sync::OnceCell::new();
    GH.get_or_init(|| crate::util::which("gh")).clone()
}

pub fn run_git(cwd: &Path, args: &[&str]) -> anyhow::Result<String> {
    let exe = git_exe()?;
    let mut cmd = std::process::Command::new(exe);
    cmd.args(["-c", "core.quotepath=false"])
        .args(args)
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "auto");
    crate::util::hide_window_std(&mut cmd);
    let out = cmd.output()?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    if !out.status.success() {
        anyhow::bail!("git {} failed: {}{}", args.first().unwrap_or(&""), stderr.trim(), if stdout.trim().is_empty() { String::new() } else { format!("\n{}", stdout.trim()) });
    }
    Ok(if stdout.trim().is_empty() { stderr } else { stdout })
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitFile {
    pub path: String,
    /// two-letter porcelain status, e.g. " M", "??", "UU"
    pub status: String,
    pub conflicted: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitStatus {
    pub is_repo: bool,
    pub git_available: bool,
    pub branch: String,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub files: Vec<GitFile>,
    pub remotes: Vec<(String, String)>,
    pub user_name: String,
    pub user_email: String,
    pub gh_available: bool,
}

pub fn status(root: &Path) -> GitStatus {
    let git_available = git_exe().is_ok();
    let gh_available = gh_exe().is_some();
    let mut st = GitStatus {
        is_repo: false,
        git_available,
        branch: String::new(),
        upstream: None,
        ahead: 0,
        behind: 0,
        files: vec![],
        remotes: vec![],
        user_name: String::new(),
        user_email: String::new(),
        gh_available,
    };
    if !git_available {
        return st;
    }
    // Single git invocation for both user.name and user.email.
    if let Ok(cfg) = run_git(root, &["config", "--get-regexp", r"^user\.(name|email)$"]) {
        for line in cfg.lines() {
            if let Some(v) = line.strip_prefix("user.name ") {
                st.user_name = v.trim().to_string();
            } else if let Some(v) = line.strip_prefix("user.email ") {
                st.user_email = v.trim().to_string();
            }
        }
    }
    if !root.join(".git").exists() {
        return st;
    }
    st.is_repo = true;
    if let Ok(out) = run_git(root, &["status", "--porcelain=v1", "-b", "-uall"]) {
        for line in out.lines() {
            if let Some(b) = line.strip_prefix("## ") {
                // "main...origin/main [ahead 1, behind 2]"  or  "No commits yet on main"
                let b = b.strip_prefix("No commits yet on ").unwrap_or(b);
                let (head, rest) = b.split_once(' ').unwrap_or((b, ""));
                let (branch, up) = head.split_once("...").map(|(a, b)| (a, Some(b))).unwrap_or((head, None));
                st.branch = branch.replace("No commits yet on ", "").to_string();
                st.upstream = up.map(|s| s.to_string());
                if let Some(a) = rest.split("ahead ").nth(1) {
                    st.ahead = a.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().unwrap_or(0);
                }
                if let Some(a) = rest.split("behind ").nth(1) {
                    st.behind = a.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().unwrap_or(0);
                }
                continue;
            }
            if line.len() < 4 {
                continue;
            }
            let code = &line[..2];
            let path = line[3..].trim_matches('"').to_string();
            let path = path.split(" -> ").last().unwrap_or(&path).to_string();
            let conflicted = matches!(code, "UU" | "AA" | "DD" | "AU" | "UA" | "DU" | "UD");
            st.files.push(GitFile { path, status: code.to_string(), conflicted });
        }
    }
    if let Ok(out) = run_git(root, &["remote", "-v"]) {
        for line in out.lines() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 2 && line.ends_with("(fetch)") {
                st.remotes.push((parts[0].to_string(), parts[1].to_string()));
            }
        }
    }
    st
}

pub const LATEX_GITIGNORE: &str = "# LaTeX build artefacts (VellTeX builds out of tree, but other tools may not)\n*.aux\n*.bbl\n*.bcf\n*.blg\n*.fdb_latexmk\n*.fls\n*.log\n*.out\n*.run.xml\n*.synctex.gz\n*.synctex(busy)\n*.toc\n*.lof\n*.lot\n*.nav\n*.snm\n*.vrb\n*.xdv\n*.dvi\n_minted*/\n# VellTeX local state (history and locks stay local; remove these lines to share history)\n.velltex/history/\n.velltex/editing.json\n";

pub fn init(root: &Path) -> anyhow::Result<String> {
    let out = run_git(root, &["init", "-b", "main"])?;
    let gi = root.join(".gitignore");
    if !gi.exists() {
        std::fs::write(&gi, LATEX_GITIGNORE)?;
    }
    Ok(out)
}

pub fn commit_all(root: &Path, message: &str) -> anyhow::Result<String> {
    run_git(root, &["add", "-A"])?;
    run_git(root, &["commit", "-m", message])
}

pub fn pull(root: &Path) -> anyhow::Result<String> {
    // Merge (not rebase) so LaTeX conflicts are visible as conflict markers the editor can resolve.
    run_git(root, &["pull", "--no-edit", "--no-rebase"])
}

pub fn push(root: &Path) -> anyhow::Result<String> {
    let st = status(root);
    if st.upstream.is_none() {
        let remote = st.remotes.first().map(|r| r.0.clone()).ok_or_else(|| anyhow::anyhow!("No remote configured. Add a remote URL first."))?;
        run_git(root, &["push", "-u", &remote, &st.branch])
    } else {
        run_git(root, &["push"])
    }
}

fn reject_flag_arg(label: &str, val: &str) -> anyhow::Result<()> {
    let t = val.trim();
    if t.is_empty() || t.starts_with('-') {
        anyhow::bail!("Invalid {label}: cannot be empty or start with '-'");
    }
    Ok(())
}

pub fn set_remote(root: &Path, url: &str) -> anyhow::Result<String> {
    reject_flag_arg("remote URL", url)?;
    let url = url.trim();
    if run_git(root, &["remote", "get-url", "origin"]).is_ok() {
        run_git(root, &["remote", "set-url", "origin", "--", url])
    } else {
        run_git(root, &["remote", "add", "--", "origin", url])
    }
}

pub fn set_identity(root: &Path, name: &str, email: &str) -> anyhow::Result<String> {
    reject_flag_arg("user.name", name)?;
    reject_flag_arg("user.email", email)?;
    run_git(root, &["config", "--", "user.name", name.trim()])?;
    run_git(root, &["config", "--", "user.email", email.trim()])
}

pub fn clone(url: &str, projects_root: &Path) -> anyhow::Result<PathBuf> {
    reject_flag_arg("repository URL", url)?;
    let url = url.trim();
    std::fs::create_dir_all(projects_root)?;
    let name = url
        .trim_end_matches('/')
        .trim_end_matches(".git")
        .rsplit(['/', ':'])
        .next()
        .unwrap_or("cloned-project")
        .to_string();
    let dst = crate::project::unique_dir(projects_root, &name);
    run_git(projects_root, &["clone", "--", url, &dst.to_string_lossy()])?;
    Ok(dst)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Commit {
    pub hash: String,
    pub author: String,
    pub date: String,
    pub subject: String,
}

pub fn log(root: &Path, limit: usize) -> anyhow::Result<Vec<Commit>> {
    let out = run_git(root, &["log", &format!("-{limit}"), "--date=iso-strict", "--pretty=format:%h\x1f%an\x1f%ad\x1f%s"])?;
    Ok(out
        .lines()
        .filter_map(|l| {
            let p: Vec<&str> = l.split('\x1f').collect();
            (p.len() == 4).then(|| Commit { hash: p[0].into(), author: p[1].into(), date: p[2].into(), subject: p[3].into() })
        })
        .collect())
}

pub fn resolve(root: &Path, file: &str, side: &str) -> anyhow::Result<String> {
    let flag = if side == "theirs" { "--theirs" } else { "--ours" };
    run_git(root, &["checkout", flag, "--", file])?;
    run_git(root, &["add", "--", file])
}

/// Create a GitHub repository with the GitHub CLI and push the project.
pub fn publish_github(root: &Path, name: &str, private: bool) -> anyhow::Result<String> {
    reject_flag_arg("repository name", name)?;
    let name = name.trim();
    if !name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/')) {
        anyhow::bail!("Invalid GitHub repository name: {name}");
    }
    let gh = gh_exe().ok_or_else(|| anyhow::anyhow!("GitHub CLI (gh) is not installed. Install it or add a remote URL manually."))?;
    let mut cmd = std::process::Command::new(gh);
    cmd.args(["repo", "create", name, if private { "--private" } else { "--public" }, "--source", ".", "--push"])
        .current_dir(root)
        .stdin(std::process::Stdio::null());
    crate::util::hide_window_std(&mut cmd);
    let out = cmd.output()?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if !out.status.success() {
        anyhow::bail!("gh repo create failed: {}", text.trim());
    }
    Ok(text)
}
