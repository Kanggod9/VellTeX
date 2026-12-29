//! Optional OS-level sandbox: run the TeX tools in a Docker container instead of on this computer.
//!
//! The compile orchestrator (`tex::build`) starts every tool through a [`Runner`]. With a local
//! distribution the runner starts the program directly. With a sandboxed one (see [`detect`]) it starts
//! `docker run` with a fresh, disposable container per tool:
//!
//! * no network, no capabilities, no privilege gain, a read-only system, limits on memory, processes
//!   and file size;
//! * it sees two folders only: the project (read-only) at [`PROJECT_DIR`] and the project's build
//!   folder (read-write) at [`BUILD_DIR`]. `.git` and `.velltex` are hidden behind empty folders.
//!
//! The paths are the same on every OS, so `TEXINPUTS` and friends always use `:` in the container, and
//! logs, the recorder file and SyncTeX data are translated back to this computer's paths afterwards.
//!
//! The build folder is the only thing a container can change. Whatever ran there is not trusted, so
//! after each tool [`remove_special_files`] deletes links, pipes and devices from it: VellTeX itself
//! writes to that folder, and a link planted there could redirect those writes anywhere.
//!
//! There is no fallback: when the sandbox was asked for and cannot run, nothing is compiled.

use super::distro::TexDistro;
use crate::util::run_capture_timeout;
use serde::Serialize;
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// Where the container sees the project (read-only) and its build folder.
pub const PROJECT_DIR: &str = "/velltex/project";
pub const BUILD_DIR: &str = "/velltex/build";
/// Per-project font caches of LuaTeX and fontconfig, inside the build folder.
pub const CACHE_DIR_NAME: &str = "_texmf-var";

/// The TeX Live project's own image with every package (like Overleaf). Packages cannot be installed
/// into a sandbox on demand, so the complete image is the default.
pub const DEFAULT_IMAGE: &str = "texlive/texlive:latest";

const LABEL: &str = "org.velltex.sandbox=1";
/// Far longer than any compile may take.
const ABANDONED_AFTER_MS: u64 = 60 * 60 * 1000;
pub const MEMORY_LIMIT: &str = "4g";
const PIDS_LIMIT: &str = "512";
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const CLI_TIMEOUT: Duration = Duration::from_secs(20);
const PROBE_TIMEOUT: Duration = Duration::from_secs(90);
/// `docker run` reports its own failures (not the tool's) with this code.
const DOCKER_ERROR: i32 = 125;
/// 128 + SIGKILL: what the kernel's out-of-memory killer leaves behind.
pub const KILLED: i32 = 137;

/// Tools VellTeX may start in the container.
const TOOLS: &[&str] = &[
    "pdflatex", "xelatex", "lualatex", "latex", "bibtex", "biber", "makeindex", "makeglossaries", "dvipdfmx", "xdvipdfmx", "kpsewhich",
];

/// A Docker engine and image that are ready to compile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockerSandbox {
    pub docker: PathBuf,
    /// The immutable image ID, so a compile runs exactly the image that was checked.
    pub image_id: String,
    /// `--user` value; see [`container_user`].
    pub user: String,
    /// Options this engine needs (`--userns`, SELinux); see [`engine_options`].
    pub options: Vec<String>,
}

/// The sandbox itself could not run a tool (not an error of the document).
#[derive(Debug)]
pub struct SandboxError(pub String);
impl std::fmt::Display for SandboxError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Sandbox: {}", self.0)
    }
}
impl std::error::Error for SandboxError {}

/// Docker Desktop's question whether to share a folder was not answered in time.
pub fn no_answer() -> SandboxError {
    SandboxError("Docker did not start. It is probably asking for permission to share the project's folder: look for its window, allow it, then compile again.".into())
}

fn fail<T>(message: impl Into<String>) -> anyhow::Result<T> {
    Err(SandboxError(message.into()).into())
}

// ------------------------------------------------------------------------------------ detection

#[derive(Debug, Clone, Serialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DockerStatus {
    /// "notInstalled" | "notRunning" | "noPermission" | "windowsContainers" | "remote" | "noImage" | "ready"
    pub state: String,
    pub path: Option<String>,
    /// e.g. "Docker 29.1.3 (Docker Desktop)"
    pub version: Option<String>,
    pub image: String,
    pub image_bytes: Option<u64>,
    /// e.g. "TeX Live 2026", once the image has been checked.
    pub tex: Option<String>,
    pub detail: Option<String>,
}

impl DockerStatus {
    /// Why nothing can be compiled in the sandbox now, and what to do about it.
    pub fn problem(&self) -> String {
        let what = match self.state.as_str() {
            "notInstalled" => "Docker is not installed.",
            "notRunning" => "Docker is not running. Start Docker, wait until it is ready, then compile again.",
            "noPermission" => "your user account may not use Docker on this computer.",
            "windowsContainers" => "Docker is set to Windows containers. Switch it to Linux containers.",
            "remote" => "Docker is connected to another computer, which cannot see your files. Switch to the local Docker context.",
            "noImage" => "the TeX Live image has not been downloaded yet.",
            _ => return self.detail.clone().unwrap_or_else(|| "Docker is not ready.".into()),
        };
        format!("{what} Nothing was compiled. See Help → Accessories.")
    }
}

/// Locate the Docker command: PATH, then the standard install folders (GUI apps often lack them on PATH).
pub fn find_docker() -> Option<PathBuf> {
    // By its full name: Docker Desktop for Windows puts a shell script called `docker` next to `docker.exe`.
    let exe = crate::util::exe_name("docker");
    if let Some(p) = crate::util::which(&exe) {
        return Some(p);
    }
    docker_dirs().into_iter().map(|d| d.join(&exe)).find(|p| if cfg!(windows) { p.is_file() } else { crate::util::is_executable(p) })
}

