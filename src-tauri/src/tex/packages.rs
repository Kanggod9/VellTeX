//! Package management: TeX Live's tlmgr (search/install/update), MiKTeX's package manager, and
//! importing downloaded packages (.sty/.cls/.bst/.zip/.ins/.dtx) into a project or into TEXMFLOCAL.

use super::distro::{tex_env, TexDistro, TEX_ENV_REMOVALS};
use serde::Serialize;
use std::io::Read;
use std::path::{Path, PathBuf};

/// Strict allowlist for untrusted package search terms and TeX filenames so shell
/// metacharacters (`&`, `|`, `%`, `^`, `>`, `<`, quotes, etc.) can never reach `cmd.exe` or `tlmgr`.
pub fn validate_pkg_arg(s: &str, allow_slash: bool) -> anyhow::Result<&str> {
    let t = s.trim();
    if t.is_empty() || t.len() > 128 {
        anyhow::bail!("invalid package argument");
    }
    if t.starts_with('-') || t.contains("..") {
        anyhow::bail!("invalid package argument: {t}");
    }
    let ok = t.bytes().all(|b| {
        b.is_ascii_alphanumeric()
            || matches!(b, b'-' | b'_' | b'.' | b'+')
            || (allow_slash && b == b'/')
    });
    if !ok {
        anyhow::bail!("invalid characters in package argument: {t}");
    }
    Ok(t)
}

/// On TeX Live Windows, run `tlmgr.pl` directly via the bundled `tlperl/bin/perl.exe` to bypass
/// `cmd.exe /C tlmgr.bat` completely (eliminates batch command injection and cmd startup overhead).
/// On macOS/Linux `<bin>/tlmgr` is a Perl script with a shebang and is run directly.
fn direct_tlmgr_perl(distro: &TexDistro) -> Option<(PathBuf, PathBuf)> {
    let root = distro.root.as_ref()?;
    let perl = root.join("tlpkg").join("tlperl").join("bin").join("perl.exe");
    let script = root.join("texmf-dist").join("scripts").join("texlive").join("tlmgr.pl");
    if perl.is_file() && script.is_file() {
        Some((perl, script))
    } else {
        None
    }
}

fn has_unsafe_batch_char(s: &str) -> bool {
    s.bytes()
        .any(|b| matches!(b, b'&' | b'|' | b'<' | b'>' | b'^' | b'%' | b'!' | b'"' | b'\r' | b'\n'))
}

fn is_arch_subpackage(name: &str) -> bool {
    let Some((_, suffix)) = name.rsplit_once('.') else { return false };
    matches!(
        suffix,
        "windows" | "win32" | "universal-darwin" | "x86_64-darwin" | "x86_64-darwinlegacy"
            | "x86_64-linux" | "aarch64-linux" | "i386-linux" | "armhf-linux"
            | "x86_64-linuxmusl" | "amd64-freebsd" | "amd64-netbsd" | "x86_64-cygwin"
    )
}

