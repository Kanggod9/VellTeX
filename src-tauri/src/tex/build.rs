//! Compile orchestrator — a fast, latexmk-compatible build driver written in Rust.
//!
//! Speed techniques:
//! * **Out-of-tree builds** in `util::local_dir()/builds/<key>` (no cloud-sync churn, aux files persist
//!   between compiles, so most incremental compiles need a single pass).
//! * **Content-hash rerun detection** (aux/toc/lof/lot/out/nav…) instead of time stamps — no wasted passes.
//! * **Signature-gated BibTeX/Biber/makeindex/makeglossaries** — only run when citations, .bib files or index
//!   entries actually changed.
//! * **Precompiled preamble** (pdfLaTeX + mylatexformat): the preamble is dumped into a format file once and
//!   reused until it changes — typically 40–80 % faster passes for heavy preambles.
//! * **Unwrapped logs** (`max_print_line=10000`) + `-file-line-error` for exact error locations.
//! * **Cancellation**: a newer compile request kills the running TeX process (and its children) immediately.

use super::distro::{tex_env, TexDistro, TEX_ENV_REMOVALS};
use vt_texlog::{parse_bibtex_log, parse_latex_log, LogEntry, LogLevel};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant, SystemTime};
use tokio::io::AsyncReadExt;
use tokio::sync::watch;

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CompileOptions {
    /// Project-relative main file, e.g. "main.tex".
    pub main_file: String,
    /// "pdflatex" | "xelatex" | "lualatex" | "latex"
    pub engine: String,
    /// "auto" | "bibtex" | "biber" | "none"
    pub bib_tool: String,
    /// Stop at the first error (Overleaf: "Stop on first error").
    pub halt_on_error: bool,
    /// Fast draft: one pass, graphics in draft mode, no bibliography/reruns.
    pub draft: bool,
    pub shell_escape: bool,
    /// Use the precompiled-preamble cache (pdfLaTeX only).
    pub fast_preamble: bool,
    /// Compile only these \include'd files (Focus mode).
    pub include_only: Option<Vec<String>>,
    pub max_passes: u32,
    pub timeout_secs: u64,
    /// Delete the build directory first (clean build).
    pub clean: bool,
}

impl Default for CompileOptions {
    fn default() -> Self {
        CompileOptions {
            main_file: "main.tex".into(),
            engine: "pdflatex".into(),
            bib_tool: "auto".into(),
            halt_on_error: false,
            draft: false,
            shell_escape: false,
            fast_preamble: true,
            include_only: None,
            max_passes: 5,
            timeout_secs: 300,
            clean: false,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PassInfo {
    pub tool: String,
    pub label: String,
    pub ms: u64,
    pub exit_code: Option<i32>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompileResult {
    /// "success" | "error" (PDF produced, but with errors) | "failure" (no PDF) | "cancelled" | "timeout"
    pub status: String,
    pub pdf: Option<String>,
    pub synctex: Option<String>,
    pub duration_ms: u64,
    pub passes: Vec<PassInfo>,
    pub entries: Vec<LogEntry>,
    pub errors: usize,
    pub warnings: usize,
    pub typesetting: usize,
    pub raw_log: String,
    pub bib_log: Option<String>,
    pub build_dir: String,
    pub output_files: Vec<String>,
    /// "used" | "off" | "pending" | "incompatible" | "unsupported"
    pub preamble_cache: String,
    pub engine: String,
    pub main_file: String,
    /// Directory TeX ran in (project root or the main file's folder, like Overleaf's `latexmk -cd`).
    pub tex_cwd: String,
    /// Tail of stdout, useful when TeX failed before writing a log.
    pub console_tail: String,
    pub page_count_hint: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub stage: String,
    pub pass: u32,
}

struct RunOutcome {
    code: Option<i32>,
    output: String,
    cancelled: bool,
    timed_out: bool,
    ms: u64,
}

/// Run one external tool with cancellation and a deadline.
async fn run_tool(
    program: &Path,
    args: &[String],
    cwd: &Path,
    env: &[(String, std::ffi::OsString)],
    cancel: &mut watch::Receiver<bool>,
    deadline: Instant,
) -> anyhow::Result<RunOutcome> {
    let t = Instant::now();
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for k in TEX_ENV_REMOVALS {
        cmd.env_remove(k);
    }
    for (k, v) in env {
        cmd.env(k, v);
    }
    crate::util::hide_window_tokio(&mut cmd);
    // Own process group, so cancellation can also stop anything TeX started (shell-escape, epstopdf…).
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = cmd
        .spawn()
        .map_err(|e| anyhow::anyhow!("failed to start {}: {e}", program.display()))?;
    let pid = child.id();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    const MAX_TOOL_OUTPUT: usize = 8 * 1024 * 1024;
    async fn read_capped<R: tokio::io::AsyncRead + Unpin>(pipe: Option<R>, cap: usize) -> Vec<u8> {
        let mut buf = Vec::new();
        let Some(mut s) = pipe else { return buf };
        let mut chunk = [0u8; 8192];
        loop {
            match s.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if buf.len() < cap {
                        let take = n.min(cap - buf.len());
                        buf.extend_from_slice(&chunk[..take]);
                    }
                    // Continue draining past `cap` so the child never blocks on a full pipe.
                }
            }
        }
        buf
    }
    let mut out_task = tokio::spawn(read_capped(stdout, MAX_TOOL_OUTPUT));
    let mut err_task = tokio::spawn(read_capped(stderr, MAX_TOOL_OUTPUT));

    let mut cancelled = false;
    let mut timed_out = false;
    let status = loop {
        tokio::select! {
            st = child.wait() => break st.ok(),
            changed = cancel.changed() => {
                if changed.is_err() || *cancel.borrow() {
                    cancelled = true;
                    break terminate(&mut child, pid).await;
                }
            }
            _ = tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)) => {
                timed_out = true;
                break terminate(&mut child, pid).await;
            }
        }
    };
    async fn finish_pipe(task: &mut tokio::task::JoinHandle<Vec<u8>>, bounded: bool) -> Vec<u8> {
        if bounded {
            match tokio::time::timeout(Duration::from_secs(2), &mut *task).await {
                Ok(Ok(buf)) => buf,
                _ => {
                    task.abort();
                    Vec::new()
                }
            }
        } else {
            task.await.unwrap_or_default()
        }
    }
    let bounded = cancelled || timed_out;
    let mut output = finish_pipe(&mut out_task, bounded).await;
    output.extend(finish_pipe(&mut err_task, bounded).await);
    Ok(RunOutcome {
        code: status.and_then(|s| s.code()),
        output: String::from_utf8_lossy(&output).to_string(),
        cancelled,
        timed_out,
        ms: t.elapsed().as_millis() as u64,
    })
}