fn docker_dirs() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        if let Some(p) = std::env::var_os("ProgramFiles") {
            v.push(PathBuf::from(p).join("Docker/Docker/resources/bin"));
        }
        if let Some(p) = std::env::var_os("LOCALAPPDATA") {
            v.push(PathBuf::from(p).join("Programs/DockerDesktop/resources/bin"));
        }
    } else {
        for d in ["/usr/local/bin", "/opt/homebrew/bin", "/usr/bin", "/Applications/Docker.app/Contents/Resources/bin", "/snap/bin"] {
            v.push(PathBuf::from(d));
        }
        if let Some(home) = dirs::home_dir() {
            v.push(home.join(".docker/bin"));
            v.push(home.join(".orbstack/bin"));
        }
    }
    v
}

/// Accepts `name[:tag][@digest]`. In particular it can never be read as a command-line option.
pub fn valid_image_name(image: &str) -> bool {
    let b = image.as_bytes();
    !b.is_empty()
        && b.len() <= 255
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'/' | b':' | b'@' | b'-'))
}

/// What a failed Docker command means, from its messages.
fn classify_failure(text: &str) -> &'static str {
    let l = text.to_lowercase();
    if l.contains("permission denied") && (l.contains("docker.sock") || l.contains("docker api") || l.contains("daemon")) {
        "noPermission"
    } else {
        "notRunning"
    }
}

