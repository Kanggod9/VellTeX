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
//!
//! Every tool is started by [`run_tool`] through a [`Runner`], which runs it on this computer or in a Docker
//! container (`tex::sandbox`). Paths handed to a tool must come from [`Runner::path`], and paths read from
//! its output must go through [`Runner::to_host`].

use super::distro::{tex_env, TexDistro, TEX_ENV_REMOVALS};
use super::sandbox::{Runner, CACHE_DIR_NAME, KILLED, MEMORY_LIMIT};
use vt_texlog::{parse_bibtex_log, parse_latex_log, LogEntry, LogLevel};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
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
    /// The tools ran in the sandbox (`tex::sandbox`).
    pub sandbox: bool,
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

/// Run one external tool with cancellation and a deadline, where `runner` says.
#[allow(clippy::too_many_arguments)]
async fn run_tool(
    runner: &Runner,
    progress: &(dyn Fn(Progress) + Send + Sync),
    program: &Path,
    args: &[String],
    cwd: &Path,
    env: &[(String, std::ffi::OsString)],
    cancel: &mut watch::Receiver<bool>,
    deadline: Instant,
) -> anyhow::Result<RunOutcome> {
    let t = Instant::now();
    let run = runner.prepare(program, args, cwd, env, deadline.saturating_duration_since(t))?;
    let mut cmd = tokio::process::Command::new(&run.program);
    cmd.args(&run.args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for k in TEX_ENV_REMOVALS {
        cmd.env_remove(k);
    }
    if run.container.is_none() {
        for (k, v) in env {
            cmd.env(k, v);
        }
    }
    if let Some(p) = &run.path {
        cmd.env("PATH", p);
    }
    crate::util::hide_window_tokio(&mut cmd);
    // Own process group, so cancellation can also stop anything TeX started (shell-escape, epstopdf…).
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = cmd
        .spawn()
        .map_err(|e| anyhow::anyhow!("failed to start {}: {e}", run.program.display()))?;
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
    // Containers start in a fraction of a second. Docker Desktop, however, first asks the user before it
    // shares a new folder, and until then the command just waits.
    let mut held_up = false;
    let mut look = Box::pin(tokio::time::sleep(Duration::from_secs(4)));
    let mut looked = run.container.is_none();
    let status = loop {
        tokio::select! {
            st = child.wait() => break st.ok(),
            _ = &mut look, if !looked => {
                looked = true;
                if let Some(name) = &run.container {
                    held_up = !runner.started(name).await;
                    if held_up {
                        progress(Progress { stage: "docker-permission".into(), pass: 0 });
                    }
                }
            }
            changed = cancel.changed() => {
                if changed.is_err() || *cancel.borrow() {
                    cancelled = true;
                    break stop_run(runner, run.container.as_deref(), &mut child, pid).await;
                }
            }
            _ = tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)) => {
                timed_out = true;
                if held_up {
                    held_up = match &run.container {
                        Some(name) => !runner.started(name).await,
                        None => false,
                    };
                }
                break stop_run(runner, run.container.as_deref(), &mut child, pid).await;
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
    if timed_out && held_up {
        return Err(super::sandbox::no_answer().into());
    }
    let bounded = cancelled || timed_out;
    let mut output = finish_pipe(&mut out_task, bounded).await;
    output.extend(finish_pipe(&mut err_task, bounded).await);
    let code = status.and_then(|s| s.code());
    let output = String::from_utf8_lossy(&output).to_string();
    runner.settle(if bounded { None } else { code }, &output).await?;
    Ok(RunOutcome {
        code,
        output: runner.to_host(&output).into_owned(),
        cancelled,
        timed_out,
        ms: t.elapsed().as_millis() as u64,
    })
}

/// Stop a tool that `run_tool` started, in its container if it has one.
async fn stop_run(runner: &Runner, container: Option<&str>, child: &mut tokio::process::Child, pid: Option<u32>) -> Option<std::process::ExitStatus> {
    let Some(name) = container else { return terminate(child, pid).await };
    let removed = runner.stop(name).await;
    let st = terminate(child, pid).await;
    if !removed {
        // `docker run` may have been about to create the container when it was stopped.
        tokio::time::sleep(Duration::from_millis(300)).await;
        runner.stop(name).await;
    }
    st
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

/// Hash of all auxiliary files that influence the next pass (skips `_view/` and font caches, hashes raw bytes).
fn aux_hash(bd: &Path) -> String {
    let mut h = blake3::Hasher::new();
    let mut files: Vec<PathBuf> = walkdir::WalkDir::new(bd)
        .max_depth(6)
        .into_iter()
        .filter_entry(|e| e.depth() == 0 || (e.file_name() != "_view" && e.file_name() != CACHE_DIR_NAME))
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

fn read_and_hash(h: &mut blake3::Hasher, p: &Path) -> Option<Vec<u8>> {
    h.update(p.to_string_lossy().as_bytes());
    let b = std::fs::read(p).ok()?;
    h.update(&b);
    Some(b)
}

fn hash_file_into(h: &mut blake3::Hasher, p: &Path) {
    let _ = read_and_hash(h, p);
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
    std::fs::read(p).ok().map(decode_lossy)
}

fn decode_lossy(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

fn preamble_input(h: &mut blake3::Hasher, path: &Path) -> Option<String> {
    // Follow dependencies in the same bytes we hashed. Preserve the second
    // read attempt when the first one failed (e.g. a transient file lock).
    let bytes = read_and_hash(h, path).or_else(|| {
        // read_and_hash has already included the path.
        let retry = std::fs::read(path).ok()?;
        h.update(&retry);
        Some(retry)
    })?;
    Some(decode_lossy(bytes))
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

// Keep the exact preamble bytes for cache identity. In particular, different
// letters in a Latin-1 source can decode to the same replacement character.
// The body is not part of the signature and can be much larger than the header.
fn read_preamble(mut source: impl std::io::BufRead) -> std::io::Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    loop {
        let start = bytes.len();
        if source.read_until(b'\n', &mut bytes)? == 0 {
            return Ok(None);
        }
        let line = &bytes[start..];
        if !line.contains(&b'\\') {
            continue;
        }
        let end = match std::str::from_utf8(line) {
            Ok(s) => preamble_end(s),
            Err(_) => {
                // Delimiters, escapes and comments are ASCII. Retain the original
                // byte offsets even on a mixed-encoding line with the delimiter.
                let ascii: String = line.iter().map(|&b| if b.is_ascii() { char::from(b) } else { '?' }).collect();
                preamble_end(&ascii)
            }
        };
        if let Some(end) = end {
            bytes.truncate(start + end);
            return Ok(Some(bytes));
        }
    }
}

fn main_preamble(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    read_preamble(std::io::BufReader::new(std::fs::File::open(path)?))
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
    #[serde(default)]
    inputs: Option<FmtInputs>,
}

// Keep the signature and name readable by older VellTeX versions. A format
// without this information predates the page-state repair and needs one rebuild.
#[derive(Serialize, Deserialize)]
struct FmtInputs {
    revision: u32,
    engine: PathBuf,
    bytes: u64,
    digest: Option<String>,
    // Additional project files actually opened by TeX, e.g. macro-expanded
    // inputs not covered by the static preamble signature.
    extra: BTreeMap<String, String>,
}

const FMT_REVISION: u32 = 1;

fn project_input_hash(root: &Path, rel: &str) -> Option<String> {
    let path = crate::util::resolve_in(root, rel).ok()?;
    if !path.is_file() {
        return None;
    }
    file_hash(&path)
}

fn file_hash(path: &Path) -> Option<String> {
    let mut hash = blake3::Hasher::new();
    hash.update_reader(std::fs::File::open(path).ok()?).ok()?;
    Some(hash.finalize().to_hex().to_string())
}

impl FmtState {
    fn current(&self, root: &Path, bd: &Path, engine: &Path, sig: &str) -> bool {
        let Some(inputs) = &self.inputs else { return false };
        if self.sig != sig || inputs.revision != FMT_REVISION || inputs.engine != engine {
            return false;
        }
        if self.status == "ok" {
            if self.name != format!("vtpre-{sig}") {
                return false;
            }
            let path = bd.join(format!("{}.fmt", self.name));
            if !std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_file() && m.len() > 0 && m.len() == inputs.bytes) {
                return false;
            }
            // A damaged or overwritten format may still be loadable, including
            // when the file size and timestamp have been preserved.
            if inputs.digest.is_none() || file_hash(&path) != inputs.digest {
                return false;
            }
        }
        inputs.extra.iter().all(|(rel, hash)| project_input_hash(root, rel).as_ref() == Some(hash))
    }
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

fn write_fmt_state(bd: &Path, st: &FmtState) -> anyhow::Result<()> {
    crate::util::write_atomic(&fmt_state_path(bd), &serde_json::to_vec(st)?)
}

/// Signature of everything that is baked into a precompiled preamble.
fn preamble_signature(distro: &TexDistro, main_abs: &Path, tex_cwd: &Path, project_root: &Path, preamble: impl AsRef<[u8]>, opts: &CompileOptions) -> String {
    scan_preamble(distro, main_abs, tex_cwd, project_root, preamble.as_ref(), opts).0
}

fn scan_preamble(
    distro: &TexDistro, main_abs: &Path, tex_cwd: &Path, project_root: &Path, preamble: &[u8], opts: &CompileOptions,
) -> (String, HashSet<String>) {
    let mut h = blake3::Hasher::new();
    h.update(distro.version_line.as_bytes());
    h.update(opts.engine.as_bytes());
    h.update(main_abs.to_string_lossy().as_bytes());
    h.update(preamble);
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
    for f in &local_files {
        if crate::util::is_within_dir(project_root, f, false) && f.is_file() {
            hash_file_into(&mut h, f);
        }
    }
    // Recursively follow \input/\include/\subfile and local \usepackage/\documentclass{subdir/...}.
    static INPUT_RE: once_cell::sync::Lazy<regex::Regex> =
        once_cell::sync::Lazy::new(|| regex::Regex::new(r"\\(?:input|include|subfile)\{([^}]+)\}").unwrap());
    static PKG_RE: once_cell::sync::Lazy<regex::Regex> =
        once_cell::sync::Lazy::new(|| regex::Regex::new(r"\\(?:usepackage|RequirePackage|documentclass)(?:\[[^\]]*\])?\{([^}]+)\}").unwrap());
    let mut visited = HashSet::new();
    let mut stack = vec![String::from_utf8_lossy(preamble).into_owned()];
    while let Some(src) = stack.pop() {
        if visited.len() >= 64 {
            break;
        }
        // Stripping comments removes only a suffix of each line. A file without
        // either pattern cannot add dependencies. Its bytes are already hashed.
        if !INPUT_RE.is_match(&src) && !PKG_RE.is_match(&src) {
            continue;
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
                            if let Some(child_text) = preamble_input(&mut h, &cand) {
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
                                    if let Some(child_text) = preamble_input(&mut h, &cand) {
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
    visited.extend(local_files.iter().map(|p| crate::util::normalize_for_compare(p)));
    (h.finalize().to_hex()[..16].to_string(), visited)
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

impl FmtJob {
    // Editors, collaborators and file watchers can all write between the
    // foreground compile and this job. Never label a newer preamble with an
    // older signature, including when the user later undoes the edit.
    fn check_inputs(&self) -> anyhow::Result<HashSet<String>> {
        let main = self.tex_cwd.join(&self.main_name);
        anyhow::ensure!(crate::util::is_within_dir(&self.project_root, &main, false), "main file moved");
        let preamble = main_preamble(&main)?.ok_or_else(|| anyhow::anyhow!("preamble changed"))?;
        let opts = CompileOptions { shell_escape: self.shell_escape, ..Default::default() };
        let (sig, known) = scan_preamble(&self.distro, &main, &self.tex_cwd, &self.project_root, &preamble, &opts);
        anyhow::ensure!(self.sig == sig, "preamble changed");
        Ok(known)
    }

    fn recorded_inputs(&self, fls: &str, mut known: HashSet<String>) -> anyhow::Result<BTreeMap<String, String>> {
        let mut extra = BTreeMap::new();
        known.insert(crate::util::normalize_for_compare(&self.tex_cwd.join(&self.main_name)));
        for file in fls.lines().filter_map(|line| line.strip_prefix("INPUT ")) {
            // A recorder file is generated from untrusted TeX. It must never
            // authorize a read outside the project, even after a link changes.
            let mut path = self.tex_cwd.join(file).components().collect::<PathBuf>();
            // A nested main file may read ../shared.tex. Resolve the parent
            // only under the project. Never follow links while collapsing ..
            // and never canonicalize arbitrary absolute paths from the recorder.
            if path.components().any(|c| c == std::path::Component::ParentDir) {
                let Some(p) = self.project_parent_input(&path) else { continue };
                path = p;
            }
            if !crate::util::is_within_dir(&self.project_root, &path, false)
                || !known.insert(crate::util::normalize_for_compare(&path))
            {
                continue;
            }
            let rel = crate::util::rel_path(&self.project_root, &path);
            let hash = project_input_hash(&self.project_root, &rel).ok_or_else(|| anyhow::anyhow!("preamble dependency changed"))?;
            extra.insert(rel, hash);
        }
        Ok(extra)
    }

    fn project_parent_input(&self, path: &Path) -> Option<PathBuf> {
        use std::path::Component;
        let mut out = self.project_root.clone();
        for part in path.strip_prefix(&self.project_root).ok()?.components() {
            match part {
                Component::Normal(name) => out.push(name),
                Component::CurDir => {}
                Component::ParentDir => {
                    if !crate::util::is_within_dir(&self.project_root, &out, false)
                        || !std::fs::symlink_metadata(&out).ok()?.is_dir()
                    {
                        return None;
                    }
                    out.pop();
                }
                _ => return None,
            }
        }
        Some(out)
    }
}

fn stale_format_file(file: &str, current: &str) -> bool {
    let Some((stem, ext)) = file.rsplit_once('.') else { return false };
    let Some(sig) = stem.strip_prefix("vtpre-") else { return false };
    stem != current && sig.len() == 16 && sig.bytes().all(|b| b.is_ascii_hexdigit()) && matches!(ext, "fmt" | "fls" | "log")
}

/// A LaTeX class can leave writes and colour specials on the still-empty
/// first page. To finish that page at \dump, pdfTeX appends an empty line,
/// fill glue and a forced penalty (-2^30). LaTeX normally stores that whole
/// artificial page in \@holdpg. It then reappears at the first float, and
/// the real first page also loses its previous depth.
///
/// Intercept only that final penalty during format generation. Preserve the
/// pre-existing nodes without the synthetic line, its topskip and fill. At
/// load time restore the exact output routine (including its group), page
/// state and pending material before mylatexformat starts reading the file.
/// The command is constant. The source name remains a separate argument.
const PREAMBLE_BOOTSTRAP: &str = concat!(
    r"\makeatletter",
    r"\let\VellTeX@dump\dump",
    r"\def\dump{",
        r"\let\dump\VellTeX@dump",
        r"\ifvmode\ifdim\pagegoal=\maxdimen\ifvoid\@holdpg",
            r"\edef\VellTeX@output{\the\output}",
            r"\ifx\VellTeX@output\@empty\else",
                r"\edef\VellTeX@restore{",
                    r"\ifnum\lastnodetype=13 \penalty\the\lastpenalty\relax\fi",
                    r"\prevdepth=\the\prevdepth\relax}",
                r"\output{",
                    r"\ifnum\outputpenalty=-1073741824 ",
                        r"\global\deadcycles=0 ",
                        r"\global\setbox\@holdpg=\vbox{\unvbox255\unskip\setbox0=\lastbox\unskip}",
                    r"\else\VellTeX@output\fi}",
                r"\everyjob\expandafter{\expandafter\VellTeX@resume\the\everyjob}",
            r"\fi",
        r"\fi\fi\fi",
        r"\dump}",
    r"\def\VellTeX@resume{",
        r"\expandafter\output\VellTeX@output",
        r"\ifvbox\@holdpg\unvbox\@holdpg\fi",
        r"\VellTeX@restore}",
    r"\makeatother\input mylatexformat.ltx",
);

/// Build the precompiled preamble format with mylatexformat. Runs in the background.
pub async fn build_preamble_format(job: FmtJob) -> anyhow::Result<u64> {
    let t = Instant::now();
    let exe = job.distro.require("pdflatex")?;
    job.check_inputs()?;
    let name = format!("vtpre-{}", job.sig);
    let runner = Runner::new(&job.distro, &job.project_root, &job.bd);
    let mut env = tex_env(&job.distro);
    let sep = runner.list_sep();
    env.push(("TEXFORMATS".into(), format!("{}{sep}", runner.path(&job.bd)).into()));
    if job.tex_cwd != job.project_root {
        env.push(("TEXINPUTS".into(), format!(".{sep}{}{sep}", runner.path(&job.project_root)).into()));
    }
    let mut args: Vec<String> = vec![
        "-ini".into(),
        "-interaction=nonstopmode".into(),
        "-halt-on-error".into(),
        format!("-jobname={name}"),
        format!("-output-directory={}", runner.path(&job.bd)),
    ];
    if job.shell_escape {
        args.push("-shell-escape".into());
    }
    let recorder = job.bd.join(format!("{name}.fls"));
    let fmt = job.bd.join(format!("{name}.fmt"));
    let old_fmt = file_stamp(&fmt);
    let old_recorder = file_stamp(&recorder);
    if job.distro.kind == "texlive" {
        args.push("-recorder".into());
    }
    args.extend([
        "&pdflatex".into(),
        PREAMBLE_BOOTSTRAP.into(),
        job.main_name.clone(),
    ]);
    // A changed recorded dependency can keep the same static signature. If
    // this build is interrupted, no old record may point to the new bytes.
    if read_fmt_state(&job.bd).sig == job.sig {
        write_fmt_state(&job.bd, &FmtState::default())?;
    }
    let (_tx, mut rx) = watch::channel(false);
    let started = SystemTime::now();
    let out = run_tool(&runner, &|_| {}, &exe, &args, &job.tex_cwd, &env, &mut rx, Instant::now() + Duration::from_secs(180)).await?;
    anyhow::ensure!(!out.timed_out && !out.cancelled, "preamble format build interrupted");
    let known = job.check_inputs()?;
    let bytes = std::fs::symlink_metadata(&fmt).ok().filter(|m| m.is_file()).map_or(0, |m| m.len());
    let ok = out.code == Some(0) && bytes != 0;
    let digest = if ok {
        anyhow::ensure!(file_stamp(&fmt) != old_fmt, "format was not rewritten");
        Some(file_hash(&fmt).ok_or_else(|| anyhow::anyhow!("unreadable preamble format"))?)
    } else {
        None
    };
    let extra = if job.distro.kind == "texlive" && file_stamp(&recorder).is_some() && file_stamp(&recorder) != old_recorder {
        anyhow::ensure!(std::fs::symlink_metadata(&recorder)?.is_file(), "invalid preamble recorder");
        let fls = read_lossy(&recorder).ok_or_else(|| anyhow::anyhow!("missing preamble recorder"))?;
        job.recorded_inputs(&runner.to_host(&fls), known)?
    } else {
        anyhow::ensure!(!ok || job.distro.kind != "texlive", "preamble recorder was not rewritten");
        BTreeMap::new()
    };
    // Recorder-only dependencies were unknown before TeX read them. A concurrent
    // edit must not associate the old contents with a hash of the newer file.
    for rel in extra.keys() {
        let path = crate::util::resolve_in(&job.project_root, rel)?;
        anyhow::ensure!(std::fs::metadata(path)?.modified()? <= started, "preamble dependency modified during format build");
    }
    let inputs = Some(FmtInputs { revision: FMT_REVISION, engine: exe, bytes, digest, extra });
    write_fmt_state(
        &job.bd,
        &FmtState { sig: job.sig.clone(), status: if ok { "ok".into() } else { "bad".into() }, name: name.clone(), inputs },
    )?;
    // Remove stale formats from older preambles.
    if let Ok(rd) = std::fs::read_dir(&job.bd) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if stale_format_file(&n, &name) {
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
    let runner = Runner::new(distro, project_root, &bd);
    {
        let r = runner.clone();
        tokio::task::spawn_blocking(move || r.prepare_build_dir()).await??;
    }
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

    let sep = runner.list_sep();
    let mut env = tex_env(distro);
    let mut search = format!("{}{sep}", runner.path(&tex_cwd));
    if tex_cwd != project_root {
        search = format!("{}{sep}{}{sep}", runner.path(&tex_cwd), runner.path(project_root));
    }
    env.push(("BIBINPUTS".into(), search.clone().into()));
    env.push(("BSTINPUTS".into(), search.clone().into()));
    env.push(("INDEXSTYLE".into(), search.clone().into()));
    if tex_cwd != project_root {
        env.push(("TEXINPUTS".into(), format!(".{sep}{}{sep}", runner.path(project_root)).into()));
    }

    // Snapshot existing PDF and DVI metadata so a fast-failing compile cannot pass off stale output as fresh.
    let pdf_path = bd.join(format!("{job}.pdf"));
    let pdf_before = file_stamp(&pdf_path);
    let dvi_path = bd.join(format!("{job}.dvi"));
    let dvi_before = file_stamp(&dvi_path);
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
    let mut preamble_lines = 0;
    let has_include_only = safe_include_only.is_some();
    let mut preamble_cache = "off".to_string();
    let mut fmt_name: Option<String> = None;
    let mut fmt_sig: Option<String> = None;
    if opts.fast_preamble && !opts.draft && !has_include_only {
        if engine_name != "pdflatex" {
            preamble_cache = "unsupported".into();
        } else if let Ok(Some(bytes)) = main_preamble(&main_abs) {
            let preamble = String::from_utf8_lossy(&bytes);
            if preamble_dump_unsafe(&preamble) || (distro.kind != "texlive" && distro.kind != "miktex") {
                preamble_cache = "unsupported".into();
            } else {
                preamble_lines = preamble.lines().count() as u32;
                // An unknown engine is compiled using the pdfLaTeX fallback.
                // The background job must hash the same effective engine.
                let effective = CompileOptions { shell_escape: opts.shell_escape, ..Default::default() };
                let sig = preamble_signature(distro, &main_abs, &tex_cwd, project_root, &bytes, &effective);
                let st = read_fmt_state(&bd);
                let current = st.current(project_root, &bd, &engine, &sig);
                if current && st.status == "ok" {
                    preamble_cache = "used".into();
                    fmt_name = Some(st.name);
                } else if current && st.status == "bad" {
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
            format!("-output-directory={}", runner.path(&bd)),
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
    let mut check_plain_retry = false;
    let log_path = bd.join(format!("{job}.log"));
    let mut fmt_env = env.clone();
    fmt_env.push(("TEXFORMATS".into(), format!("{}{sep}", runner.path(&bd)).into()));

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
        let log_before = file_stamp(&log_path);
        let out = run_tool(&runner, progress, &engine, &args, &tex_cwd, if use_fmt.is_some() { &fmt_env } else { &env }, &mut cancel, deadline).await?;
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
        // A truncated or unreadable format can abort TeX before it even opens
        // the job log. An old "Output written" line is not evidence of success.
        let early_failure = out.code != Some(0)
            && !out.output.contains("Transcript written on ")
            && !is_file_fresh(&log_path, log_before, "");
        let raw = if early_failure { String::new() } else { read_lossy(&log_path).unwrap_or_default() };
        let raw = runner.to_host(&raw).into_owned();
        summary = parse_latex_log(&raw, &tex_cwd);
        last_raw_log = raw;
        if early_failure {
            summary.fatal = true;
            summary.errors += 1;
            summary.entries.push(LogEntry::new(LogLevel::Error, format!("{engine_name} exited before writing the log.")));
        } else if out.code != Some(0) && summary.errors == 0 {
            // A crash can leave a fresh log without a TeX diagnostic. Allow the
            // normal plain retry, but never build a format from a failed run.
            summary.fatal = true;
        }
        if runner.sandboxed() && out.code == Some(KILLED) {
            summary.fatal = true;
            summary.errors += 1;
            summary.entries.push(LogEntry::new(LogLevel::Error, format!("{engine_name} was stopped in the sandbox, most likely because it ran out of memory. The limit is {MEMORY_LIMIT}, or whatever Docker itself has if that is less.")));
        }

        // A cached preamble that misbehaves: fall back to a normal pass and remember it.
        if use_fmt.is_some() {
            let has_preamble_err = summary.entries.iter().any(|e| {
                matches!(e.level, LogLevel::Error)
                    && e.file.as_deref().map(|f| f.ends_with(&main_name)).unwrap_or(false)
                    && e.line.map(|l| l <= preamble_lines).unwrap_or(false)
            });
            let suspicious = early_failure || (last_raw_log.contains("mylatexformat") && summary.errors > 0)
                || has_preamble_err
                || (summary.fatal && summary.entries.iter().all(|e| !matches!(e.level, LogLevel::Error) || e.line.is_none()));
            if suspicious {
                if !early_failure {
                    // Only a pass which ran could have damaged the aux file.
                    let _ = std::fs::remove_file(bd.join(format!("{job}.aux")));
                }
                use_fmt = None;
                check_plain_retry = !early_failure;
                preamble_cache = if early_failure { "pending" } else { "incompatible" }.into();
                pass_no -= 1;
                prev_aux = before;
                continue;
            }
        } else if check_plain_retry {
            // A body typo can appear with and without the format. Only retire
            // the format if the same input succeeded without it.
            check_plain_retry = false;
            if out.code == Some(0) && summary.errors == 0 && !summary.fatal {
                let mut st = read_fmt_state(&bd);
                if fmt_sig.as_ref() == Some(&st.sig) {
                    st.status = "bad".into();
                    let _ = write_fmt_state(&bd, &st);
                }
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
                                format!("--input-directory={}", runner.path(&bd)),
                                format!("--output-directory={}", runner.path(&bd)),
                                job.clone(),
                            ],
                            &tex_cwd,
                        ),
                    };
                    let out = run_tool(&runner, progress, &exe, &args, cwd, &env, &mut cancel, deadline).await?;
                    passes.push(PassInfo { tool: name.into(), label: name.into(), ms: out.ms, exit_code: out.code });
                    if out.cancelled || out.timed_out {
                        return Ok(finish(
                            if out.cancelled { "cancelled" } else { "timeout" },
                            &bd, &job, &tex_cwd, project_root, t0, pdf_before, passes, Vec::new(), last_raw_log, bib_log, console_tail, preamble_cache, opts, &engine_name,
                        ));
                    }
                    let blg = read_lossy(&bd.join(format!("{job}.blg"))).unwrap_or_else(|| out.output.clone());
                    let blg = runner.to_host(&blg).into_owned();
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
                    let out = run_tool(&runner, progress, &exe, &[format!("{job}.idx")], &bd, &env, &mut cancel, deadline).await?;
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
                    let out = run_tool(&runner, progress, &exe, std::slice::from_ref(&job), &bd, &env, &mut cancel, deadline).await?;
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
                &runner,
                progress,
                &exe,
                &["-o".into(), runner.path(&pdf), runner.path(&dvi_path)],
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
        if let Err(e) = runner.localize_synctex(&job) {
            eprintln!("SyncTeX data keeps the sandbox's paths: {e:#}");
        }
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

// A killed engine can leave a non-empty PDF, even one mentioned in the log.
// Check only the header and final block of TeX output, not every page.
fn pdf_has_markers(path: &Path) -> std::io::Result<bool> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path)?;
    let mut header = [0; 5];
    file.read_exact(&mut header)?;
    if &header != b"%PDF-" {
        return Ok(false);
    }
    let mut tail = [0; 1024];
    let len = file.metadata()?.len();
    let n = len.min(tail.len() as u64) as usize;
    file.seek(SeekFrom::Start(len - n as u64))?;
    file.read_exact(&mut tail[..n])?;
    Ok(tail[..n].trim_ascii_end().ends_with(b"%%EOF"))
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
    // Only the final engine pass counts. A failed cached pass can be
    // superseded by a successful plain retry. DVI conversion must also succeed.
    let last_engine = passes.iter().rev().find(|p| p.tool == engine);
    let converter = passes.last().filter(|p| p.tool == "dvipdfmx");
    let failed = last_engine.into_iter().chain(converter).find(|p| p.exit_code != Some(0));
    let pdf_path = bd.join(format!("{job}.pdf"));
    let evidence = if engine != "latex" && failed.is_none() { raw_log.as_str() } else { "" };
    let fresh = status == "done" && is_file_fresh(&pdf_path, pdf_before, evidence);
    let pdf_ok = fresh && pdf_has_markers(&pdf_path).unwrap_or(false);
    if status == "done" && !entries.iter().any(|e| e.level == LogLevel::Error) {
        if let Some(pass) = failed {
            let message = match pass.exit_code {
                Some(code) => format!("{} exited with code {code}.", pass.tool),
                None => format!("{} terminated without an exit code.", pass.tool),
            };
            entries.push(LogEntry::new(LogLevel::Error, message));
        } else if fresh && !pdf_ok {
            entries.push(LogEntry::new(LogLevel::Error, "The output PDF is incomplete or unreadable."));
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

    let synctex = [bd.join(format!("{job}.synctex.gz")), bd.join(format!("{job}.synctex"))]
        .into_iter()
        .find(|p| p.is_file())
        .map(|p| p.to_string_lossy().to_string());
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
        sandbox: false,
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

fn file_stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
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

    const COMPLETE: &[u8] = b"%PDF-1.5\n...\n%%EOF\r\n";

    fn finish_fixture(
        status: &str,
        steps: &[(&str, Option<i32>)],
        bytes: &[u8],
        unchanged: bool,
        entries: Vec<LogEntry>,
    ) -> CompileResult {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let bd = std::env::temp_dir().join(format!("vt-output-{}-{}-{seq}", std::process::id(), crate::util::now_ms()));
        std::fs::create_dir(&bd).unwrap();
        let file = bd.join("main.pdf");
        std::fs::write(&file, bytes).unwrap();
        let before = if unchanged { Some(file_stamp(&file).unwrap()) } else { None };
        let passes = steps.iter().map(|&(tool, exit_code)| PassInfo {
            tool: tool.into(), label: tool.into(), ms: 1, exit_code,
        }).collect();
        let result = finish(
            status, &bd, "main", &bd, &bd, Instant::now(), before, passes, entries,
            "Output written on main.pdf (1 page).".into(), None, String::new(), "off".into(),
            &CompileOptions::default(), steps[0].0,
        );
        if let Some(view) = &result.pdf {
            assert!(Path::new(view).starts_with(bd.join("_view")));
            assert_eq!(std::fs::read(view).unwrap(), bytes);
        } else {
            assert!(!bd.join("_view").exists());
        }
        std::fs::remove_dir_all(bd).unwrap();
        result
    }

    #[test]
    fn incomplete_pdf_never_reaches_the_viewer_even_with_a_success_log() {
        for bytes in [b"%PD".as_slice(), b"%PDF-1.7\n...", b"junk\n%%EOF\n", b"%PDF-1.7\n%%EOF\npartial"] {
            for exit in [Some(0), Some(29), None] {
                let r = finish_fixture("done", &[("pdflatex", exit)], bytes, false, vec![]);
                assert_eq!(r.status, "failure");
                assert!(r.pdf.is_none());
                assert_eq!(r.errors, 1);
            }
        }
    }

    #[test]
    fn failed_final_engine_or_converter_is_an_error_with_a_complete_preview() {
        let latex = ("latex", Some(0));
        for steps in [
            vec![("pdflatex", Some(29))],
            vec![("xelatex", None)],
            vec![("lualatex", Some(0)), ("lualatex", Some(1))],
            vec![latex, ("dvipdfmx", Some(1))],
            vec![("latex", Some(1)), ("dvipdfmx", Some(0))],
        ] {
            let r = finish_fixture("done", &steps, COMPLETE, false, vec![]);
            assert_eq!(r.status, "error");
            assert_eq!(r.errors, 1);
            assert!(r.pdf.is_some());
            let stale = finish_fixture("done", &steps, COMPLETE, true, vec![]);
            assert_eq!(stale.status, "failure");
            assert!(stale.pdf.is_none());
        }
        let diagnostic = LogEntry::new(LogLevel::Error, "Undefined control sequence.");
        let r = finish_fixture("done", &[("pdflatex", Some(1))], COMPLETE, false, vec![diagnostic.clone()]);
        assert_eq!(r.entries, vec![diagnostic]);
        assert_eq!(r.status, "error");
        assert!(r.pdf.is_some());
    }

    #[test]
    fn recovered_preamble_and_cancelled_compiles_keep_their_final_status() {
        let mut large = b"%PDF-1.5\n".to_vec();
        large.resize(8192, b'x');
        large.extend_from_slice(b"\n%%EOF\n");
        let steps = [("pdflatex", Some(1)), ("pdflatex", Some(0))];
        let r = finish_fixture("done", &steps, &large, false, vec![]);
        assert_eq!(r.status, "success");
        assert_eq!(r.errors, 0);
        assert!(r.pdf.is_some());
        for status in ["cancelled", "timeout"] {
            let r = finish_fixture(status, &[("pdflatex", None)], COMPLETE, false, vec![]);
            assert_eq!(r.status, status);
            assert_eq!(r.errors, 0);
            assert!(r.pdf.is_none());
        }
    }

    fn test_distro() -> TexDistro {
        TexDistro {
            kind: "texlive".into(),
            name: "Fixture".into(),
            version_line: "test".into(),
            bin_dir: PathBuf::new(),
            root: None,
            bundled: false,
            tools: Default::default(),
            texmf_local: None,
            system_packaged: false,
            sandbox: None,
        }
    }

    #[test]
    fn preamble_signature_preserves_raw_bytes_order_cycles_and_invalidation() {
        let root = std::env::temp_dir().join(format!("vt-preamble-{}-{}", std::process::id(), crate::util::now_ms()));
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(root.join("parts")).unwrap();
        let main = root.join("main.tex");
        let preamble = "\\input{parts/base}\n% \\input{ignored}\n\\usepackage{parts/local}\n";
        let files = [
            ("class.cfg", &b"local config"[..]),
            ("parts/base.tex", &b"\xff\n\\input{parts/inner}\n"[..]),
            ("parts/local.sty", &b"\\input{parts/base}"[..]),
            ("parts/inner.tex", &b"\\input{parts/base}"[..]),
        ];
        let mut expected = blake3::Hasher::new();
        expected.update(b"testpdflatex");
        expected.update(main.to_string_lossy().as_bytes());
        expected.update(preamble.as_bytes());
        expected.update(b"se0");
        for (name, data) in files {
            let path = root.join(name);
            std::fs::write(&path, data).unwrap();
            expected.update(path.to_string_lossy().as_bytes());
            expected.update(data);
        }
        let signature = || preamble_signature(&test_distro(), &main, &root, &root, preamble, &CompileOptions::default());
        let first = signature();
        assert_eq!(first, expected.finalize().to_hex()[..16]);
        std::fs::write(root.join("ignored.tex"), "ignored").unwrap();
        assert_eq!(signature(), first);
        std::fs::write(root.join("parts/inner.tex"), "\\input{parts/next}").unwrap();
        assert_ne!(signature(), first);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn preamble_reader_keeps_offsets_and_stops_before_the_body() {
        for prefix in [
            "", "line\n", "中文 \r\n% \\begin{document}\r\n", "é\\% ", "x \\\\% \\begin{document}\n",
            "\\newcommand{\\test}{β}%\r\n\\pagestyle{plain} ",
        ] {
            let input = format!("{prefix}\\begin{{document}} here\nbody\n");
            assert_eq!(preamble_end(&input), Some(prefix.len()));
            for n in [1, 9, 8192] {
                let r = std::io::BufReader::with_capacity(n, input.as_bytes());
                assert_eq!(read_preamble(r).unwrap().unwrap(), prefix.as_bytes());
            }
        }
        let mut bytes = &b"%\xfe\\begin{document}\r\n\xe9\\%\\begin{document}\xff\r\nbody"[..];
        assert_eq!(read_preamble(&mut bytes).unwrap().unwrap(), b"%\xfe\\begin{document}\r\n\xe9\\%");
        assert_eq!(bytes, b"body");
        assert!(read_preamble(&b"% \\begin{document}\nmissing"[..]).unwrap().is_none());
        assert!(read_preamble(&b""[..]).unwrap().is_none());
        // An arbitrarily large body after the header must not be scanned.
        let mut text = b"abc\n\\begin{document}\n".to_vec();
        text.resize(1 << 20, b'x');
        let mut large = std::io::Cursor::new(text);
        let reader = std::io::BufReader::with_capacity(64, &mut large);
        assert_eq!(read_preamble(reader).unwrap().unwrap(), b"abc\n");
        assert_eq!(large.position(), 64);
    }

    #[test]
    fn queued_format_rejects_changed_legacy_source_even_when_lossy_text_matches() {
        let root = std::env::temp_dir().join(format!("vt-encoding-{}-{}", std::process::id(), crate::util::now_ms()));
        std::fs::create_dir(&root).unwrap();
        let main = root.join("main.tex");
        let first = b"\\def\\title{caf\xe9}\n\\begin{document}\nBody";
        let second = b"\\def\\title{caf\xe8}\n\\begin{document}\nBody";
        assert_eq!(String::from_utf8_lossy(first), String::from_utf8_lossy(second));
        std::fs::write(&main, first).unwrap();
        let distro = test_distro();
        let signature = |distro: &TexDistro| {
            let raw = main_preamble(&main).unwrap().unwrap();
            preamble_signature(distro, &main, &root, &root, raw, &CompileOptions::default())
        };
        let sig = signature(&distro);
        let job = FmtJob {
            distro, project_root: root.clone(), tex_cwd: root.clone(), bd: root.join("out"),
            main_name: "main.tex".into(), sig, shell_escape: false,
        };
        assert!(job.check_inputs().is_ok());
        std::fs::write(&main, second).unwrap();
        assert_ne!(signature(&job.distro), job.sig);
        assert!(job.check_inputs().is_err());
        std::fs::write(&main, [first.as_slice(), b"\n\xe8"].concat()).unwrap();
        assert_eq!(signature(&job.distro), job.sig);
        assert!(job.check_inputs().is_ok());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn queued_format_can_follow_body_edits_but_not_changed_inputs() {
        let root = std::env::temp_dir().join(format!("vt-fmt-job-{}-{}", std::process::id(), crate::util::now_ms()));
        std::fs::create_dir(&root).unwrap();
        let cwd = root.join("nested");
        std::fs::create_dir(&cwd).unwrap();
        let main = cwd.join("paper.tex");
        let pre = "\\documentclass{article}\n\\input{defs}\n";
        std::fs::write(&main, format!("{pre}\\begin{{document}}\nOriginal")).unwrap();
        std::fs::write(root.join("defs.tex"), "A").unwrap();
        let distro = test_distro();
        let sig = preamble_signature(&distro, &main, &cwd, &root, pre, &CompileOptions::default());
        let job = FmtJob {
            distro, project_root: root.clone(), tex_cwd: cwd, bd: root.join("out"),
            main_name: "paper.tex".into(), sig, shell_escape: false,
        };
        assert!(job.check_inputs().is_ok());
        std::fs::write(&main, format!("{pre}\\begin{{document}}\nRevised")).unwrap();
        assert!(job.check_inputs().is_ok());
        std::fs::write(root.join("defs.tex"), "B").unwrap();
        assert!(job.check_inputs().is_err());
        std::fs::write(root.join("defs.tex"), "A").unwrap();
        std::fs::write(&main, format!("{pre}\\relax\n\\begin{{document}}\nRevised")).unwrap();
        assert!(job.check_inputs().is_err());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn recorded_preamble_inputs_cover_expanded_names_and_reject_invalid_state() {
        let root = std::env::temp_dir().join(format!("vt-fls-{}-{}", std::process::id(), crate::util::now_ms()));
        std::fs::create_dir(&root).unwrap();
        let bd = root.join("out");
        std::fs::create_dir(&bd).unwrap();
        let file = root.join("macro name.tex");
        std::fs::write(&file, "before").unwrap();
        let job = FmtJob {
            distro: test_distro(), project_root: root.clone(), tex_cwd: root.clone(), bd: bd.clone(),
            main_name: "main.tex".into(), sig: "0123456789abcdef".into(), shell_escape: false,
        };
        let fls = "PWD .\r\nINPUT ./main.tex\r\nINPUT defs.tex\nINPUT ./macro name.tex\r\nINPUT macro name.tex\nINPUT ../other.tex\nOUTPUT log\n";
        let known = HashSet::from([crate::util::normalize_for_compare(&root.join("defs.tex"))]);
        let extra = job.recorded_inputs(fls, known).unwrap();
        assert_eq!(extra.keys().collect::<Vec<_>>(), ["macro name.tex"]);
        let nested = FmtJob { tex_cwd: bd.clone(), ..job.clone() };
        let parent = nested.recorded_inputs("INPUT ../macro name.tex\nINPUT ../../other.tex\n", HashSet::new()).unwrap();
        assert_eq!(parent, extra);
        let engine = Path::new("pdflatex");
        let name = format!("vtpre-{}", job.sig);
        let fmt = bd.join(format!("{name}.fmt"));
        std::fs::write(&fmt, "format").unwrap();
        let mut st = FmtState { sig: job.sig.clone(), status: "ok".into(), name, inputs: None };
        let valid = |state: &FmtState| state.current(&root, &bd, engine, &job.sig);
        assert!(!valid(&st)); // Unversioned format with the legacy dump behavior.
        st.inputs = Some(FmtInputs { revision: FMT_REVISION, engine: engine.into(), bytes: 6, digest: file_hash(&fmt), extra });
        write_fmt_state(&bd, &st).unwrap();
        assert!(valid(&read_fmt_state(&bd)));
        assert!(!st.current(&root, &bd, Path::new("other-bin"), &job.sig));
        assert!(!st.current(&root, &bd, engine, "old"));
        std::fs::write(&file, "edited").unwrap();
        assert!(!valid(&st));
        std::fs::write(&file, "before").unwrap();
        assert!(valid(&st));
        std::fs::write(&fmt, "damage").unwrap();
        assert!(!valid(&st));
        std::fs::write(&fmt, "short").unwrap();
        assert!(!valid(&st));
        std::fs::write(&fmt, "format").unwrap();
        st.name.insert_str(0, "../out/");
        assert!(!valid(&st));
        assert!(project_input_hash(&root, "../outside").is_none());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn format_cleanup_does_not_remove_similarly_named_build_outputs() {
        let keep = "vtpre-0123456789abcdef";
        for name in ["vtpre-state.json", "vtpre-report.pdf", "vtpre-report.log", "vtpre-0123456789abcdef.fmt", "vtpre-fedcba9876543210.aux"] {
            assert!(!stale_format_file(name, keep));
        }
        for ext in ["fmt", "log", "fls"] {
            assert!(stale_format_file(&format!("vtpre-fedcba9876543210.{ext}"), keep));
        }
    }

    #[test]
    #[ignore = "preamble signature timing on generated inputs"]
    fn profile_preamble_signature() {
        let root = std::env::temp_dir().join(format!("vt-signature-{}-{}", std::process::id(), crate::util::now_ms()));
        std::fs::create_dir(&root).unwrap();
        let main = root.join("main.tex");
        let mut preamble = String::new();
        let block = "\\newcommand{\\example}{An example of a local macro definition}\n".repeat(512);
        for i in 0..48 {
            preamble.push_str(&format!("\\input{{part{i}}}\n"));
            std::fs::write(root.join(format!("part{i}.tex")), &block).unwrap();
        }
        let distro = test_distro();
        let opts = CompileOptions::default();
        let signature = || preamble_signature(&distro, &main, &root, &root, &preamble, &opts);
        let expected = signature();
        let mut times = Vec::new();
        for _ in 0..15 {
            let now = Instant::now();
            assert_eq!(signature(), expected);
            times.push(now.elapsed().as_secs_f64() * 1000.0);
        }
        times.sort_by(f64::total_cmp);
        eprintln!("48 included preamble files (ms): {times:?}");
        std::fs::remove_dir_all(root).unwrap();
    }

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