/// Stop a running tool and everything it started, then reap it.
///
/// Windows: `taskkill /T /F` on the process tree. macOS/Linux: the tool runs in its own process
/// group (see `run_tool`); the group gets SIGTERM, up to 500 ms to exit, then SIGKILL.
async fn terminate(child: &mut tokio::process::Child, pid: Option<u32>) -> Option<std::process::ExitStatus> {
    #[cfg(unix)]
    if let Some(pid) = pid {
        signal_group(pid, libc::SIGTERM);
        let early = tokio::time::timeout(Duration::from_millis(500), child.wait()).await;
        // Children that ignored SIGTERM (or a leader that already exited) still share the group.
        signal_group(pid, libc::SIGKILL);
        if let Ok(st) = early {
            return st.ok();
        }
    }
    #[cfg(windows)]
    kill_tree(pid).await;
    let _ = child.start_kill();
    child.wait().await.ok()
}

/// Send `sig` to the process group led by `pid` (created with `process_group(0)`).
#[cfg(unix)]
fn signal_group(pid: u32, sig: libc::c_int) {
    let Ok(pgid) = libc::pid_t::try_from(pid) else { return };
    if pgid <= 1 {
        return;
    }
    // SAFETY: plain syscall; a negative pid addresses the process group. Errors (ESRCH) are ignored.
    unsafe {
        libc::kill(-pgid, sig);
    }
}

/// Kill a whole process tree asynchronously (shell-escape may have spawned children).
#[cfg(windows)]
async fn kill_tree(pid: Option<u32>) {
    if let Some(pid) = pid {
        let exe = crate::util::which("taskkill").unwrap_or_else(|| PathBuf::from("taskkill"));
        let mut c = tokio::process::Command::new(exe);
        c.args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        crate::util::hide_window_tokio(&mut c);
        let _ = tokio::time::timeout(Duration::from_secs(5), c.status()).await;
    }
}