/// Whether an endpoint is on this computer. A daemon reached over TCP or SSH resolves bind mounts on
/// its own machine, so it would not see the project (or would see another folder of the same name).
fn is_local_endpoint(host: &str) -> bool {
    let h = host.trim();
    h.is_empty() || h.starts_with("unix://") || h.starts_with("npipe:////./") || h.starts_with(r"npipe://\\.\")
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Engine {
    version: String,
    os_type: String,
    /// "Docker Desktop", or the name of the Linux distribution.
    system: String,
    security: Vec<String>,
}

fn parse_info(json: &str) -> Option<Engine> {
    let v: serde_json::Value = serde_json::from_str(json.trim()).ok()?;
    let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let e = Engine {
        version: s("ServerVersion"),
        os_type: s("OSType"),
        system: s("OperatingSystem"),
        security: v
            .get("SecurityOptions")
            .and_then(|x| x.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str()).map(String::from).collect())
            .unwrap_or_default(),
    };
    (!e.version.is_empty()).then_some(e)
}

impl Engine {
    fn has(&self, name: &str) -> bool {
        self.security.iter().any(|o| o.split(',').any(|p| p == format!("name={name}")))
    }
    fn desktop(&self) -> bool {
        self.system.contains("Docker Desktop")
    }
}

/// The user the tools run as. It has to be able to write to the build folder, and on Linux the files
/// it creates must belong to the person using VellTeX:
///
/// * Linux Engine: files keep the container's numeric owner, so use the person's own IDs.
/// * Rootless Docker and Docker Desktop for Linux map the container's root to that person; any other ID
///   becomes a subordinate one that may not write. Root in there has no rights beyond the person's.
/// * macOS: Docker Desktop accepts any ID, Colima and others only the person's own.
/// * Windows: file sharing has no owners. Any unprivileged ID works.
fn container_user(os: &str, ids: Option<(u32, u32)>, rootless: bool, desktop: bool) -> String {
    match ids {
        Some(_) if os == "linux" && (rootless || desktop) => "0:0".into(),
        Some((uid, gid)) => format!("{uid}:{gid}"),
        None => "1000:1000".into(),
    }
}

fn own_ids() -> Option<(u32, u32)> {
    #[cfg(unix)]
    // SAFETY: plain system calls without arguments that cannot fail.
    return Some(unsafe { (libc::getuid(), libc::getgid()) });
    #[cfg(not(unix))]
    None
}

fn engine_options(e: &Engine) -> Vec<String> {
    let mut v = Vec::new();
    // With remapped user IDs the person's own ID would mean somebody else in the container.
    if e.has("userns") {
        v.extend(["--userns".to_string(), "host".into()]);
    }
    // SELinux denies containers access to home folders. The alternative (`:Z`) would relabel the
    // project's files on disk, so give up this one layer instead of changing the person's files.
    if e.has("selinux") {
        v.extend(["--security-opt".to_string(), "label=disable".into()]);
    }
    v
}

fn docker_cli(docker: &Path, args: &[&str], timeout: Duration) -> anyhow::Result<(i32, String, String)> {
    // Docker's own folder goes on PATH: its credential helpers live there.
    run_capture_timeout(docker, args, None, docker.parent(), timeout)
}

/// Containers of ours that were created but never started, long after anyone could still wait for them.
/// The name holds the time at which the compile began; see `container_name`.
fn abandoned(names: &str, now_ms: u64) -> Vec<String> {
    names
        .lines()
        .map(str::trim)
        .filter(|n| {
            let mut parts = n.strip_prefix("velltex-").unwrap_or_default().split('-').skip(1);
            let began = parts.next().and_then(|t| t.parse::<u64>().ok());
            parts.next().is_some() && began.is_some_and(|t| now_ms.saturating_sub(t) > ABANDONED_AFTER_MS)
        })
        .map(String::from)
        .collect()
}

/// Docker Desktop still creates a container when its question about sharing a folder is answered after the
/// compile gave up. Nothing ever starts it, so remove it.
fn remove_abandoned(docker: &Path) {
    let filter = format!("label={LABEL}");
    let args = ["ps", "-a", "--filter", &filter, "--filter", "status=created", "--format", "{{.Names}}"];
    let Ok((0, out, _)) = docker_cli(docker, &args, CLI_TIMEOUT) else { return };
    let old = abandoned(&out, crate::util::now_ms() as u64);
    if !old.is_empty() {
        let mut args = vec!["rm"];
        args.extend(old.iter().map(String::as_str));
        let _ = docker_cli(docker, &args, CLI_TIMEOUT);
    }
}

/// Look for Docker and the image. With everything in place, also returns the distribution to compile with.
pub fn detect(image: &str) -> (DockerStatus, Option<TexDistro>) {
    let mut st = DockerStatus { image: image.to_string(), ..Default::default() };
    let Some(docker) = find_docker() else {
        st.state = "notInstalled".into();
        return (st, None);
    };
    st.path = Some(docker.to_string_lossy().to_string());
    if !valid_image_name(image) {
        st.state = "noImage".into();
        st.detail = Some("This is not a valid image name.".into());
        return (st, None);
    }
    let (info, host, img) = std::thread::scope(|s| {
        let info = s.spawn(|| docker_cli(&docker, &["info", "--format", "{{json .}}"], CLI_TIMEOUT));
        let host = s.spawn(|| docker_cli(&docker, &["context", "inspect", "--format", "{{.Endpoints.docker.Host}}"], CLI_TIMEOUT));
        let img = s.spawn(|| docker_cli(&docker, &["image", "inspect", "--format", "{{.Id}} {{.Size}}", image], CLI_TIMEOUT));
        (info.join(), host.join(), img.join())
    });
    // DOCKER_HOST wins over the context. Check this before anything runs there.
    let host = match std::env::var("DOCKER_HOST") {
        Ok(h) if !h.trim().is_empty() => h,
        _ => host.ok().and_then(|r| r.ok()).filter(|(c, ..)| *c == 0).map(|(_, out, _)| out).unwrap_or_default(),
    };
    if !is_local_endpoint(&host) {
        st.state = "remote".into();
        return (st, None);
    }
    let (out, err) = match info {
        Ok(Ok((_, out, err))) => (out, err),
        Ok(Err(e)) => (String::new(), e.to_string()),
        Err(_) => Default::default(),
    };
    let Some(engine) = parse_info(&out) else {
        let text = format!("{out}\n{err}");
        st.state = classify_failure(&text).into();
        st.detail = last_line(&err);
        return (st, None);
    };
    st.version = Some(if engine.desktop() { format!("Docker {} (Docker Desktop)", engine.version) } else { format!("Docker {}", engine.version) });
    if engine.os_type != "linux" {
        st.state = "windowsContainers".into();
        return (st, None);
    }
    remove_abandoned(&docker);
    let found = img.ok().and_then(|r| r.ok()).filter(|(c, ..)| *c == 0).and_then(|(_, out, _)| {
        let (id, size) = out.trim().split_once(' ')?;
        id.starts_with("sha256:").then(|| (id.to_string(), size.trim().parse::<u64>().ok()))
    });
    let Some((image_id, size)) = found else {
        st.state = "noImage".into();
        return (st, None);
    };
    st.image_bytes = size;
    let sandbox = DockerSandbox {
        user: container_user(std::env::consts::OS, own_ids(), engine.has("rootless"), engine.desktop()),
        options: engine_options(&engine),
        docker,
        image_id,
    };
    match probe_image(sandbox) {
        Ok(d) => {
            st.state = "ready".into();
            st.tex = Some(d.name.clone());
            (st, Some(d))
        }
        Err(e) => {
            st.state = "noImage".into();
            st.detail = Some(format!("{e:#}"));
            (st, None)
        }
    }
}

/// Start the image once, as restricted as a compile, and list its TeX tools.
fn probe_image(sandbox: DockerSandbox) -> anyhow::Result<TexDistro> {
    let script = format!(
        "pdflatex --version | head -n 1; for t in {}; do command -v \"$t\" >/dev/null && echo \"tool:$t\"; done; true",
        TOOLS.join(" ")
    );
    let name = container_name();
    let mut args = sandbox.base_args(&name);
    args.extend(["--entrypoint".into(), "sh".into(), sandbox.image_id.clone(), "-c".into(), script]);
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let (code, out, err) = match docker_cli(&sandbox.docker, &a, PROBE_TIMEOUT) {
        Ok(r) => r,
        Err(e) => {
            // Stopping the command does not stop its container.
            let _ = docker_cli(&sandbox.docker, &["rm", "-f", &name], CLI_TIMEOUT);
            return Err(e);
        }
    };
    if code != 0 {
        return fail(explain_docker_error(&err));
    }
    distro_from_probe(sandbox, &out)
}

fn distro_from_probe(sandbox: DockerSandbox, out: &str) -> anyhow::Result<TexDistro> {
    let version = out.lines().next().unwrap_or("").trim().to_string();
    let tools: BTreeMap<String, PathBuf> =
        out.lines().filter_map(|l| l.trim().strip_prefix("tool:")).map(|t| (t.to_string(), PathBuf::from(t))).collect();
    if !tools.contains_key("pdflatex") || !version.contains("TeX Live") {
        return fail("this image does not contain TeX Live.");
    }
    let name = version.rsplit_once('(').and_then(|(_, r)| r.split_once(')')).map(|(n, _)| n.to_string()).unwrap_or_else(|| "TeX Live".into());
    Ok(TexDistro {
        kind: "texlive".into(),
        name,
        // Part of the signature of cached preambles: another image must never reuse them.
        version_line: format!("{version} [{}]", sandbox.image_id),
        bin_dir: PathBuf::from("docker"),
        root: None,
        bundled: false,
        tools,
        texmf_local: None,
        system_packaged: true,
        sandbox: Some(Arc::new(sandbox)),
    })
}

fn last_line(s: &str) -> Option<String> {
    s.lines().rev().map(str::trim).find(|l| !l.is_empty() && !l.starts_with("Run 'docker") && !l.starts_with("See 'docker")).map(String::from)
}

/// Turn a message of `docker run` into something a person can act on.
fn explain_docker_error(text: &str) -> String {
    let l = text.to_lowercase();
    let detail = last_line(text).unwrap_or_else(|| "unknown error".into());
    if l.contains("declined") && l.contains("shar") {
        "Docker was not allowed to use the project's folder. Compile again and allow it when Docker asks, or add the folder in Docker Desktop → Settings → Resources → File sharing.".into()
    } else if l.contains("mounts denied") || l.contains("not shared from the host") || l.contains("file sharing") {
        format!("Docker may not read this folder. Add it in Docker Desktop → Settings → Resources → File sharing. ({detail})")
    } else if l.contains("bind source path does not exist") {
        format!("Docker cannot see this folder. Projects on network drives, and on Linux with the Snap version of Docker in hidden folders, cannot be compiled in the sandbox. ({detail})")
    } else if l.contains("no such image") || l.contains("unable to find image") {
        "the TeX Live image is missing. Download it again in Help → Accessories.".into()
    } else if classify_failure(text) == "noPermission" {
        "your user account may not use Docker on this computer.".into()
    } else if l.contains("cannot connect to the docker daemon") || l.contains("error during connect") || l.contains("failed to connect to the docker api") {
        "Docker stopped running. Start it and compile again.".into()
    } else {
        detail
    }
}

// ------------------------------------------------------------------------------------ containers

static CONTAINER_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn container_name() -> String {
    let seq = CONTAINER_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("velltex-{}-{}-{seq}", std::process::id(), crate::util::now_ms())
}

/// One field of a `--mount` value, which Docker reads as a CSV record.
fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) || s.starts_with(' ') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn bind_mount(source: &str, target: &str, read_only: bool) -> String {
    let source = csv_field(&format!("source={source}"));
    format!("type=bind,{source},target={target}{}", if read_only { ",readonly" } else { "" })
}

