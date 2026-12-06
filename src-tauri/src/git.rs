//! Git / GitHub collaboration through the system `git` (and optional `gh`) executables.
//! Authentication is delegated to git's credential helper (Git Credential Manager on Windows, the
//! macOS keychain helper, or whatever the user configured), so GitHub sign-in uses the normal flow.

use serde::Serialize;
use std::path::{Path, PathBuf};

fn git_exe() -> anyhow::Result<PathBuf> {
    static GIT: parking_lot::RwLock<Option<PathBuf>> = parking_lot::RwLock::new(None);
    if let Some(p) = GIT.read().clone() {
        if p.is_file() {
            return Ok(p);
        }
    }
    if let Some(p) = crate::util::which("git") {
        *GIT.write() = Some(p.clone());
        return Ok(p);
    }
    anyhow::bail!("{GIT_MISSING}")
}

#[cfg(windows)]
const GIT_MISSING: &str = "Git is not installed. Install it from https://git-scm.com/download/win";
#[cfg(target_os = "macos")]
const GIT_MISSING: &str = "Git is not installed. Install the Xcode Command Line Tools (run `xcode-select --install` in Terminal) or `brew install git`.";
#[cfg(not(any(windows, target_os = "macos")))]
const GIT_MISSING: &str = "Git is not installed. Install it with your package manager (e.g. `sudo apt install git`).";

fn gh_exe() -> Option<PathBuf> {
    static GH: parking_lot::RwLock<Option<PathBuf>> = parking_lot::RwLock::new(None);
    if let Some(p) = GH.read().clone() {
        if p.is_file() {
            return Some(p);
        }
    }
    let found = crate::util::which("gh");
    if let Some(ref p) = found {
        *GH.write() = Some(p.clone());
    }
    found
}

pub fn run_git(cwd: &Path, args: &[&str]) -> anyhow::Result<String> {
    use std::io::Read;
    const MAX_GIT_BYTES: u64 = 16 * 1024 * 1024;
    const GIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);
    let exe = git_exe()?;
    let mut cmd = std::process::Command::new(exe);
    cmd.args(["-c", "core.quotepath=false"])
        .args(args)
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .env("LC_ALL", "C")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "auto");
    crate::util::hide_window_std(&mut cmd);
    let mut child = cmd.spawn()?;
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let t_out = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(s) = stdout_pipe {
            let _ = s.take(MAX_GIT_BYTES).read_to_end(&mut buf);
        }
        buf
    });
    let t_err = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(s) = stderr_pipe {
            let _ = s.take(MAX_GIT_BYTES).read_to_end(&mut buf);
        }
        buf
    });
    let start = std::time::Instant::now();
    let status = loop {
        if let Some(st) = child.try_wait()? {
            break st;
        }
        if start.elapsed() >= GIT_TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            drop(t_out);
            drop(t_err);
            anyhow::bail!("git {} timed out after {}s", args.first().unwrap_or(&""), GIT_TIMEOUT.as_secs());
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    };
    let stdout = String::from_utf8_lossy(&t_out.join().unwrap_or_default()).to_string();
    let stderr = String::from_utf8_lossy(&t_err.join().unwrap_or_default()).to_string();
    if !status.success() {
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
    if let Ok(out) = run_git(root, &["-c", "core.fsmonitor=false", "status", "--porcelain=v1", "-z", "-b", "-uall"]) {
        parse_porcelain_z(&out, &mut st);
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

pub(crate) fn parse_porcelain_z(out: &str, st: &mut GitStatus) {
    let mut entries = out.split('\0');
    while let Some(entry) = entries.next() {
        if entry.is_empty() {
            continue;
        }
        if let Some(b) = entry.strip_prefix("## ") {
            // "main...origin/main [ahead 1, behind 2]" or "No commits yet on main" or "Initial commit on main"
            let b = b
                .strip_prefix("No commits yet on ")
                .or_else(|| b.strip_prefix("Initial commit on "))
                .unwrap_or(b);
            let (head, rest) = b.split_once(' ').unwrap_or((b, ""));
            let (branch, up) = head.split_once("...").map(|(a, b)| (a, Some(b))).unwrap_or((head, None));
            st.branch = branch.to_string();
            st.upstream = up.map(|s| s.to_string());
            if let Some(a) = rest.split("ahead ").nth(1) {
                st.ahead = a.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().unwrap_or(0);
            }
            if let Some(a) = rest.split("behind ").nth(1) {
                st.behind = a.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().unwrap_or(0);
            }
            continue;
        }
        if entry.len() < 4 || entry.as_bytes()[2] != b' ' {
            continue;
        }
        let code = &entry[..2];
        let path = entry[3..].to_string();
        // In porcelain v1 -z mode, rename/copy entries are followed by a second NUL-terminated
        // record containing the original path; `path` is already the destination path.
        if code.bytes().any(|b| b == b'R' || b == b'C') {
            let _ = entries.next();
        }
        let conflicted = matches!(code, "UU" | "AA" | "DD" | "AU" | "UA" | "DU" | "UD");
        st.files.push(GitFile { path, status: code.to_string(), conflicted });
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_status() -> GitStatus {
        GitStatus {
            is_repo: true,
            git_available: true,
            branch: String::new(),
            upstream: None,
            ahead: 0,
            behind: 0,
            files: vec![],
            remotes: vec![],
            user_name: String::new(),
            user_email: String::new(),
            gh_available: false,
        }
    }

    #[test]
    fn parse_porcelain_z_handles_initial_commit_and_spaced_renames() {
        let mut st = empty_status();
        let sample = "## Initial commit on main\0R  new name with spaces.tex\0old name.tex\0 M chapters/ch 1.tex\0?? figs/a b.png\0";
        parse_porcelain_z(sample, &mut st);
        assert_eq!(st.branch, "main");
        assert_eq!(st.files.len(), 3);
        assert_eq!(st.files[0].path, "new name with spaces.tex");
        assert_eq!(st.files[0].status, "R ");
        assert_eq!(st.files[1].path, "chapters/ch 1.tex");
        assert_eq!(st.files[1].status, " M");
        assert_eq!(st.files[2].path, "figs/a b.png");
        assert_eq!(st.files[2].status, "??");
    }

    #[test]
    fn parse_porcelain_z_handles_upstream_ahead_behind() {
        let mut st = empty_status();
        let sample = "## main...origin/main [ahead 2, behind 1]\0UU conflict.tex\0";
        parse_porcelain_z(sample, &mut st);
        assert_eq!(st.branch, "main");
        assert_eq!(st.upstream.as_deref(), Some("origin/main"));
        assert_eq!(st.ahead, 2);
        assert_eq!(st.behind, 1);
        assert_eq!(st.files[0].status, "UU");
    }
}