/// Directory holding build outputs for a project.
pub fn build_dir_for(project_root: &Path) -> PathBuf {
    let name = project_root
        .file_name()
        .map(|n| n.to_string_lossy().chars().filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_').take(24).collect::<String>())
        .unwrap_or_default();
    crate::util::local_dir()
        .join("builds")
        .join(format!("{}-{}", name, crate::util::path_key(project_root)))
}

/// Recreate the project's folder structure inside the build dir (TeX writes `chapters/x.aux` for \include).
fn mirror_dirs(src: &Path, dst: &Path) {
    let walker = walkdir::WalkDir::new(src).max_depth(6).into_iter().filter_entry(|e| {
        let n = e.file_name().to_string_lossy();
        e.depth() == 0 || !(n.starts_with('.') || n == "node_modules" || n == "__pycache__")
    });
    for e in walker.flatten() {
        if e.file_type().is_dir() {
            if let Ok(rel) = e.path().strip_prefix(src) {
                if !rel.as_os_str().is_empty() {
                    let _ = std::fs::create_dir_all(dst.join(rel));
                }
            }
        }
    }
}

const AUX_EXTS: &[&str] = &["aux", "toc", "lof", "lot", "out", "nav", "snm", "thm", "loa", "lol", "brf", "mtc", "maf", "ptc", "listing"];

/// Hash of all auxiliary files that influence the next pass (skips `_view/` and hashes raw bytes).
fn aux_hash(bd: &Path) -> String {
    let mut h = blake3::Hasher::new();
    let mut files: Vec<PathBuf> = walkdir::WalkDir::new(bd)
        .max_depth(6)
        .into_iter()
        .filter_entry(|e| e.depth() == 0 || e.file_name() != "_view")
        .flatten()
        .filter(|e| e.file_type().is_file())
        .filter(|e| {
            e.path()
                .extension()
                .map(|x| AUX_EXTS.contains(&x.to_string_lossy().to_ascii_lowercase().as_str()))
                .unwrap_or(false)
        })
        .map(|e| e.into_path())
        .filter(|p| !p.file_name().map(|n| n.to_string_lossy().starts_with("vtpre-")).unwrap_or(false))
        .collect();
    files.sort();
    for f in files {
        h.update(f.to_string_lossy().as_bytes());
        if let Ok(b) = std::fs::read(&f) {
            // Ignore biblatex/hyperref lines that change on every run without affecting output.
            for line in b.split(|&c| c == b'\n') {
                let line = line.strip_suffix(b"\r").unwrap_or(line);
                if line.starts_with(b"\\abx@aux@refcontext") {
                    continue;
                }
                h.update(line);
                h.update(b"\n");
            }
        }
    }
    h.finalize().to_hex().to_string()
}

fn hash_file_into(h: &mut blake3::Hasher, p: &Path) {
    h.update(p.to_string_lossy().as_bytes());
    if let Ok(b) = std::fs::read(p) {
        h.update(&b);
    }
}

/// Collect all .aux files reachable from the main aux via \@input.
fn read_aux_tree(bd: &Path, aux: &Path, out: &mut String, depth: usize) {
    if depth > 8 {
        return;
    }
    let Ok(text) = std::fs::read_to_string(aux) else { return };
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("\\@input{") {
            let name = rest.trim_end_matches('}');
            read_aux_tree(bd, &bd.join(name), out, depth + 1);
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum BibTool {
    Bibtex,
    Biber,
}

fn find_bib_file(name: &str, dirs: &[&Path]) -> Option<PathBuf> {
    let n = if name.to_lowercase().ends_with(".bib") { name.to_string() } else { format!("{name}.bib") };
    for d in dirs {
        let p = d.join(&n);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// Decide whether a bibliography tool must run; returns the tool and the input signature.
fn bib_plan(bd: &Path, job: &str, tex_cwd: &Path, root: &Path, requested: &str) -> Option<(BibTool, String)> {
    let bcf = bd.join(format!("{job}.bcf"));
    let aux = bd.join(format!("{job}.aux"));
    let mut aux_text = String::new();
    read_aux_tree(bd, &aux, &mut aux_text, 0);
    let has_bibdata = aux_text.contains("\\bibdata{");
    let tool = match requested {
        "none" => return None,
        "bibtex" => BibTool::Bibtex,
        "biber" => BibTool::Biber,
        _ => {
            if bcf.is_file() && !has_bibdata {
                BibTool::Biber
            } else if has_bibdata {
                BibTool::Bibtex
            } else if bcf.is_file() {
                BibTool::Biber
            } else {
                return None;
            }
        }
    };
    let mut h = blake3::Hasher::new();
    match tool {
        BibTool::Bibtex => {
            if !has_bibdata {
                return None;
            }
            for line in aux_text.lines() {
                if line.starts_with("\\citation{") || line.starts_with("\\bibdata{") || line.starts_with("\\bibstyle{") {
                    h.update(line.as_bytes());
                    h.update(b"\n");
                    if let Some(list) = line.strip_prefix("\\bibdata{") {
                        for name in list.trim_end_matches('}').split(',') {
                            if let Some(p) = find_bib_file(name.trim(), &[tex_cwd, root, bd]) {
                                hash_file_into(&mut h, &p);
                            }
                        }
                    }
                    if let Some(st) = line.strip_prefix("\\bibstyle{") {
                        let p = tex_cwd.join(format!("{}.bst", st.trim_end_matches('}')));
                        if p.is_file() {
                            hash_file_into(&mut h, &p);
                        }
                    }
                }
            }
        }
        BibTool::Biber => {
            let Ok(text) = std::fs::read_to_string(&bcf) else { return None };
            h.update(text.as_bytes());
            static RE: once_cell::sync::Lazy<regex::Regex> =
                once_cell::sync::Lazy::new(|| regex::Regex::new(r"<bcf:datasource[^>]*>([^<]+)</bcf:datasource>").unwrap());
            for c in RE.captures_iter(&text) {
                let name = c[1].trim();
                let p = tex_cwd.join(name);
                if p.is_file() {
                    hash_file_into(&mut h, &p);
                } else if let Some(p) = find_bib_file(name, &[tex_cwd, root]) {
                    hash_file_into(&mut h, &p);
                }
            }
        }
    }
    Some((tool, h.finalize().to_hex().to_string()))
}

fn read_lossy(p: &Path) -> Option<String> {
    std::fs::read(p).ok().map(|b| String::from_utf8_lossy(&b).to_string())
}

/// Location of `\begin{document}` (byte offset) outside comments.
pub fn preamble_end(text: &str) -> Option<usize> {
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let code = strip_comment(line);
        if let Some(i) = code.find("\\begin{document}") {
            return Some(offset + i);
        }
        offset += line.len();
    }
    None
}

fn strip_comment(line: &str) -> &str {
    let b = line.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' {
            i += 2;
            continue;
        }
        if b[i] == b'%' {
            return &line[..i];
        }
        i += 1;
    }
    line
}

#[derive(Serialize, Deserialize, Default)]
struct FmtState {
    sig: String,
    status: String, // "ok" | "bad"
    name: String,
}

fn fmt_state_path(bd: &Path) -> PathBuf {
    bd.join("vtpre-state.json")
}

fn read_fmt_state(bd: &Path) -> FmtState {
    std::fs::read_to_string(fmt_state_path(bd))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn write_fmt_state(bd: &Path, st: &FmtState) {
    if let Ok(s) = serde_json::to_string(st) {
        let _ = std::fs::write(fmt_state_path(bd), s);
    }
}

/// Signature of everything that is baked into a precompiled preamble.
fn preamble_signature(distro: &TexDistro, main_abs: &Path, tex_cwd: &Path, project_root: &Path, preamble: &str, opts: &CompileOptions) -> String {
    let mut h = blake3::Hasher::new();
    h.update(distro.version_line.as_bytes());
    h.update(opts.engine.as_bytes());
    h.update(main_abs.to_string_lossy().as_bytes());
    h.update(preamble.as_bytes());
    h.update(if opts.shell_escape { b"se1" } else { b"se0" });
    // Local packages/classes/config files in `tex_cwd` and `project_root` can change the preamble's meaning.
    let mut scan_dirs = vec![tex_cwd];
    if project_root != tex_cwd {
        scan_dirs.push(project_root);
    }
    let mut local_files: Vec<PathBuf> = Vec::new();
    for dir in &scan_dirs {
        if let Ok(rd) = std::fs::read_dir(dir) {
            for e in rd.flatten() {
                let p = e.path();
                if p.extension()
                    .map(|ext| matches!(ext.to_string_lossy().to_lowercase().as_str(), "sty" | "cls" | "def" | "cfg" | "clo" | "ldf" | "fd"))
                    .unwrap_or(false)
                {
                    local_files.push(p);
                }
            }
        }
    }
    local_files.sort();
    local_files.dedup();
    for f in local_files {
        hash_file_into(&mut h, &f);
    }
    // Recursively follow \input/\include/\subfile and local \usepackage/\documentclass{subdir/...}.
    static INPUT_RE: once_cell::sync::Lazy<regex::Regex> =
        once_cell::sync::Lazy::new(|| regex::Regex::new(r"\\(?:input|include|subfile)\{([^}]+)\}").unwrap());
    static PKG_RE: once_cell::sync::Lazy<regex::Regex> =
        once_cell::sync::Lazy::new(|| regex::Regex::new(r"\\(?:usepackage|RequirePackage|documentclass)(?:\[[^\]]*\])?\{([^}]+)\}").unwrap());
    let mut visited = std::collections::HashSet::new();
    let mut stack = vec![preamble.to_string()];
    while let Some(src) = stack.pop() {
        if visited.len() >= 64 {
            break;
        }
        for line in src.lines() {
            let code = strip_comment(line);
            for c in INPUT_RE.captures_iter(code) {
                let n = c[1].trim();
                for dir in &scan_dirs {
                    let cand = dir.join(n);
                    let cand = if cand.is_file() { cand } else { dir.join(format!("{n}.tex")) };
                    if cand.is_file() && crate::util::is_within_dir(project_root, &cand, false) {
                        let key = crate::util::normalize_for_compare(&cand);
                        if visited.insert(key) {
                            hash_file_into(&mut h, &cand);
                            if let Some(child_text) = read_lossy(&cand) {
                                stack.push(child_text);
                            }
                        }
                        break;
                    }
                }
            }
            for c in PKG_RE.captures_iter(code) {
                for raw in c[1].split(',') {
                    let n = raw.trim();
                    if n.is_empty() {
                        continue;
                    }
                    for dir in &scan_dirs {
                        for ext in ["sty", "cls"] {
                            let cand = dir.join(format!("{n}.{ext}"));
                            if cand.is_file() && crate::util::is_within_dir(project_root, &cand, false) {
                                let key = crate::util::normalize_for_compare(&cand);
                                if visited.insert(key) {
                                    hash_file_into(&mut h, &cand);
                                    if let Some(child_text) = read_lossy(&cand) {
                                        stack.push(child_text);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    h.finalize().to_hex()[..16].to_string()
}

/// Preamble contents that are known not to survive format dumping (comments stripped).
fn preamble_dump_unsafe(preamble: &str) -> bool {
    for line in preamble.lines() {
        let p = strip_comment(line);
        if p.contains("filecontents")
            || p.contains("\\usepackage{minted}")
            || p.contains("{minted}")
            || p.contains("\\directlua")
            || p.contains("fontspec")
            || p.contains("\\usepackage{pythontex}")
            || p.contains("externalize")
        {
            return true;
        }
    }
    false
}

/// Everything needed to (re)build a precompiled preamble later, off the critical path.
#[derive(Clone)]
pub struct FmtJob {
    pub distro: TexDistro,
    pub project_root: PathBuf,
    pub tex_cwd: PathBuf,
    pub bd: PathBuf,
    pub main_name: String,
    pub sig: String,
    pub shell_escape: bool,
}

/// Build the precompiled preamble format with mylatexformat. Runs in the background.
pub async fn build_preamble_format(job: FmtJob) -> anyhow::Result<u64> {
    let t = Instant::now();
    let exe = job.distro.require("pdflatex")?;
    let name = format!("vtpre-{}", job.sig);
    let mut env = tex_env(&job.distro);
    let sep = if cfg!(windows) { ";" } else { ":" };
    env.push(("TEXFORMATS".into(), format!("{}{sep}", job.bd.display()).into()));
    if job.tex_cwd != job.project_root {
        env.push(("TEXINPUTS".into(), format!(".{sep}{}{sep}", job.project_root.display()).into()));
    }
    let mut args: Vec<String> = vec![
        "-ini".into(),
        "-interaction=nonstopmode".into(),
        "-halt-on-error".into(),
        format!("-jobname={name}"),
        format!("-output-directory={}", job.bd.display()),
    ];
    if job.shell_escape {
        args.push("-shell-escape".into());
    }
    args.extend([
        "&pdflatex".into(),
        "mylatexformat.ltx".into(),
        job.main_name.clone(),
    ]);
    let (_tx, mut rx) = watch::channel(false);
    let out = run_tool(&exe, &args, &job.tex_cwd, &env, &mut rx, Instant::now() + Duration::from_secs(180)).await?;
    let fmt = job.bd.join(format!("{name}.fmt"));
    let ok = out.code == Some(0) && fmt.is_file();
    write_fmt_state(
        &job.bd,
        &FmtState { sig: job.sig.clone(), status: if ok { "ok".into() } else { "bad".into() }, name: name.clone() },
    );
    // Remove stale formats from older preambles.
    if let Ok(rd) = std::fs::read_dir(&job.bd) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if n.starts_with("vtpre-") && !n.starts_with(&name) && n != "vtpre-state.json" {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    if !ok {
        anyhow::bail!("preamble format build failed (exit {:?})", out.code);
    }
    Ok(t.elapsed().as_millis() as u64)
}

/// Main entry point: compile a project.
#[allow(clippy::too_many_arguments)]
pub async fn compile(
    distro: &TexDistro,
    project_root: &Path,
    opts: &CompileOptions,
    mut cancel: watch::Receiver<bool>,
    progress: &(dyn Fn(Progress) + Send + Sync),
    fmt_job_out: &mut Option<FmtJob>,
) -> anyhow::Result<CompileResult> {
    let t0 = Instant::now();
    let deadline = t0 + Duration::from_secs(opts.timeout_secs.max(10));
    let main_abs = crate::util::resolve_in(project_root, &opts.main_file)?;
    if !main_abs.is_file() {
        anyhow::bail!("main file not found: {}", opts.main_file);
    }
    let tex_cwd = main_abs.parent().unwrap_or(project_root).to_path_buf();
    let main_name = main_abs.file_name().unwrap().to_string_lossy().to_string();
    let job = main_abs.file_stem().unwrap().to_string_lossy().to_string();
    let bd = build_dir_for(project_root);
    if opts.clean && bd.exists() {
        let _ = std::fs::remove_dir_all(&bd);
    }
    std::fs::create_dir_all(&bd)?;
    {
        let tc = tex_cwd.clone();
        let bd_c = bd.clone();
        let _ = tokio::task::spawn_blocking(move || mirror_dirs(&tc, &bd_c)).await;
    }

    let engine_name = match opts.engine.as_str() {
        "xelatex" | "lualatex" | "latex" | "pdflatex" => opts.engine.clone(),
        _ => "pdflatex".into(),
    };
    let engine = distro.require(&engine_name)?;

    let sep = if cfg!(windows) { ";" } else { ":" };
    let mut env = tex_env(distro);
    let mut search = format!("{}{sep}", tex_cwd.display());
    if tex_cwd != project_root {
        search = format!("{}{sep}{}{sep}", tex_cwd.display(), project_root.display());
    }
    env.push(("BIBINPUTS".into(), search.clone().into()));
    env.push(("BSTINPUTS".into(), search.clone().into()));
    env.push(("INDEXSTYLE".into(), search.clone().into()));
    if tex_cwd != project_root {
        env.push(("TEXINPUTS".into(), format!(".{sep}{}{sep}", project_root.display()).into()));
    }

    // Snapshot existing PDF and DVI metadata so a fast-failing compile cannot pass off stale output as fresh.
    let pdf_path = bd.join(format!("{job}.pdf"));
    let pdf_before: Option<(SystemTime, u64)> = std::fs::metadata(&pdf_path)
        .ok()
        .and_then(|m| m.modified().ok().map(|t| (t, m.len())));
    let dvi_path = bd.join(format!("{job}.dvi"));
    let dvi_before: Option<(SystemTime, u64)> = std::fs::metadata(&dvi_path)
        .ok()
        .and_then(|m| m.modified().ok().map(|t| (t, m.len())));
    if opts.bib_tool == "auto" {
        // Remove any stale `.bcf` from an earlier biblatex build so removing biblatex won't keep invoking biber.
        let _ = std::fs::remove_file(bd.join(format!("{job}.bcf")));
    }

    // Validate `include_only` entries before interpolating into TeX input commands.
    let safe_include_only = match &opts.include_only {
        Some(list) if !list.is_empty() => Some(validate_include_only(list)?),
        _ => None,
    };

    // ---- precompiled preamble decision ------------------------------------------------------------
    let main_text = read_lossy(&main_abs).unwrap_or_default();
    let has_include_only = safe_include_only.is_some();
    let mut preamble_cache = "off".to_string();
    let mut fmt_name: Option<String> = None;
    let mut fmt_sig: Option<String> = None;
    if opts.fast_preamble && !opts.draft && !has_include_only {
        if engine_name != "pdflatex" {
            preamble_cache = "unsupported".into();
        } else if let Some(end) = preamble_end(&main_text) {
            let preamble = &main_text[..end];
            if preamble_dump_unsafe(preamble) || (distro.kind != "texlive" && distro.kind != "miktex") {
                preamble_cache = "unsupported".into();
            } else {
                let sig = preamble_signature(distro, &main_abs, &tex_cwd, project_root, preamble, opts);
                let st = read_fmt_state(&bd);
                if st.sig == sig && st.status == "ok" && bd.join(format!("{}.fmt", st.name)).is_file() {
                    preamble_cache = "used".into();
                    fmt_name = Some(st.name);
                } else if st.sig == sig && st.status == "bad" {
                    preamble_cache = "incompatible".into();
                } else {
                    preamble_cache = "pending".into();
                }
                fmt_sig = Some(sig);
            }
        }
    }

    let mut passes: Vec<PassInfo> = Vec::new();
    let mut bib_entries: Vec<LogEntry> = Vec::new();
    let mut bib_log: Option<String> = None;
    let mut last_raw_log = String::new();
    let mut last_bib_sig_ran: Option<String> = None;
    let mut console_tail;
    let max_passes = if opts.draft { 1 } else { opts.max_passes.clamp(1, 10) };
    let mut pass_no = 0u32;
    let mut summary;

    let engine_args = |fmt: &Option<String>| -> Vec<String> {
        let mut a = vec![
            "-synctex=1".to_string(),
            "-interaction=nonstopmode".to_string(),
            "-file-line-error".to_string(),
            format!("-output-directory={}", bd.display()),
            format!("-jobname={job}"),
        ];
        if opts.halt_on_error {
            a.push("-halt-on-error".into());
        }
        if opts.shell_escape {
            a.push("-shell-escape".into());
        }
        if let Some(f) = fmt {
            a.push(format!("-fmt={f}"));
        }
        let mut prefix = String::new();
        if opts.draft {
            prefix.push_str("\\PassOptionsToPackage{draft}{graphicx}");
        }
        if let Some(list) = &safe_include_only {
            prefix.push_str(&format!("\\includeonly{{{}}}", list.join(",")));
        }
        if prefix.is_empty() {
            if main_name.starts_with('-') {
                a.push(format!("./{main_name}"));
            } else {
                a.push(main_name.clone());
            }
        } else {
            let safe_main = if main_name.starts_with('-') { format!("./{main_name}") } else { main_name.clone() };
            a.push(format!("{prefix}\\input{{{safe_main}}}"));
        }
        a
    };

    let mut use_fmt = fmt_name.clone();
    let mut fmt_env = env.clone();
    fmt_env.push(("TEXFORMATS".into(), format!("{}{sep}", bd.display()).into()));

    // Compute aux hash once before the loop and carry `after` forward into subsequent passes.
    let mut prev_aux = {
        let bd_c = bd.clone();
        tokio::task::spawn_blocking(move || aux_hash(&bd_c)).await.unwrap_or_default()
    };

    loop {
        pass_no += 1;
        let before = prev_aux;
        progress(Progress { stage: format!("{engine_name} (pass {pass_no})"), pass: pass_no });
        let args = engine_args(&use_fmt);
        let out = run_tool(&engine, &args, &tex_cwd, if use_fmt.is_some() { &fmt_env } else { &env }, &mut cancel, deadline).await?;
        passes.push(PassInfo {
            tool: engine_name.clone(),
            label: if use_fmt.is_some() { format!("{engine_name} (cached preamble)") } else { engine_name.clone() },
            ms: out.ms,
            exit_code: out.code,
        });
        console_tail = tail(&out.output, 4000);
        if out.cancelled || out.timed_out {
            return Ok(finish(
                if out.cancelled { "cancelled" } else { "timeout" },
                &bd, &job, &tex_cwd, project_root, t0, pdf_before, passes, Vec::new(), last_raw_log, bib_log, console_tail, preamble_cache, opts, &engine_name,
            ));
        }
        let raw = read_lossy(&bd.join(format!("{job}.log"))).unwrap_or_default();
        summary = parse_latex_log(&raw, &tex_cwd);
        last_raw_log = raw;

        // A cached preamble that misbehaves: fall back to a normal pass and remember it.
        if use_fmt.is_some() {
            let preamble_lines = main_text[..preamble_end(&main_text).unwrap_or(0)].lines().count() as u32;
            let has_preamble_err = summary.entries.iter().any(|e| {
                matches!(e.level, LogLevel::Error)
                    && e.file.as_deref().map(|f| f.ends_with(&main_name)).unwrap_or(false)
                    && e.line.map(|l| l <= preamble_lines).unwrap_or(false)
            });
            let suspicious = (last_raw_log.contains("mylatexformat") && summary.errors > 0)
                || has_preamble_err
                || (summary.fatal && summary.entries.iter().all(|e| !matches!(e.level, LogLevel::Error) || e.line.is_none()));
            if suspicious {
                if let Some(sig) = &fmt_sig {
                    write_fmt_state(&bd, &FmtState { sig: sig.clone(), status: "bad".into(), name: String::new() });
                }
                // Remove potentially corrupted `.aux` written by the failed cached-preamble pass.
                let _ = std::fs::remove_file(bd.join(format!("{job}.aux")));
                use_fmt = None;
                preamble_cache = "incompatible".into();
                pass_no -= 1;
                prev_aux = before;
                continue;
            }
        }

        if opts.draft || pass_no >= max_passes {
            break;
        }
        if opts.halt_on_error && summary.errors > 0 {
            break;
        }
        let dvi_fresh = engine_name == "latex" && is_file_fresh(&dvi_path, dvi_before, &last_raw_log);
        let produced_output = last_raw_log.contains("Output written on ") || dvi_fresh;
        if summary.fatal && !produced_output {
            break;
        }

        // ---- auxiliary tools -------------------------------------------------------------------
        let mut ran_tool = false;
        let bib_decision = {
            let bd_c = bd.clone();
            let job_c = job.clone();
            let tc = tex_cwd.clone();
            let pr = project_root.to_path_buf();
            let bt = opts.bib_tool.clone();
            tokio::task::spawn_blocking(move || bib_plan(&bd_c, &job_c, &tc, &pr, &bt)).await.ok().flatten()
        };
        if let Some((tool, sig)) = bib_decision {
            let sig_path = bd.join(format!("{job}.vt-bibsig"));
            let bbl = bd.join(format!("{job}.bbl"));
            let prev = std::fs::read_to_string(&sig_path).unwrap_or_default();
            // Only run BibTeX/Biber when `.bbl` is missing or input signature (.bcf/.aux/.bib) changed,
            // and never rerun the identical signature twice within one compile.
            if (prev != sig || !bbl.is_file()) && last_bib_sig_ran.as_deref() != Some(sig.as_str()) {
                let (name, exe_name) = match tool {
                    BibTool::Bibtex => ("bibtex", "bibtex"),
                    BibTool::Biber => ("biber", "biber"),
                };
                if let Some(exe) = distro.tool(exe_name).cloned() {
                    progress(Progress { stage: name.into(), pass: pass_no });
                    let (args, cwd): (Vec<String>, &Path) = match tool {
                        BibTool::Bibtex => (vec![job.clone()], &bd),
                        BibTool::Biber => (
                            vec![
                                format!("--input-directory={}", bd.display()),
                                format!("--output-directory={}", bd.display()),
                                job.clone(),
                            ],
                            &tex_cwd,
                        ),
                    };
                    let out = run_tool(&exe, &args, cwd, &env, &mut cancel, deadline).await?;
                    passes.push(PassInfo { tool: name.into(), label: name.into(), ms: out.ms, exit_code: out.code });
                    if out.cancelled || out.timed_out {
                        return Ok(finish(
                            if out.cancelled { "cancelled" } else { "timeout" },
                            &bd, &job, &tex_cwd, project_root, t0, pdf_before, passes, Vec::new(), last_raw_log, bib_log, console_tail, preamble_cache, opts, &engine_name,
                        ));
                    }
                    let blg = read_lossy(&bd.join(format!("{job}.blg"))).unwrap_or_else(|| out.output.clone());
                    bib_entries = parse_bibtex_log(&blg, &tex_cwd);
                    for e in bib_entries.iter_mut() {
                        e.source = name.into();
                    }
                    bib_log = Some(blg);
                    if out.code == Some(0) {
                        let _ = std::fs::write(&sig_path, &sig);
                    }
                    last_bib_sig_ran = Some(sig);
                    ran_tool = true;
                } else {
                    let mut entry = LogEntry::new(
                        LogLevel::Error,
                        format!("`{exe_name}` was not found in your TeX distribution. Install `{exe_name}` in Packages or change the bibliography tool in Project Settings."),
                    );
                    entry.source = name.into();
                    entry.missing_file = Some(exe_name.into());
                    bib_entries.push(entry);
                    last_bib_sig_ran = Some(sig);
                }
            }
        }
        // makeindex (imakeidx/makeidx)
        let idx = bd.join(format!("{job}.idx"));
        if idx.is_file() {
            let mut h = blake3::Hasher::new();
            hash_file_into(&mut h, &idx);
            let sig = h.finalize().to_hex().to_string();
            let sig_path = bd.join(format!("{job}.vt-idxsig"));
            if std::fs::read_to_string(&sig_path).unwrap_or_default() != sig {
                if let Some(exe) = distro.tool("makeindex").cloned() {
                    progress(Progress { stage: "makeindex".into(), pass: pass_no });
                    let out = run_tool(&exe, &[format!("{job}.idx")], &bd, &env, &mut cancel, deadline).await?;
                    passes.push(PassInfo { tool: "makeindex".into(), label: "makeindex".into(), ms: out.ms, exit_code: out.code });
                    if out.cancelled || out.timed_out {
                        return Ok(finish(
                            if out.cancelled { "cancelled" } else { "timeout" },
                            &bd, &job, &tex_cwd, project_root, t0, pdf_before, passes, Vec::new(), last_raw_log, bib_log, console_tail, preamble_cache, opts, &engine_name,
                        ));
                    }
                    if out.code == Some(0) {
                        let _ = std::fs::write(&sig_path, &sig);
                    }
                    ran_tool = true;
                }
            }
        }
        // glossaries
        let glo = bd.join(format!("{job}.glo"));
        let acn = bd.join(format!("{job}.acn"));
        if glo.is_file() || acn.is_file() {
            let mut h = blake3::Hasher::new();
            hash_file_into(&mut h, &glo);
            hash_file_into(&mut h, &acn);
            let sig = h.finalize().to_hex().to_string();
            let sig_path = bd.join(format!("{job}.vt-glosig"));
            if std::fs::read_to_string(&sig_path).unwrap_or_default() != sig {
                if let Some(exe) = distro.tool("makeglossaries").cloned() {
                    progress(Progress { stage: "makeglossaries".into(), pass: pass_no });
                    let out = run_tool(&exe, std::slice::from_ref(&job), &bd, &env, &mut cancel, deadline).await?;
                    passes.push(PassInfo { tool: "makeglossaries".into(), label: "makeglossaries".into(), ms: out.ms, exit_code: out.code });
                    if out.cancelled || out.timed_out {
                        return Ok(finish(
                            if out.cancelled { "cancelled" } else { "timeout" },
                            &bd, &job, &tex_cwd, project_root, t0, pdf_before, passes, Vec::new(), last_raw_log, bib_log, console_tail, preamble_cache, opts, &engine_name,
                        ));
                    }
                    if out.code == Some(0) {
                        let _ = std::fs::write(&sig_path, &sig);
                    }
                    ran_tool = true;
                }
            }
        }

        let after = {
            let bd_c = bd.clone();
            tokio::task::spawn_blocking(move || aux_hash(&bd_c)).await.unwrap_or_default()
        };
        let again = ran_tool || summary.rerun_needed || after != before;
        prev_aux = after;
        if !again {
            break;
        }
    }

    // DVI route: latex -> dvipdfmx (only when a fresh `.dvi` was produced by this compile)
    if engine_name == "latex" && is_file_fresh(&dvi_path, dvi_before, &last_raw_log) {
        if let Some(exe) = distro.tool("dvipdfmx").cloned() {
            progress(Progress { stage: "dvipdfmx".into(), pass: pass_no });
            let pdf = bd.join(format!("{job}.pdf"));
            let out = run_tool(
                &exe,
                &["-o".into(), pdf.to_string_lossy().to_string(), dvi_path.to_string_lossy().to_string()],
                &tex_cwd,
                &env,
                &mut cancel,
                deadline,
            )
            .await?;
            passes.push(PassInfo { tool: "dvipdfmx".into(), label: "dvipdfmx".into(), ms: out.ms, exit_code: out.code });
            if out.cancelled || out.timed_out {
                return Ok(finish(
                    if out.cancelled { "cancelled" } else { "timeout" },
                    &bd, &job, &tex_cwd, project_root, t0, pdf_before, passes, Vec::new(), last_raw_log, bib_log, console_tail, preamble_cache, opts, &engine_name,
                ));
            }
        }
    }

    // Schedule a precompiled-preamble build when the preamble is clean and not cached yet.
    if preamble_cache == "pending" {
        let preamble_lines = main_text[..preamble_end(&main_text).unwrap_or(0)].lines().count() as u32;
        let preamble_errors = summary.entries.iter().any(|e| {
            matches!(e.level, LogLevel::Error)
                && (e.line.map(|l| l <= preamble_lines).unwrap_or(true) && e.file.as_deref().map(|f| f.ends_with(&main_name)).unwrap_or(true))
        });
        if !preamble_errors && !summary.fatal {
            if let Some(sig) = fmt_sig.clone() {
                *fmt_job_out = Some(FmtJob {
                    distro: distro.clone(),
                    project_root: project_root.to_path_buf(),
                    tex_cwd: tex_cwd.clone(),
                    bd: bd.clone(),
                    main_name: main_name.clone(),
                    sig,
                    shell_escape: opts.shell_escape,
                });
            }
        }
    }

    let mut entries = summary.entries;
    entries.extend(bib_entries);
    let status = "done";
    let pr = project_root.to_path_buf();
    let opts_c = opts.clone();
    let res = tokio::task::spawn_blocking(move || {
        finish(status, &bd, &job, &tex_cwd, &pr, t0, pdf_before, passes, entries, last_raw_log, bib_log, console_tail, preamble_cache, &opts_c, &engine_name)
    })
    .await?;
    Ok(res)
}

fn tail(s: &str, n: usize) -> String {
    if s.len() <= n {
        return s.to_string();
    }
    let mut start = s.len() - n;
    while !s.is_char_boundary(start) {
        start += 1;
    }
    s[start..].to_string()
}

fn normalize_rel_join(prefix: &str, rel: &str) -> String {
    let combined = format!("{prefix}/{rel}").replace('\\', "/");
    let mut segs: Vec<&str> = Vec::new();
    for s in combined.split('/') {
        match s {
            "" | "." => {}
            ".." => {
                if matches!(segs.last(), Some(last) if *last != "..") {
                    segs.pop();
                } else {
                    segs.push("..");
                }
            }
            other => segs.push(other),
        }
    }
    segs.join("/")
}

#[allow(clippy::too_many_arguments)]
fn finish(
    status: &str,
    bd: &Path,
    job: &str,
    tex_cwd: &Path,
    project_root: &Path,
    t0: Instant,
    pdf_before: Option<(SystemTime, u64)>,
    passes: Vec<PassInfo>,
    mut entries: Vec<LogEntry>,
    raw_log: String,
    bib_log: Option<String>,
    console_tail: String,
    preamble_cache: String,
    opts: &CompileOptions,
    engine: &str,
) -> CompileResult {
    // Make entry paths project-relative when TeX ran in a subfolder.
    if tex_cwd != project_root {
        let prefix = crate::util::rel_path(project_root, tex_cwd);
        for e in entries.iter_mut() {
            if let Some(f) = &e.file {
                let is_win_drive = f.as_bytes().get(1) == Some(&b':') && f.as_bytes()[0].is_ascii_alphabetic();
                if !is_win_drive && !Path::new(f).is_absolute() && !f.starts_with('/') {
                    e.file = Some(normalize_rel_join(&prefix, f));
                }
            }
        }
    }
    // Deduplicate entries BEFORE tallying errors/warnings/typesetting counts.
    let mut seen: BTreeMap<String, ()> = BTreeMap::new();
    entries.retain(|e| {
        let k = format!("{:?}|{:?}|{:?}|{}", e.level, e.file, e.line, e.message);
        seen.insert(k, ()).is_none()
    });
    let errors = entries.iter().filter(|e| matches!(e.level, LogLevel::Error)).count();
    let warnings = entries.iter().filter(|e| matches!(e.level, LogLevel::Warning)).count();
    let typesetting = entries.iter().filter(|e| matches!(e.level, LogLevel::Typesetting)).count();

    let pdf_path = bd.join(format!("{job}.pdf"));
    let synctex = [bd.join(format!("{job}.synctex.gz")), bd.join(format!("{job}.synctex"))]
        .into_iter()
        .find(|p| p.is_file())
        .map(|p| p.to_string_lossy().to_string());
    let pdf_ok = std::fs::metadata(&pdf_path)
        .ok()
        .map(|m| {
            if m.len() == 0 {
                return false;
            }
            match (pdf_before, m.modified().ok()) {
                (Some((old_t, old_len)), Some(new_t)) => {
                    new_t != old_t || m.len() != old_len || (engine != "latex" && raw_log.contains("Output written on "))
                }
                (None, _) => true,
                (Some(_), None) => raw_log.contains("Output written on "),
            }
        })
        .unwrap_or(false);
    let status = match status {
        "done" => {
            if !pdf_ok {
                "failure"
            } else if errors > 0 {
                "error"
            } else {
                "success"
            }
        }
        s => s,
    };
    // Hand the viewer a private copy so the next compile can never truncate a PDF that is being read.
    let pdf = if pdf_ok && (status == "success" || status == "error") {
        static VIEW_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let view_dir = bd.join("_view");
        let _ = std::fs::create_dir_all(&view_dir);
        let seq = VIEW_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let name = format!("{job}-{}-{seq}.pdf", crate::util::now_ms());
        let dst = view_dir.join(&name);
        if std::fs::copy(&pdf_path, &dst).is_ok() {
            // Keep the 3 newest copies for this job (ordered by mtime).
            let job_prefix = format!("{job}-");
            if let Ok(rd) = std::fs::read_dir(&view_dir) {
                let mut v: Vec<(SystemTime, PathBuf)> = rd
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(&job_prefix)))
                    .map(|p| {
                        let mt = std::fs::metadata(&p).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
                        (mt, p)
                    })
                    .collect();
                v.sort_by_key(|(mt, _)| *mt);
                if v.len() > 3 {
                    for (_, old) in &v[..v.len() - 3] {
                        let _ = std::fs::remove_file(old);
                    }
                }
            }
            Some(dst.to_string_lossy().to_string())
        } else {
            Some(pdf_path.to_string_lossy().to_string())
        }
    } else {
        None
    };
    let mut output_files: Vec<String> = std::fs::read_dir(bd)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
                .map(|e| e.file_name().to_string_lossy().to_string())
                .filter(|n| n.starts_with(job) && !n.ends_with(".vt-bibsig") && !n.ends_with(".vt-idxsig") && !n.ends_with(".vt-glosig"))
                .collect()
        })
        .unwrap_or_default();
    output_files.sort();
    let page_count_hint = {
        static RE: once_cell::sync::Lazy<regex::Regex> =
            once_cell::sync::Lazy::new(|| regex::Regex::new(r"Output written on .*?\((\d+) pages?").unwrap());
        RE.captures(&raw_log).and_then(|c| c[1].parse().ok())
    };
    CompileResult {
        status: status.into(),
        pdf,
        synctex,
        duration_ms: t0.elapsed().as_millis() as u64,
        passes,
        errors,
        warnings,
        typesetting,
        entries,
        raw_log,
        bib_log,
        build_dir: bd.to_string_lossy().to_string(),
        output_files,
        preamble_cache,
        engine: engine.into(),
        main_file: opts.main_file.clone(),
        tex_cwd: tex_cwd.to_string_lossy().to_string(),
        console_tail,
        page_count_hint,
    }
}

pub(crate) fn validate_include_only(list: &[String]) -> anyhow::Result<Vec<String>> {
    let mut out = Vec::with_capacity(list.len());
    for raw in list {
        let item = raw.trim();
        if item.is_empty()
            || item.starts_with('-')
            || item.contains("..")
            || Path::new(item).is_absolute()
            || item.chars().any(|c| c.is_control() || matches!(c, '\\' | '{' | '}' | '%' | '#' | '~' | ','))
        {
            anyhow::bail!("invalid includeOnly entry: {raw}");
        }
        out.push(item.to_string());
    }
    Ok(out)
}

fn is_file_fresh(path: &Path, before: Option<(SystemTime, u64)>, raw_log: &str) -> bool {
    std::fs::metadata(path)
        .ok()
        .map(|m| {
            if m.len() == 0 {
                return false;
            }
            match (before, m.modified().ok()) {
                (Some((old_t, old_len)), Some(new_t)) => {
                    new_t != old_t || m.len() != old_len || raw_log.contains("Output written on ")
                }
                (None, _) => true,
                (Some(_), None) => raw_log.contains("Output written on "),
            }
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn finds_begin_document_outside_comments() {
        let t = "\\documentclass{article}\n% \\begin{document}\n\\usepackage{x}\n\\begin{document}\nHi\n";
        let i = preamble_end(t).unwrap();
        assert!(t[i..].starts_with("\\begin{document}"));
        assert!(t[..i].contains("usepackage"));
    }

    #[test]
    fn preamble_dump_unsafe_ignores_comments() {
        assert!(!preamble_dump_unsafe("\\documentclass{article}\n% \\usepackage{minted}\n"));
        assert!(preamble_dump_unsafe("\\documentclass{article}\n\\usepackage{minted}\n"));
    }

    #[test]
    fn normalize_rel_join_collapses_parent_segments() {
        assert_eq!(normalize_rel_join("chapters", "../shared/macros.tex"), "shared/macros.tex");
        assert_eq!(normalize_rel_join("sub/dir", "./sec1.tex"), "sub/dir/sec1.tex");
    }

    #[test]
    fn validate_include_only_blocks_tex_injection_and_traversal() {
        assert_eq!(validate_include_only(&["chapters/ch1".into(), "sec_2".into()]).unwrap(), vec!["chapters/ch1", "sec_2"]);
        for bad in [
            "",
            "-flag",
            "../secret",
            "a}\\write18{calc}",
            "a,b",
            "a%comment",
            "a#1",
        ] {
            assert!(validate_include_only(&[bad.into()]).is_err(), "should reject {bad:?}");
        }
    }
}