/// A folder of this computer as Docker must be told about it: links, `subst` drives and the private
/// AppData of packaged Windows apps resolved, because the engine sees none of these.
fn mount_source(dir: &Path) -> anyhow::Result<String> {
    let real = std::fs::canonicalize(dir).map_err(|e| SandboxError(format!("{} cannot be opened: {e}", dir.display())))?;
    let Some(s) = real.to_str() else {
        return fail(format!("the folder name {} is not valid Unicode, which Docker needs.", dir.display()));
    };
    let s = if cfg!(windows) { crate::util::strip_win_verbatim(s) } else { s.to_string() };
    if !shareable(&s) {
        return fail(format!("{s} is on a network drive, which Docker cannot use. Move the project to a local folder."));
    }
    Ok(s)
}

/// Network folders (`\\server\share`) cannot be mounted. The files of WSL distributions can.
fn shareable(path: &str) -> bool {
    let l = path.replace('/', "\\").to_lowercase();
    !cfg!(windows) || !l.starts_with(r"\\") || l.starts_with(r"\\wsl.localhost\") || l.starts_with(r"\\wsl$\")
}

struct Run<'a> {
    name: &'a str,
    /// Host folders, as returned by [`mount_source`].
    project: &'a str,
    build: &'a str,
    /// Project folders to cover with empty ones.
    hidden: &'a [&'a str],
    /// Container path.
    cwd: &'a str,
    env: &'a [(String, String)],
    limit_secs: u64,
    tool: &'a str,
    args: &'a [String],
}

impl DockerSandbox {
    /// `docker run` with every restriction, up to the mounts and the image.
    fn base_args(&self, name: &str) -> Vec<String> {
        let fsize = format!("fsize={MAX_FILE_BYTES}");
        let mut a: Vec<String> = [
            "run", "--rm", "--name", name, "--label", LABEL,
            // Compiling never downloads anything.
            "--pull", "never",
            "--network", "none",
            "--read-only",
            "--cap-drop", "ALL",
            "--security-opt", "no-new-privileges",
            "--pids-limit", PIDS_LIMIT,
            "--memory", MEMORY_LIMIT, "--memory-swap", MEMORY_LIMIT,
            "--ulimit", "core=0", "--ulimit", &fsize,
            // Do not keep a second copy of the output on disk.
            "--log-driver", "none",
            "--hostname", "velltex",
            "--user", &self.user,
            // Biber unpacks itself there and runs from it, so it cannot be `noexec`.
            "--tmpfs", "/tmp:rw,nosuid,nodev,size=1g,mode=1777",
            "--env", "HOME=/tmp",
            "--env", "TEXMFHOME=/tmp/texmf-home",
            "--env", "TEXMFCONFIG=/tmp/texmf-config",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        a.extend(self.options.iter().cloned());
        a
    }

    fn run_args(&self, r: &Run) -> Vec<String> {
        let mut a = self.base_args(r.name);
        let mut mount = |v: String| a.extend(["--mount".to_string(), v]);
        mount(bind_mount(r.project, PROJECT_DIR, true));
        for h in r.hidden {
            mount(format!("type=tmpfs,target={PROJECT_DIR}/{h}"));
        }
        mount(bind_mount(r.build, BUILD_DIR, false));
        a.extend(["--workdir".into(), r.cwd.to_string()]);
        for (k, v) in r.env {
            a.extend(["--env".into(), format!("{k}={v}")]);
        }
        for (k, dir) in [("TEXMFVAR", ""), ("XDG_CACHE_HOME", "/xdg")] {
            a.extend(["--env".into(), format!("{k}={BUILD_DIR}/{CACHE_DIR_NAME}{dir}")]);
        }
        // `timeout` ends the container by itself should VellTeX be killed before it can.
        a.extend(["--entrypoint".into(), "timeout".into(), self.image_id.clone()]);
        a.extend(["-k".into(), "5".into(), r.limit_secs.to_string(), r.tool.to_string()]);
        a.extend(r.args.iter().cloned());
        a
    }

    /// Remove a container, running or not. False when there is none of that name.
    async fn remove_container(&self, name: &str) -> bool {
        let docker = self.docker.clone();
        let name = name.to_string();
        tokio::task::spawn_blocking(move || matches!(docker_cli(&docker, &["rm", "-f", &name], CLI_TIMEOUT), Ok((0, _, err)) if !err.contains("No such container")))
            .await
            .unwrap_or(false)
    }
}

// ------------------------------------------------------------------------------------ the runner

/// Where the tools of one project run: on this computer or in containers. Knows how paths and path
/// lists look there.
#[derive(Clone)]
pub struct Runner {
    sandbox: Option<Arc<DockerSandbox>>,
    project_root: PathBuf,
    build_dir: PathBuf,
}

/// A command ready to start, and the container it will run in, if any.
pub struct Prepared {
    pub program: PathBuf,
    pub args: Vec<String>,
    /// PATH for the Docker command itself.
    pub path: Option<std::ffi::OsString>,
    pub container: Option<String>,
}

impl Runner {
    pub fn new(distro: &TexDistro, project_root: &Path, build_dir: &Path) -> Self {
        Runner { sandbox: distro.sandbox.clone(), project_root: project_root.to_path_buf(), build_dir: build_dir.to_path_buf() }
    }