fn run(distro: &TexDistro, exe: &Path, args: &[&str], cwd: Option<&Path>) -> anyhow::Result<String> {
    use std::io::Read;
    const MAX_PKG_OUTPUT: u64 = 16 * 1024 * 1024;
    const PKG_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(300);

    let is_tlmgr = exe
        .file_stem()
        .map(|s| s.eq_ignore_ascii_case("tlmgr"))
        .unwrap_or(false);
    let is_batch = exe
        .extension()
        .map(|e| e.eq_ignore_ascii_case("bat") || e.eq_ignore_ascii_case("cmd"))
        .unwrap_or(false);
    let mut cmd = if is_tlmgr && is_batch {
        if let Some((perl, script)) = direct_tlmgr_perl(distro) {
            let mut c = std::process::Command::new(perl);
            c.arg(script).args(args);
            c
        } else {
            build_batch_cmd(exe, args)?
        }
    } else if is_batch {
        build_batch_cmd(exe, args)?
    } else {
        let mut c = std::process::Command::new(exe);
        c.args(args);
        c
    };
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    for k in TEX_ENV_REMOVALS {
        cmd.env_remove(k);
    }
    for (k, v) in tex_env(distro) {
        cmd.env(k, v);
    }
    if let Some(c) = cwd {
        cmd.current_dir(c);
    }
    crate::util::hide_window_std(&mut cmd);
    let mut child = cmd.spawn()?;
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let t_out = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(s) = stdout_pipe {
            let _ = s.take(MAX_PKG_OUTPUT).read_to_end(&mut buf);
        }
        buf
    });
    let t_err = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(s) = stderr_pipe {
            let _ = s.take(MAX_PKG_OUTPUT).read_to_end(&mut buf);
        }
        buf
    });
    let start = std::time::Instant::now();
    let status = loop {
        if let Some(st) = child.try_wait()? {
            break st;
        }
        if start.elapsed() >= PKG_TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            drop(t_out);
            drop(t_err);
            anyhow::bail!("{} timed out after {}s", exe.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default(), PKG_TIMEOUT.as_secs());
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    };
    let s = format!(
        "{}{}",
        String::from_utf8_lossy(&t_out.join().unwrap_or_default()),
        String::from_utf8_lossy(&t_err.join().unwrap_or_default())
    );
    if !status.success() {
        anyhow::bail!("{} failed:\n{}", exe.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default(), s.trim());
    }
    Ok(s)
}