    pub fn sandboxed(&self) -> bool {
        self.sandbox.is_some()
    }

    /// `p` as the tools see it.
    pub fn path(&self, p: &Path) -> String {
        if self.sandbox.is_none() {
            return p.display().to_string();
        }
        for (host, inside) in [(&self.build_dir, BUILD_DIR), (&self.project_root, PROJECT_DIR)] {
            if let Ok(rel) = p.strip_prefix(host) {
                let mut s = inside.to_string();
                for c in rel.components() {
                    s.push('/');
                    s.push_str(&c.as_os_str().to_string_lossy());
                }
                return s;
            }
        }
        // Not visible in there: the tool will report it as missing.
        p.display().to_string()
    }

    /// Separator of path lists (`TEXINPUTS`, …) where the tools run.
    pub fn list_sep(&self) -> &'static str {
        if self.sandbox.is_none() && cfg!(windows) {
            ";"
        } else {
            ":"
        }
    }

    /// Text written by the tools (logs, the recorder file) with this computer's paths.
    pub fn to_host<'a>(&self, text: &'a str) -> Cow<'a, str> {
        if self.sandbox.is_none() || !text.contains("/velltex/") {
            return Cow::Borrowed(text);
        }
        let fwd = |p: &Path| {
            let s = p.to_string_lossy();
            if cfg!(windows) { s.replace('\\', "/") } else { s.into_owned() }
        };
        Cow::Owned(text.replace(BUILD_DIR, &fwd(&self.build_dir)).replace(PROJECT_DIR, &fwd(&self.project_root)))
    }

    /// The command that runs `program` with `args` in `cwd`. `args` and `env` already use [`Self::path`].
    pub fn prepare(&self, program: &Path, args: &[String], cwd: &Path, env: &[(String, std::ffi::OsString)], limit: Duration) -> anyhow::Result<Prepared> {
        let Some(sb) = &self.sandbox else {
            return Ok(Prepared { program: program.to_path_buf(), args: args.to_vec(), path: None, container: None });
        };
        // Only names of tools found in the image, never a program of this computer.
        let tool = program.to_str().filter(|t| TOOLS.contains(t)).ok_or_else(|| SandboxError(format!("{} is not available there.", program.display())))?;
        let name = container_name();
        let (project, build) = (mount_source(&self.project_root)?, mount_source(&self.build_dir)?);
        let hidden: Vec<&str> = [".git", ".velltex"]
            .into_iter()
            .filter(|d| std::fs::symlink_metadata(self.project_root.join(d)).is_ok_and(|m| m.is_dir()))
            .collect();
        // PATH and the like describe this computer.
        let env: Vec<(String, String)> =
            env.iter().filter(|(k, _)| k != "PATH").map(|(k, v)| (k.clone(), v.to_string_lossy().into_owned())).collect();
        let args = sb.run_args(&Run {
            name: &name,
            project: &project,
            build: &build,
            hidden: &hidden,
            cwd: &self.path(cwd),
            env: &env,
            // VellTeX's own deadline comes first.
            limit_secs: limit.as_secs() + 30,
            tool,
            args,
        });
        Ok(Prepared { program: sb.docker.clone(), args, path: sb.docker.parent().map(crate::util::prepend_path), container: Some(name) })
    }

    /// Stop the container of a cancelled command. Ending the `docker` command alone would leave it running.
    pub async fn stop(&self, container: &str) -> bool {
        match &self.sandbox {
            Some(sb) => sb.remove_container(container).await,
            None => false,
        }
    }

    /// Whether Docker has created the container.
    pub async fn started(&self, container: &str) -> bool {
        let Some(sb) = self.sandbox.clone() else { return true };
        let name = container.to_string();
        tokio::task::spawn_blocking(move || matches!(docker_cli(&sb.docker, &["container", "inspect", "--format", "{{.Id}}", &name], CLI_TIMEOUT), Ok((0, ..))))
            .await
            .unwrap_or(true)
    }

    /// After a tool has ended: report a failure of Docker itself, and make the build folder safe to use.
    pub async fn settle(&self, code: Option<i32>, output: &str) -> anyhow::Result<()> {
        if self.sandbox.is_none() {
            return Ok(());
        }
        let bd = self.build_dir.clone();
        tokio::task::spawn_blocking(move || remove_special_files(&bd)).await??;
        if code == Some(DOCKER_ERROR) {
            return fail(explain_docker_error(output));
        }
        Ok(())
    }

    /// Make the build folder ready for this runner. Files made by the sandbox are never used by a local
    /// compile or by another image, nor the other way round. The note about who made them lies next to
    /// the folder, where a container cannot reach it.
    pub fn prepare_build_dir(&self) -> anyhow::Result<()> {
        let note = {
            let mut n = self.build_dir.as_os_str().to_os_string();
            n.push(".runner");
            PathBuf::from(n)
        };
        let now = self.sandbox.as_ref().map(|s| s.image_id.as_str()).unwrap_or("local");
        let before = std::fs::read_to_string(&note).unwrap_or_else(|_| "local".into());
        if before.trim() != now {
            if self.build_dir.exists() {
                std::fs::remove_dir_all(&self.build_dir)?;
            }
            if self.sandbox.is_some() {
                crate::util::write_atomic(&note, now.as_bytes())?;
            } else {
                std::fs::remove_file(&note)?;
            }
        }
        std::fs::create_dir_all(&self.build_dir)?;
        if self.sandbox.is_some() {
            // VellTeX may have been closed in the middle of a compile.
            remove_special_files(&self.build_dir)?;
            std::fs::create_dir_all(self.build_dir.join(CACHE_DIR_NAME).join("xdg"))?;
        }
        Ok(())
    }

    /// Give SyncTeX data this computer's paths, so that everything reading it later just works.
    pub fn localize_synctex(&self, job: &str) -> anyhow::Result<()> {
        if self.sandbox.is_none() {
            return Ok(());
        }
        for ext in ["synctex.gz", "synctex"] {
            let p = self.build_dir.join(format!("{job}.{ext}"));
            if p.is_file() {
                if let Some(new) = localize_synctex_bytes(&std::fs::read(&p)?, |s| self.to_host(s).into_owned())? {
                    crate::util::write_atomic(&p, &new)?;
                }
            }
        }
        Ok(())
    }
}

/// Rewrites the `Input:<n>:<path>` lines. `None` when there is nothing to change.
fn localize_synctex_bytes(data: &[u8], map: impl Fn(&str) -> String) -> anyhow::Result<Option<Vec<u8>>> {
    use std::io::{Read, Write};
    // The same limit as the reader (vt-texlog), which rejects anything larger.
    const MAX: u64 = 128 * 1024 * 1024;
    let gz = data.starts_with(&[0x1f, 0x8b]);
    let plain: Cow<[u8]> = if gz {
        let mut out = Vec::new();
        // An interrupted run leaves a truncated file; the reader copes with those, so keep what is there.
        let _ = flate2::read::GzDecoder::new(data).take(MAX + 1).read_to_end(&mut out);
        if out.len() as u64 > MAX {
            return Ok(None);
        }
        Cow::Owned(out)
    } else {
        Cow::Borrowed(data)
    };
    let mut out = Vec::with_capacity(plain.len() + 4096);
    let mut changed = false;
    for line in plain.split_inclusive(|&b| b == b'\n') {
        if line.starts_with(b"Input:") {
            if let Ok(s) = std::str::from_utf8(line) {
                let new = map(s);
                changed |= new != s;
                out.extend_from_slice(new.as_bytes());
                continue;
            }
        }
        out.extend_from_slice(line);
    }
    if !changed {
        return Ok(None);
    }
    if !gz {
        return Ok(Some(out));
    }
    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    enc.write_all(&out)?;
    Ok(Some(enc.finish()?))
}

/// Whether a file could lead VellTeX somewhere else: anything but a plain file or folder.
fn is_special(m: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const REPARSE_POINT: u32 = 0x400;
        // Links, junctions, and the links, pipes and sockets WSL stores as other reparse points.
        if m.file_attributes() & REPARSE_POINT != 0 {
            return true;
        }
    }
    !(m.is_file() || m.is_dir())
}

/// Delete everything but plain files and folders below `dir`, without following links.
fn remove_special_files(dir: &Path) -> anyhow::Result<()> {
    for e in walkdir::WalkDir::new(dir).min_depth(1).follow_links(false) {
        let e = e.map_err(|e| SandboxError(format!("the build folder could not be checked: {e}")))?;
        let p = e.path();
        if is_special(&std::fs::symlink_metadata(p)?) {
            // A link to a folder is itself a folder on Windows.
            std::fs::remove_file(p)
                .or_else(|_| std::fs::remove_dir(p))
                .map_err(|e| SandboxError(format!("{} could not be removed: {e}", p.display())))?;
        }
    }
    Ok(())
}

// ------------------------------------------------------------------------------------ image download

/// What a `docker pull` has reported so far.
#[derive(Default)]
pub struct PullProgress {
    layers: BTreeMap<String, bool>,
}