fn build_batch_cmd(exe: &Path, args: &[&str]) -> anyhow::Result<std::process::Command> {
    let exe_s = exe.to_string_lossy();
    if has_unsafe_batch_char(&exe_s) {
        anyhow::bail!("unsafe character in batch executable path");
    }
    for a in args {
        if has_unsafe_batch_char(a) {
            anyhow::bail!("unsafe character in batch command argument");
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // `cmd /D /S /C "..."` preserves inner quoting when both `exe` and args contain spaces.
        let mut line = format!("\"{exe_s}\"");
        for a in args {
            line.push(' ');
            if a.contains(' ') || a.contains('\t') {
                line.push('"');
                line.push_str(a);
                line.push('"');
            } else {
                line.push_str(a);
            }
        }
        let mut c = std::process::Command::new("cmd");
        c.raw_arg(format!("/D /S /C \"{line}\""));
        Ok(c)
    }
    #[cfg(not(windows))]
    {
        let mut c = std::process::Command::new(exe);
        c.args(args);
        Ok(c)
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageInfo {
    pub name: String,
    pub description: String,
    pub installed: bool,
}

/// `tlmgr` of a TeX Live that tlmgr can manage. TeX Live packaged by a Linux distribution (or
/// Homebrew) has no TEXDIR of its own and disables tlmgr, so explain what to do instead.
fn tlmgr(distro: &TexDistro, names: &[String]) -> anyhow::Result<PathBuf> {
    if distro.system_packaged {
        anyhow::bail!("{}", unmanaged_tex_message(&distro.name, names));
    }
    distro.require("tlmgr")
}

/// Advice for a TeX Live that tlmgr cannot manage.
fn unmanaged_tex_message(name: &str, names: &[String]) -> String {
    let list = if names.is_empty() { "<package>".to_string() } else { names.join(" ") };
    let own_tl = "Alternatively, install TeX Live from tug.org (or with VellTeX's TeX Live installer), which can install packages from VellTeX.";
    if cfg!(target_os = "macos") {
        return format!(
            "{name} is managed by Homebrew/MacPorts, not by tlmgr, so VellTeX cannot install TeX packages into it. \
             Install MacTeX (https://tug.org/mactex/) for the complete TeX Live. {own_tl}"
        );
    }
    let has = |p: &str| Path::new(p).is_file();
    let how = if has("/usr/bin/apt") || has("/usr/bin/apt-get") {
        "On Debian/Ubuntu: sudo apt install texlive-latex-extra (most LaTeX packages; texlive-science, texlive-publishers, \
         texlive-fonts-extra or texlive-full cover the rest). `apt-file search <file>.sty` names the exact package."
            .to_string()
    } else if has("/usr/bin/dnf") {
        let pkgs: Vec<String> = list.split(' ').map(|n| format!("texlive-{n}")).collect();
        format!("On Fedora: sudo dnf install {} (or sudo dnf install 'tex(<file>.sty)').", pkgs.join(" "))
    } else if has("/usr/bin/zypper") {
        let pkgs: Vec<String> = list.split(' ').map(|n| format!("texlive-{n}")).collect();
        format!("On openSUSE: sudo zypper install {}.", pkgs.join(" "))
    } else if has("/usr/bin/pacman") {
        "On Arch: sudo pacman -S texlive-latexextra (or texlive-meta for everything).".to_string()
    } else {
        "Install it with your distribution's package manager.".to_string()
    };
    format!(
        "{name} comes from your Linux distribution's packages, which disable tlmgr, so VellTeX cannot install \
         TeX packages ({list}) into it. {how} {own_tl}"
    )
}

/// tlmgr output that means the TeX Live tree is not writable for this user.
#[cfg_attr(windows, allow(dead_code))]
fn is_permission_error(text: &str) -> bool {
    let t = text.to_lowercase();
    t.contains("permission denied")
        || t.contains("not writable")
        || t.contains("don't have permission")
        || t.contains("do not have permission")
        || t.contains("operation not permitted")
        || t.contains("read-only file system")
}

/// Install into the user's TEXMFHOME with `tlmgr --usermode` (macOS/Linux) when the main TeX Live
/// tree belongs to root/an administrator (MacTeX, system-wide TeX Live).
#[cfg(unix)]
fn install_usermode(distro: &TexDistro, tlmgr: &Path, names: &[String], root: &Path) -> anyhow::Result<String> {
    let sudo = format!("sudo tlmgr install {}", names.join(" "));
    let Some(home) = super::distro::kpse_var(distro, "TEXMFHOME") else {
        anyhow::bail!("{} is not writable for your user. Install the package from Terminal with:\n  {sudo}", root.display());
    };
    let attempt = || -> anyhow::Result<String> {
        let mut out = String::new();
        if !home.join("tlpkg").join("texlive.tlpdb").is_file() {
            out.push_str(&run(distro, tlmgr, &["init-usertree"], None)?);
        }
        let mut args = vec!["--usermode", "install"];
        args.extend(names.iter().map(|s| s.as_str()));
        out.push_str(&run(distro, tlmgr, &args, None)?);
        Ok(out)
    };
    match attempt() {
        Ok(out) => Ok(format!(
            "{} is not writable for your user, so the package was installed into your personal TeX tree {} (tlmgr user mode).\n{out}",
            root.display(),
            home.display()
        )),
        Err(e) => anyhow::bail!(
            "{} is not writable for your user, and installing into your personal TeX tree {} (tlmgr user mode) failed:\n{e:#}\n\n\
             Install the package for all users from Terminal instead:\n  {sudo}",
            root.display(),
            home.display()
        ),
    }
}

fn miktex_tool(distro: &TexDistro) -> anyhow::Result<(PathBuf, bool)> {
    if let Some(p) = distro.tool("miktex") {
        return Ok((p.clone(), true)); // modern `miktex packages ...`
    }
    if let Some(p) = distro.tool("mpm") {
        return Ok((p.clone(), false)); // legacy `mpm --list/--install=...`
    }
    anyhow::bail!("Neither `miktex` nor `mpm` is available in {}", distro.name)
}

/// Installed packages (TeX Live or MiKTeX). Cached by the caller.
pub fn list_installed(distro: &TexDistro) -> anyhow::Result<Vec<PackageInfo>> {
    if distro.kind == "miktex" {
        let (exe, modern) = miktex_tool(distro)?;
        let out = if modern {
            run(distro, &exe, &["packages", "list"], None)?
        } else {
            run(distro, &exe, &["--list"], None)?
        };
        return Ok(out
            .lines()
            .filter(|l| l.trim_start().starts_with('i'))
            .filter_map(|l| {
                let name = l.split_whitespace().last()?.to_string();
                (!name.is_empty()).then_some(PackageInfo {
                    name,
                    description: String::new(),
                    installed: true,
                })
            })
            .collect());
    }
    let tlmgr = tlmgr(distro, &[])?;
    let out = run(distro, &tlmgr, &["info", "--only-installed", "--data", "name,shortdesc"], None)?;
    let mut seen = std::collections::HashSet::new();
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut list: Vec<PackageInfo> = out
        .lines()
        .filter_map(|l| {
            let (n, d) = l.split_once(',')?;
            if is_arch_subpackage(n) || !seen.insert(n.to_string()) {
                return None; // binary sub-packages
            }
            Some(PackageInfo { name: n.to_string(), description: d.trim_matches('"').to_string(), installed: true })
        })
        .collect();
    // On Unix, merge packages installed via `--usermode` into TEXMFHOME if a user tlpdb exists.
    #[cfg(unix)]
    if let Some(home) = super::distro::kpse_var(distro, "TEXMFHOME") {
        if home.join("tlpkg").join("texlive.tlpdb").is_file() {
            if let Ok(uout) = run(distro, &tlmgr, &["--usermode", "info", "--only-installed", "--data", "name,shortdesc"], None) {
                for l in uout.lines() {
                    if let Some((n, d)) = l.split_once(',') {
                        if !is_arch_subpackage(n) && seen.insert(n.to_string()) {
                            list.push(PackageInfo { name: n.to_string(), description: d.trim_matches('"').to_string(), installed: true });
                        }
                    }
                }
            }
        }
    }
    Ok(list)
}

/// Search the TeX Live / MiKTeX repository (package names + descriptions).
/// Pass `installed_cache` when available to avoid re-running `tlmgr info --only-installed`.
pub fn search(distro: &TexDistro, term: &str, installed_cache: Option<&[PackageInfo]>) -> anyhow::Result<Vec<PackageInfo>> {
    let term = validate_pkg_arg(term, false)?;
    if distro.kind == "miktex" {
        let (exe, modern) = miktex_tool(distro)?;
        let out = if modern {
            run(distro, &exe, &["packages", "list"], None).unwrap_or_default()
        } else {
            run(distro, &exe, &["--list"], None).unwrap_or_default()
        };
        let t = term.to_lowercase();
        return Ok(out
            .lines()
            .filter(|l| l.to_lowercase().contains(&t))
            .take(200)
            .map(|l| {
                let parts: Vec<&str> = l.split_whitespace().collect();
                PackageInfo {
                    name: parts.last().unwrap_or(&"").to_string(),
                    description: String::new(),
                    installed: l.trim_start().starts_with('i'),
                }
            })
            .collect());
    }
    let tlmgr = tlmgr(distro, &[])?;
    let out = run(distro, &tlmgr, &["search", "--global", "--", term], None)?;
    let installed: std::collections::HashSet<String> = match installed_cache {
        Some(list) => list.iter().map(|p| p.name.clone()).collect(),
        None => list_installed(distro).unwrap_or_default().into_iter().map(|p| p.name).collect(),
    };
    Ok(out
        .lines()
        .filter_map(|l| {
            let (n, d) = l.split_once(':')?;
            let n = n.trim();
            if n.is_empty() || n.contains(' ') || n.starts_with("tlmgr") {
                return None;
            }
            Some(PackageInfo { name: n.into(), description: d.trim().into(), installed: installed.contains(n) })
        })
        .take(300)
        .collect())
}

/// Which TeX Live package provides `file` (e.g. "foo.sty")?
pub fn which_package_provides(distro: &TexDistro, file: &str) -> anyhow::Result<Vec<String>> {
    let file = validate_pkg_arg(file, true)?;
    let file_base = file.rsplit('/').next().unwrap_or(file);
    if distro.kind == "miktex" {
        let stem = file_base
            .strip_suffix(".sty")
            .or_else(|| file_base.strip_suffix(".cls"))
            .unwrap_or(file_base);
        return Ok(vec![stem.to_string()]);
    }
    let tlmgr = tlmgr(distro, &[])?;
    let out = run(distro, &tlmgr, &["search", "--global", "--file", "--", &format!("/{file}")], None)?;
    let mut pkgs = Vec::new();
    for l in out.lines() {
        if !l.starts_with(' ') && !l.starts_with('\t') && l.ends_with(':') {
            let n = l.trim_end_matches(':').trim().to_string();
            if !n.is_empty() && !pkgs.contains(&n) {
                pkgs.push(n);
            }
        }
    }
    Ok(pkgs)
}

pub fn install(distro: &TexDistro, names: &[String]) -> anyhow::Result<String> {
    if names.is_empty() {
        return Ok(String::new());
    }
    for n in names {
        validate_pkg_arg(n, false)?;
    }
    if distro.kind == "miktex" {
        let (exe, modern) = miktex_tool(distro)?;
        let mut out = String::new();
        for n in names {
            if modern {
                out.push_str(&run(distro, &exe, &["packages", "install", n], None)?);
            } else {
                let flag = format!("--install={n}");
                out.push_str(&run(distro, &exe, &[&flag], None)?);
            }
        }
        return Ok(out);
    }
    let tlmgr = tlmgr(distro, names)?;
    // MacTeX and system-wide TeX Live on macOS/Linux usually belong to root: use the user tree.
    #[cfg(unix)]
    if let Some(root) = distro.root.as_deref() {
        if !crate::util::is_dir_writable(&root.join("tlpkg")) {
            return install_usermode(distro, &tlmgr, names, root);
        }
    }
    let mut args = vec!["install"];
    let refs: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
    args.extend(refs);
    let res = run(distro, &tlmgr, &args, None);
    #[cfg(unix)]
    let res = res.map_err(|e| {
        if is_permission_error(&format!("{e:#}")) {
            anyhow::anyhow!("{e:#}\n\nYour TeX Live is not writable for your user. Install the package from Terminal with:\n  sudo tlmgr install {}", names.join(" "))
        } else {
            e
        }
    });
    res
}

pub fn update_all(distro: &TexDistro) -> anyhow::Result<String> {
    if distro.kind == "miktex" {
        let (exe, modern) = miktex_tool(distro)?;
        return if modern {
            run(distro, &exe, &["packages", "update"], None)
        } else {
            run(distro, &exe, &["--update"], None)
        };
    }
    let tlmgr = tlmgr(distro, &[])?;
    #[cfg(unix)]
    if let Some(root) = distro.root.as_deref() {
        if !crate::util::is_dir_writable(&root.join("tlpkg")) {
            anyhow::bail!(
                "{} is not writable for your user, so VellTeX cannot update it. Update it from Terminal with:\n  sudo tlmgr update --self --all",
                root.display()
            );
        }
    }
    let mut out = run(distro, &tlmgr, &["update", "--self"], None).unwrap_or_default();
    out.push_str(&run(distro, &tlmgr, &["update", "--all"], None)?);
    Ok(out)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportResult {
    pub installed_files: Vec<String>,
    pub target: String,
    pub notes: Vec<String>,
}

/// Where a TeX file belongs inside a TDS tree.
fn tds_subdir(ext: &str, pkg: &str) -> Option<String> {
    Some(match ext {
        "sty" | "cls" | "def" | "cfg" | "clo" | "fd" | "ldf" | "tex" => format!("tex/latex/{pkg}"),
        "bst" => format!("bibtex/bst/{pkg}"),
        "bib" => format!("bibtex/bib/{pkg}"),
        "bbx" | "cbx" | "lbx" | "dbx" => format!("tex/latex/{pkg}"),
        "ist" => format!("makeindex/{pkg}"),
        "otf" => format!("fonts/opentype/{pkg}"),
        "ttf" => format!("fonts/truetype/{pkg}"),
        "pfb" => format!("fonts/type1/{pkg}"),
        "tfm" => format!("fonts/tfm/{pkg}"),
        "vf" => format!("fonts/vf/{pkg}"),
        "map" => format!("fonts/map/dvips/{pkg}"),
        "enc" => format!("fonts/enc/dvips/{pkg}"),
        "lua" => format!("tex/latex/{pkg}"),
        _ => return None,
    })
}

struct CleanupDir(PathBuf);
impl Drop for CleanupDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

static STAGE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Import downloaded package files. `scope` is "project" (copy into the project — also works on
/// Overleaf) or "global" (TEXMFLOCAL, available to every project).
pub fn import_local(distro: Option<&TexDistro>, sources: &[PathBuf], scope: &str, project: Option<&Path>) -> anyhow::Result<ImportResult> {
    let seq = STAGE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let staging = crate::util::local_dir()
        .join("pkg-staging")
        .join(format!("{}-{}-{seq}", crate::util::now_ms(), std::process::id()));
    std::fs::create_dir_all(&staging)?;
    let _cleanup = CleanupDir(staging.clone());
    let mut notes = Vec::new();
    // 1. Gather files (unzip archives safely with streaming + size limit).
    const MAX_PKG_BYTES: u64 = 128 * 1024 * 1024;
    let mut total_bytes: u64 = 0;
    let mut files: Vec<PathBuf> = Vec::new();
    let stage_dest = |name: &std::ffi::OsStr| -> PathBuf {
        let base = staging.join(name);
        if !base.exists() {
            return base;
        }
        let stem = Path::new(name).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let ext = Path::new(name).extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
        for n in 2..1000 {
            let cand = staging.join(format!("{stem}-{n}{ext}"));
            if !cand.exists() {
                return cand;
            }
        }
        base
    };
    for s in sources {
        let ext = s.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        if ext == "zip" {
            let mut z = zip::ZipArchive::new(std::fs::File::open(s)?)?;
            for i in 0..z.len() {
                let e = z.by_index(i)?;
                let Some(rel) = e.enclosed_name() else { continue };
                if e.is_dir() {
                    continue;
                }
                let Some(fname) = rel.file_name() else { continue };
                let out = stage_dest(fname);
                let mut f = std::fs::File::create(&out)?;
                let mut limited = e.take(MAX_PKG_BYTES.saturating_sub(total_bytes) + 1);
                let copied = std::io::copy(&mut limited, &mut f)?;
                total_bytes += copied;
                if total_bytes > MAX_PKG_BYTES {
                    anyhow::bail!("Package archive exceeds 128 MB uncompressed limit.");
                }
                files.push(out);
            }
        } else if s.is_dir() {
            for e in walkdir::WalkDir::new(s).into_iter().flatten() {
                if e.file_type().is_file() {
                    let out = stage_dest(e.file_name());
                    std::fs::copy(e.path(), &out)?;
                    files.push(out);
                }
            }
        } else if let Some(fname) = s.file_name() {
            let out = stage_dest(fname);
            std::fs::copy(s, &out)?;
            files.push(out);
        }
    }
    // 2. Unpack .ins installers (docstrip) to generate .sty/.cls.
    let has_sty = files.iter().any(|f| f.extension().map(|e| e == "sty" || e == "cls").unwrap_or(false));
    if !has_sty {
        if let Some(d) = distro {
            let ins: Vec<PathBuf> = files.iter().filter(|f| f.extension().map(|e| e == "ins").unwrap_or(false)).cloned().collect();
            for i in ins {
                let latex = d.require("latex").or_else(|_| d.require("pdflatex"))?;
                let name = i.file_name().unwrap().to_string_lossy().to_string();
                match run(d, &latex, &["-interaction=nonstopmode", &name], Some(&staging)) {
                    Ok(_) => notes.push(format!("Generated package files from {name}")),
                    Err(e) => notes.push(format!("Could not run {name}: {e}")),
                }
            }
            for e in std::fs::read_dir(&staging)?.flatten() {
                let p = e.path();
                if !files.contains(&p) {
                    files.push(p);
                }
            }
        }
    }
    let pkg_name = files
        .iter()
        .find(|f| f.extension().map(|e| e == "sty" || e == "cls").unwrap_or(false))
        .or_else(|| files.first())
        .and_then(|f| f.file_stem())
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "imported".into());
    // 3. Install.
    let mut installed = Vec::new();
    let target;
    if scope == "project" {
        let root = project.ok_or_else(|| anyhow::anyhow!("no project open"))?;
        target = root.to_string_lossy().to_string();
        for f in &files {
            let ext = f.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
            if tds_subdir(&ext, &pkg_name).is_some() {
                let fname = f.file_name().ok_or_else(|| anyhow::anyhow!("bad staged filename"))?;
                let dst = crate::util::resolve_in(root, &fname.to_string_lossy())?;
                std::fs::copy(f, &dst)?;
                installed.push(crate::util::rel_path(root, &dst));
            }
        }
        notes.push("Files were copied into the project root, so the project also compiles on Overleaf.".into());
    } else {
        let d = distro.ok_or_else(|| anyhow::anyhow!("no TeX distribution found"))?;
        #[cfg(windows)]
        let (texmf, is_home) = (
            d.texmf_local
                .clone()
                .or_else(|| d.root.as_ref().map(|r| r.join("texmf-local")))
                .unwrap_or_else(|| crate::util::local_dir().join("texmf")),
            false,
        );
        // macOS/Linux: TEXMFLOCAL when this user may write to it (it usually belongs to root),
        // otherwise the personal tree TEXMFHOME (~/Library/texmf, ~/texmf), which needs no mktexlsr.
        #[cfg(not(windows))]
        let (texmf, is_home) = {
            let local = d
                .texmf_local
                .clone()
                .or_else(|| d.root.as_ref().map(|r| r.join("texmf-local")))
                .filter(|p| crate::util::is_dir_writable(p));
            match local {
                Some(l) => (l, false),
                None => match super::distro::kpse_var(d, "TEXMFHOME") {
                    Some(h) => (h, true),
                    None => (crate::util::local_dir().join("texmf"), false),
                },
            }
        };
        target = texmf.to_string_lossy().to_string();
        for f in &files {
            let ext = f.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
            if let Some(sub) = tds_subdir(&ext, &pkg_name) {
                let dir = texmf.join(sub);
                std::fs::create_dir_all(&dir)?;
                let dst = dir.join(f.file_name().unwrap());
                std::fs::copy(f, &dst)?;
                installed.push(dst.to_string_lossy().to_string());
            }
        }
        // Refresh the filename database (TEXMFHOME is searched on disk and has no ls-R).
        if is_home {
            notes.push(format!("Installed into your personal TeX tree ({}).", texmf.display()));
        } else if let Some(mk) = d.tool("mktexlsr").or_else(|| d.tool("texhash")).cloned() {
            let _ = run(d, &mk, &[&texmf.to_string_lossy()], None);
            notes.push("Refreshed the TeX filename database (mktexlsr).".into());
        } else if d.kind == "miktex" {
            if let Some(init) = d.tool("initexmf").cloned() {
                let _ = run(d, &init, &["--update-fndb"], None);
            }
        }
    }
    if installed.is_empty() {
        anyhow::bail!("No TeX package files (.sty, .cls, .bst, fonts…) were found in the selection.");
    }
    Ok(ImportResult { installed_files: installed, target, notes })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_pkg_arg_blocks_injection_and_flags() {
        assert!(validate_pkg_arg("amsmath", false).is_ok());
        assert!(validate_pkg_arg("tikz-cd", false).is_ok());
        assert!(validate_pkg_arg("booktabs.sty", true).is_ok());
        assert!(validate_pkg_arg("tex/latex/foo.sty", true).is_ok());

        assert!(validate_pkg_arg("", false).is_err());
        assert!(validate_pkg_arg("-rf", false).is_err());
        assert!(validate_pkg_arg("--repository=http://evil", false).is_err());
        assert!(validate_pkg_arg("foo&calc.exe", false).is_err());
        assert!(validate_pkg_arg("foo|whoami", false).is_err());
        assert!(validate_pkg_arg("foo;bar", false).is_err());
        assert!(validate_pkg_arg("foo%PATH%", false).is_err());
        assert!(validate_pkg_arg("../etc/passwd", true).is_err());
        assert!(validate_pkg_arg("foo/bar", false).is_err());
    }

    #[test]
    fn unmanaged_tex_advice_and_permission_errors() {
        let m = unmanaged_tex_message("TeX Live 2023/Debian (system packages)", &["siunitx".into()]);
        assert!(m.contains("TeX Live 2023/Debian"), "{m}");
        assert!(m.contains("VellTeX's TeX Live installer"), "{m}");
        assert!(is_permission_error("mkdir /usr/local/texlive/2026/tlpkg/backups: Permission denied"));
        assert!(is_permission_error("tlmgr: You don't have permission to change the installation"));
        assert!(!is_permission_error("package foo not present in repository"));
    }
}