impl PullProgress {
    /// Takes one line of output; returns (finished layers, all layers) when that changed.
    pub fn line(&mut self, line: &str) -> Option<(usize, usize)> {
        let (id, what) = line.trim().split_once(": ")?;
        if id.len() != 12 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let done = matches!(what, "Pull complete" | "Already exists");
        let old = self.layers.insert(id.to_string(), done);
        (old != Some(done)).then(|| (self.layers.values().filter(|d| **d).count(), self.layers.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sandbox() -> DockerSandbox {
        DockerSandbox { docker: PathBuf::from("docker"), image_id: "sha256:abc".into(), user: "1000:1000".into(), options: vec![] }
    }

    fn sandbox_distro() -> TexDistro {
        distro_from_probe(sandbox(), "pdfTeX 3.141592653-2.6-1.40.29 (TeX Live 2026)\ntool:pdflatex\ntool:biber\n").unwrap()
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("vt-sandbox-{name}-{}-{}", std::process::id(), crate::util::now_ms()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn after<'a>(args: &'a [String], flag: &str) -> Vec<&'a str> {
        args.windows(2).filter(|w| w[0] == flag).map(|w| w[1].as_str()).collect()
    }

    #[test]
    fn every_container_is_locked_down() {
        let env = [("TEXINPUTS".to_string(), ".:/velltex/project:".to_string())];
        let a = sandbox().run_args(&Run {
            name: "velltex-1",
            project: r"D:\My papers\a, b",
            build: r"C:\builds\x",
            hidden: &[".git"],
            cwd: PROJECT_DIR,
            env: &env,
            limit_secs: 60,
            tool: "pdflatex",
            args: &["--privileged".into(), "main.tex".into()],
        });
        assert_eq!(after(&a, "--network"), ["none"]);
        assert_eq!(after(&a, "--cap-drop"), ["ALL"]);
        assert_eq!(after(&a, "--security-opt"), ["no-new-privileges"]);
        assert_eq!(after(&a, "--pull"), ["never"]);
        for flag in ["--read-only", "--pids-limit", "--memory", "--memory-swap", "--rm"] {
            assert!(a.iter().any(|x| x == flag), "{flag}");
        }
        // Only the build folder can be written, and a comma in a folder name cannot add mount options.
        assert_eq!(
            after(&a, "--mount"),
            [
                r#"type=bind,"source=D:\My papers\a, b",target=/velltex/project,readonly"#,
                "type=tmpfs,target=/velltex/project/.git",
                r"type=bind,source=C:\builds\x,target=/velltex/build",
            ]
        );
        // Arguments of the tool come after the image, where Docker does not read them.
        let image = a.iter().position(|x| x == "sha256:abc").unwrap();
        assert_eq!(a[image + 1..], ["-k", "5", "60", "pdflatex", "--privileged", "main.tex"]);
        assert_eq!(a.iter().position(|x| x == "--privileged").unwrap(), image + 5);
    }

    #[test]
    fn paths_are_translated_both_ways() {
        let root = std::env::temp_dir().join("vt paper");
        let bd = std::env::temp_dir().join("vt-builds").join("x");
        let r = Runner::new(&sandbox_distro(), &root, &bd);
        assert_eq!(r.path(&root), "/velltex/project");
        assert_eq!(r.path(&root.join("chapters").join("a b")), "/velltex/project/chapters/a b");
        assert_eq!(r.path(&bd.join("main.pdf")), "/velltex/build/main.pdf");
        assert_eq!(r.list_sep(), ":");
        let host = root.to_string_lossy().replace('\\', "/");
        assert_eq!(r.to_host("(/velltex/project/main.tex"), format!("({host}/main.tex"));
        assert_eq!(r.to_host("./main.tex:3: error"), "./main.tex:3: error");

        let mut local = sandbox_distro();
        local.sandbox = None;
        let l = Runner::new(&local, &root, &bd);
        assert_eq!(l.path(&bd), bd.display().to_string());
        assert_eq!(l.to_host("/velltex/project/x"), "/velltex/project/x");
        assert_eq!(l.list_sep(), if cfg!(windows) { ";" } else { ":" });
    }

    #[test]
    fn a_program_of_this_computer_never_reaches_the_sandbox() {
        let root = tmp("prog");
        let r = Runner::new(&sandbox_distro(), &root, &root);
        let limit = Duration::from_secs(5);
        assert!(r.prepare(Path::new("/usr/bin/pdflatex"), &[], &root, &[], limit).is_err());
        assert!(r.prepare(Path::new("sh"), &[], &root, &[], limit).is_err());
        let env = [("PATH".to_string(), "/secret".into()), ("max_print_line".to_string(), "10000".into())];
        let p = r.prepare(Path::new("pdflatex"), &[], &root, &env, limit).unwrap();
        assert!(p.container.is_some());
        assert!(!p.args.iter().any(|a| a.contains("/secret")));
        assert!(p.args.iter().any(|a| a == "max_print_line=10000"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn engine_states_are_told_apart() {
        let desktop = r#"{"ServerVersion":"29.1.3","OSType":"linux","OperatingSystem":"Docker Desktop","SecurityOptions":["name=seccomp,profile=unconfined","name=cgroupns"]}"#;
        let e = parse_info(desktop).unwrap();
        assert!(e.desktop() && !e.has("rootless") && !e.has("selinux"));
        assert!(engine_options(&e).is_empty());
        // Without a daemon `docker info` still prints JSON, with an empty server version.
        assert_eq!(parse_info(r#"{"ServerVersion":"","ServerErrors":["Cannot connect"]}"#), None);
        assert_eq!(parse_info(""), None);
        let hardened = Engine { security: vec!["name=seccomp,profile=builtin".into(), "name=selinux".into(), "name=userns".into()], ..Default::default() };
        assert_eq!(engine_options(&hardened), ["--userns", "host", "--security-opt", "label=disable"]);

        assert_eq!(classify_failure("permission denied while trying to connect to the Docker daemon socket at unix:///var/run/docker.sock"), "noPermission");
        assert_eq!(classify_failure("Cannot connect to the Docker daemon at unix:///var/run/docker.sock."), "notRunning");
        for local in ["", "unix:///var/run/docker.sock\n", "npipe:////./pipe/dockerDesktopLinuxEngine"] {
            assert!(is_local_endpoint(local), "{local}");
        }
        for remote in ["tcp://127.0.0.1:2375", "ssh://me@server", "npipe:////server/pipe/docker"] {
            assert!(!is_local_endpoint(remote), "{remote}");
        }
    }

    #[test]
    fn files_belong_to_the_person_on_every_system() {
        let me = Some((501, 20));
        assert_eq!(container_user("linux", me, false, false), "501:20");
        assert_eq!(container_user("linux", me, true, false), "0:0");
        assert_eq!(container_user("linux", me, false, true), "0:0");
        assert_eq!(container_user("macos", me, false, true), "501:20");
        assert_eq!(container_user("windows", None, false, true), "1000:1000");
    }

    #[test]
    fn only_old_containers_of_ours_are_abandoned() {
        let now = 10 * ABANDONED_AFTER_MS;
        let (old, new) = (now - ABANDONED_AFTER_MS - 1, now - 1000);
        let names = format!("velltex-12-{old}-0\nvelltex-13-{new}-1\nvelltex-db\nvelltex-web-{old}\npostgres-1-{old}-2\n");
        assert_eq!(abandoned(&names, now), [format!("velltex-12-{old}-0")]);
    }

    #[test]
    fn image_names_cannot_be_options() {
        for ok in [DEFAULT_IMAGE, "registry.gitlab.com/islandoftex/images/texlive:latest", "a@sha256:00ff"] {
            assert!(valid_image_name(ok), "{ok}");
        }
        for bad in ["", "-v/:/host", "--privileged", "a b", "a;b", "a\nb", "/x"] {
            assert!(!valid_image_name(bad), "{bad}");
        }
    }

    #[test]
    fn network_folders_are_refused() {
        assert!(shareable(r"D:\papers"));
        assert!(shareable(r"\\wsl.localhost\Ubuntu\home\me"));
        assert_eq!(shareable(r"\\server\share\paper"), !cfg!(windows));
    }

    #[test]
    fn synctex_inputs_are_localized() {
        let src = b"SyncTeX Version:1\nInput:1:/velltex/project/./main.tex\nInput:2:/usr/share/x.cls\nContent:\n{1\n[1,3:/velltex/project\n";
        let map = |s: &str| s.replace("/velltex/project", "D:/paper");
        let want = b"SyncTeX Version:1\nInput:1:D:/paper/./main.tex\nInput:2:/usr/share/x.cls\nContent:\n{1\n[1,3:/velltex/project\n";
        assert_eq!(localize_synctex_bytes(src, map).unwrap().unwrap(), want);
        assert!(localize_synctex_bytes(want, map).unwrap().is_none(), "already localized");

        use std::io::{Read, Write};
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        enc.write_all(src).unwrap();
        let gz = localize_synctex_bytes(&enc.finish().unwrap(), map).unwrap().unwrap();
        let mut out = Vec::new();
        flate2::read::GzDecoder::new(&gz[..]).read_to_end(&mut out).unwrap();
        assert_eq!(out, want);
    }

    #[test]
    fn build_files_never_cross_between_runners() {
        let dir = tmp("runner");
        let bd = dir.join("build");
        let boxed = Runner::new(&sandbox_distro(), &dir, &bd);
        let mut d = sandbox_distro();
        d.sandbox = None;
        let local = Runner::new(&d, &dir, &bd);
        let kept = |r: &Runner| {
            r.prepare_build_dir().unwrap();
            bd.join("main.aux").exists()
        };
        std::fs::create_dir_all(&bd).unwrap();
        std::fs::write(bd.join("main.aux"), "x").unwrap();
        assert!(kept(&local), "a build folder without a note is a local one");
        assert!(!kept(&boxed));
        std::fs::write(bd.join("main.aux"), "x").unwrap();
        // The container writes to the build folder, so nothing in there may decide this.
        std::fs::write(bd.join(".runner"), "local").unwrap();
        assert!(kept(&boxed));
        assert!(!kept(&local));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn planted_links_and_pipes_are_removed() {
        let dir = tmp("links");
        let bd = dir.join("build");
        std::fs::create_dir_all(bd.join("sub")).unwrap();
        std::fs::write(dir.join("precious"), "keep").unwrap();
        std::fs::write(bd.join("main.pdf"), "pdf").unwrap();
        std::os::unix::fs::symlink(dir.join("precious"), bd.join("main.vt-bibsig")).unwrap();
        std::os::unix::fs::symlink(&dir, bd.join("sub").join("_view")).unwrap();
        let fifo = std::ffi::CString::new(bd.join("main.log").to_str().unwrap()).unwrap();
        // SAFETY: a valid C string and a plain mode.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        remove_special_files(&bd).unwrap();
        assert!(bd.join("main.pdf").is_file());
        for gone in ["main.vt-bibsig", "sub/_view", "main.log"] {
            assert!(std::fs::symlink_metadata(bd.join(gone)).is_err(), "{gone}");
        }
        assert_eq!(std::fs::read_to_string(dir.join("precious")).unwrap(), "keep");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn planted_junctions_are_removed() {
        let dir = tmp("links");
        let bd = dir.join("build");
        let outside = dir.join("outside");
        std::fs::create_dir_all(&bd).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("precious"), "keep").unwrap();
        let ok = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(bd.join("_view")).arg(&outside).output().unwrap();
        assert!(ok.status.success());
        remove_special_files(&bd).unwrap();
        assert!(std::fs::symlink_metadata(bd.join("_view")).is_err());
        assert_eq!(std::fs::read_to_string(outside.join("precious")).unwrap(), "keep");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn pull_progress_counts_layers() {
        let mut p = PullProgress::default();
        assert_eq!(p.line("latest: Pulling from texlive/texlive"), None);
        assert_eq!(p.line("0123456789ab: Pulling fs layer"), Some((0, 1)));
        assert_eq!(p.line("ba9876543210: Already exists"), Some((1, 2)));
        assert_eq!(p.line("0123456789ab: Download complete"), None);
        assert_eq!(p.line("0123456789ab: Pull complete"), Some((2, 2)));
    }
}
