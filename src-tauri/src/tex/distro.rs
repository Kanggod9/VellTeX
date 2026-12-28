//! Detection of the TeX distribution.
//!
//! Search order on every OS: the `tex.binDir` setting, a portable TeX Live next to the executable
//! (searched upwards; also the source checkout in dev builds), the TeX Live installed by VellTeX's
//! one-click installer (`<local_dir>/texlive/bin/<platform>`), then per OS:
//! * **Windows:** `PATH`, `C:/texlive/<year>/bin/windows`, MiKTeX (per-user, then per-machine).
//! * **macOS:** `/Library/TeX/texbin` (MacTeX's stable link folder), `/usr/local/texlive/<year>/bin/…`
//!   (newest year first), TinyTeX (`~/Library/TinyTeX`), Homebrew/MacPorts, then `PATH`. Apps started
//!   from Finder/Dock do not inherit the shell PATH, so the explicit folders matter.
//! * **Linux:** `/usr/local/texlive/<year>/bin/…` (newest first), TinyTeX (`~/.TinyTeX`), `PATH`,
//!   then `/usr/bin` (TeX Live packaged by the distribution, where tlmgr is disabled).

use crate::util::which;
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TexDistro {
    /// "texlive" | "miktex" | "other" (MacTeX, TinyTeX and distribution packages are "texlive").
    pub kind: String,
    /// Human readable, e.g. "TeX Live 2026", "MacTeX (TeX Live 2026)", "TeX Live 2023/Debian (system packages)"
    pub name: String,
    pub version_line: String,
    pub bin_dir: PathBuf,
    /// Root of the installation (TEXDIR for TeX Live).
    pub root: Option<PathBuf>,
    /// Whether this is the portable TeX Live shipped next to VellTeX (or installed by VellTeX).
    pub bundled: bool,
    /// tool name -> absolute path, for the tools that exist.
    pub tools: BTreeMap<String, PathBuf>,
    /// TEXMFLOCAL / TEXMFHOME tree where user-imported packages go.
    pub texmf_local: Option<PathBuf>,
    /// TeX Live without its own TEXDIR (Linux distribution packages, Homebrew): tlmgr cannot manage it.
    pub system_packaged: bool,
    /// The tools are in a Docker image: `tools` holds plain names, and only `sandbox::Runner` can start them.
    #[serde(skip)]
    pub sandbox: Option<std::sync::Arc<super::sandbox::DockerSandbox>>,
}

const TOOLS: &[&str] = &[
    "pdflatex", "xelatex", "lualatex", "latex", "pdftex", "xetex", "luatex", "latexmk", "bibtex", "bibtex8",
    "biber", "makeindex", "makeglossaries", "xindy", "texindy", "dvipdfmx", "dvips", "kpsewhich", "mktexlsr",
    "texhash", "tlmgr", "texcount", "chktex", "synctex", "mpm", "miktex", "initexmf", "latexindent", "etex",
];

impl TexDistro {
    pub fn tool(&self, name: &str) -> Option<&PathBuf> {
        self.tools.get(name)
    }

    pub fn require(&self, name: &str) -> anyhow::Result<PathBuf> {
        self.tools
            .get(name)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("`{name}` is not available in {} ({})", self.name, self.bin_dir.display()))
    }
}

/// TeX Live's names for this platform's `bin/<platform>` folder, preferred first.
pub fn texlive_platforms() -> &'static [&'static str] {
    if cfg!(windows) {
        &["windows", "win32"]
    } else if cfg!(target_os = "macos") {
        &["universal-darwin", "x86_64-darwinlegacy", "x86_64-darwin"]
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        &["aarch64-linux"]
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        &["x86_64-linux", "x86_64-linuxmusl"]
    } else if cfg!(target_os = "linux") {
        &["i386-linux", "armhf-linux"]
    } else if cfg!(target_os = "freebsd") {
        &["amd64-freebsd", "i386-freebsd"]
    } else {
        &[]
    }
}

/// `<texdir>/bin/<platform>` for every platform name of this OS.
fn texlive_bins(texdir: &Path) -> Vec<PathBuf> {
    texlive_platforms().iter().map(|p| texdir.join("bin").join(p)).collect()
}

/// `<texdir>/bin/<platform>` for this OS's platform names, followed by every other folder in
/// `<texdir>/bin` (sorted), so an installer that picked a different platform name is still found.
pub fn installed_bins(texdir: &Path) -> Vec<PathBuf> {
    let mut out = texlive_bins(texdir);
    let mut others: Vec<PathBuf> = std::fs::read_dir(texdir.join("bin"))
        .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect())
        .unwrap_or_default();
    others.sort();
    for o in others {
        if !out.contains(&o) {
            out.push(o);
        }
    }
    out
}

/// TeX Live year folders below `base` (e.g. `/usr/local/texlive/2026`), newest year first,
/// expanded to their `bin/<platform>` folders that exist.
pub fn texlive_year_bins(base: &Path, platforms: &[&str]) -> Vec<PathBuf> {
    let mut years: Vec<(u32, PathBuf)> = std::fs::read_dir(base)
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| {
                    let name = e.file_name().to_string_lossy().to_string();
                    let y: u32 = name.parse().ok().filter(|_| name.len() == 4)?;
                    Some((y, e.path()))
                })
                .collect()
        })
        .unwrap_or_default();
    years.sort_by_key(|b| std::cmp::Reverse(b.0));
    let mut out = Vec::new();
    for (_, dir) in years {
        for p in platforms {
            let bin = dir.join("bin").join(p);
            if bin.is_dir() {
                out.push(bin);
            }
        }
    }
    out
}

/// A place to look for TeX binaries.
struct Candidate {
    bin: PathBuf,
    bundled: bool,
    /// What the location implies ("MacTeX", "TinyTeX", "Homebrew", "MacPorts", "system"), or "".
    hint: &'static str,
}

fn cand(bin: PathBuf, bundled: bool, hint: &'static str) -> Candidate {
    Candidate { bin, bundled, hint }
}

/// Candidate `bin` directories, in priority order.
fn candidates(override_bin: Option<&Path>) -> Vec<Candidate> {
    let mut out: Vec<Candidate> = Vec::new();
    if let Some(o) = override_bin {
        out.push(cand(o.to_path_buf(), false, ""));
        // Also accept the TeX Live root (TEXDIR) instead of its bin folder.
        for b in texlive_bins(o) {
            out.push(cand(b, false, ""));
        }
    }
    // Portable TeX Live next to the app: walk up from the executable.
    if let Ok(exe) = std::env::current_exe() {
        let mut dir = exe.parent().map(|p| p.to_path_buf());
        for _ in 0..6 {
            if let Some(d) = dir.clone() {
                for b in texlive_bins(&d.join("texlive")) {
                    out.push(cand(b, true, ""));
                }
                dir = d.parent().map(|p| p.to_path_buf());
            }
        }
    }
    // Source checkout (dev builds).
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    if let Some(repo) = manifest.parent() {
        for b in texlive_bins(&repo.join("texlive")) {
            out.push(cand(b, true, ""));
        }
    }
    // TeX Live installed by VellTeX's installer: this platform's names first, then any other
    // `bin/<platform>` folder it created.
    for b in installed_bins(&crate::util::local_dir().join("texlive")) {
        out.push(cand(b, true, ""));
    }
    os_candidates(&mut out);
    out
}

#[cfg(windows)]
fn os_candidates(out: &mut Vec<Candidate>) {
    // PATH
    if let Some(p) = which("pdflatex") {
        if let Some(d) = p.parent() {
            out.push(cand(d.to_path_buf(), false, ""));
        }
    }
    // Standard TeX Live and MiKTeX locations.
    for year in (2018..=2030).rev() {
        out.push(cand(PathBuf::from(format!("C:/texlive/{year}/bin/windows")), false, ""));
        out.push(cand(PathBuf::from(format!("C:/texlive/{year}/bin/win32")), false, ""));
    }
    if let Some(l) = dirs::data_local_dir() {
        out.push(cand(l.join("Programs").join("MiKTeX").join("miktex").join("bin").join("x64"), false, ""));
    }
    out.push(cand(PathBuf::from("C:/Program Files/MiKTeX/miktex/bin/x64"), false, ""));
}

#[cfg(target_os = "macos")]
fn os_candidates(out: &mut Vec<Candidate>) {
    let plats = texlive_platforms();
    out.push(cand(PathBuf::from("/Library/TeX/texbin"), false, "MacTeX"));
    for b in texlive_year_bins(Path::new("/usr/local/texlive"), plats) {
        out.push(cand(b, false, ""));
    }
    if let Some(home) = dirs::home_dir() {
        for b in texlive_bins(&home.join("Library").join("TinyTeX")) {
            out.push(cand(b, false, "TinyTeX"));
        }
    }
    out.push(cand(PathBuf::from("/opt/homebrew/bin"), false, "Homebrew"));
    out.push(cand(PathBuf::from("/usr/local/bin"), false, "Homebrew"));
    out.push(cand(PathBuf::from("/opt/local/bin"), false, "MacPorts"));
    if let Some(p) = which("pdflatex") {
        if let Some(d) = p.parent() {
            out.push(cand(d.to_path_buf(), false, ""));
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn os_candidates(out: &mut Vec<Candidate>) {
    let plats = texlive_platforms();
    for b in texlive_year_bins(Path::new("/usr/local/texlive"), plats) {
        out.push(cand(b, false, ""));
    }
    for b in texlive_year_bins(Path::new("/opt/texlive"), plats) {
        out.push(cand(b, false, ""));
    }
    if let Some(home) = dirs::home_dir() {
        for b in texlive_bins(&home.join(".TinyTeX")) {
            out.push(cand(b, false, "TinyTeX"));
        }
    }
    if let Some(p) = which("pdflatex") {
        if let Some(d) = p.parent() {
            out.push(cand(d.to_path_buf(), false, ""));
        }
    }
    out.push(cand(PathBuf::from("/usr/bin"), false, ""));
}

#[cfg(not(any(windows, unix)))]
fn os_candidates(out: &mut Vec<Candidate>) {
    if let Some(p) = which("pdflatex") {
        if let Some(d) = p.parent() {
            out.push(cand(d.to_path_buf(), false, ""));
        }
    }
}

fn find_tool(bin: &Path, name: &str) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        for ext in ["exe", "bat", "cmd"] {
            let p = bin.join(format!("{name}.{ext}"));
            if p.is_file() {
                return Some(p);
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        let p = bin.join(name);
        crate::util::is_executable(&p).then_some(p)
    }
}

/// TEXDIR of a TeX Live `bin/<platform>` folder (Unix): follows links such as MacTeX's
/// `/Library/TeX/texbin` and requires `<TEXDIR>/texmf-dist` so that distribution packages
/// (`/usr/bin`) report no root.
#[cfg(not(windows))]
fn texlive_root(bin: &Path) -> Option<PathBuf> {
    let check = |b: &Path| -> Option<PathBuf> {
        let parent = b.parent()?;
        if parent.file_name()? != "bin" {
            return None;
        }
        let root = parent.parent()?;
        root.join("texmf-dist").is_dir().then(|| root.to_path_buf())
    };
    check(bin).or_else(|| std::fs::canonicalize(bin).ok().and_then(|c| check(&c))).or_else(|| {
        // `bin` may be a plain folder of links into the real bin folder (e.g. Homebrew).
        let real = std::fs::canonicalize(bin.join("pdflatex")).ok()?;
        check(real.parent()?)
    })
}

/// First tree of a kpathsea variable value such as `{!!/a,/b}` or `/a:/b`.
pub fn first_texmf_path(value: &str) -> Option<PathBuf> {
    let v = value.trim().trim_start_matches('{').trim_end_matches('}');
    let sep: &[char] = if cfg!(windows) { &[',', ';'] } else { &[',', ':'] };
    v.split(sep)
        .map(|s| s.trim().trim_start_matches("!!").trim_start_matches('{').trim_end_matches('}').trim())
        .find(|s| !s.is_empty())
        .map(PathBuf::from)
}

/// `kpsewhich -var-value=<var>` (first tree), for TEXMFLOCAL / TEXMFHOME.
pub fn kpse_var(d: &TexDistro, var: &str) -> Option<PathBuf> {
    let kpse = d.tool("kpsewhich")?;
    let arg = format!("-var-value={var}");
    let (code, out, _) =
        crate::util::run_capture_timeout(kpse, &[arg.as_str()], None, Some(&d.bin_dir), std::time::Duration::from_secs(15)).ok()?;
    if code != 0 {
        return None;
    }
    first_texmf_path(out.lines().next().unwrap_or(""))
}

/// Human-readable name of a TeX Live found at `bin` (hint from the candidate location).
#[cfg_attr(windows, allow(dead_code))]
fn texlive_name(base: &str, hint: &str, bin: &Path, system_packaged: bool) -> String {
    let tinytex = hint == "TinyTeX" || bin.to_string_lossy().to_lowercase().contains("tinytex");
    if tinytex {
        format!("TinyTeX ({base})")
    } else if hint == "MacTeX" {
        format!("MacTeX ({base})")
    } else if hint == "Homebrew" || hint == "MacPorts" {
        format!("{base} ({hint})")
    } else if system_packaged {
        format!("{base} (system packages)")
    } else {
        base.to_string()
    }
}

/// Detect the best available distribution.
pub fn detect(override_bin: Option<&Path>) -> Option<TexDistro> {
    for Candidate { bin, bundled, hint } in candidates(override_bin) {
        let Some(pdflatex) = find_tool(&bin, "pdflatex") else { continue };
        let mut tools = BTreeMap::new();
        for t in TOOLS {
            if let Some(p) = find_tool(&bin, t) {
                tools.insert((*t).to_string(), p);
            }
        }
        let version_line = crate::util::run_capture_timeout(
            &pdflatex,
            &["--version"],
            None,
            Some(&bin),
            std::time::Duration::from_secs(10),
        )
        .map(|(_, out, _)| out.lines().next().unwrap_or("").to_string())
        .unwrap_or_default();
        let lower = version_line.to_lowercase();
        #[allow(unused_mut)]
        let (kind, mut name) = if lower.contains("miktex") || tools.contains_key("miktex") || tools.contains_key("mpm") {
            ("miktex", extract_paren(&version_line).unwrap_or_else(|| "MiKTeX".into()))
        } else if lower.contains("tex live") {
            ("texlive", extract_paren(&version_line).unwrap_or_else(|| "TeX Live".into()))
        } else {
            ("other", "TeX".to_string())
        };
        #[cfg(windows)]
        let (root, texmf_local, system_packaged) = {
            let _ = hint;
            let root = if kind == "texlive" { bin.parent().and_then(|p| p.parent()).map(|p| p.to_path_buf()) } else { None };
            let texmf_local = root.as_ref().map(|r| r.join("texmf-local")).filter(|p| p.is_dir());
            (root, texmf_local, false)
        };
        #[cfg(not(windows))]
        let (root, texmf_local, system_packaged) = {
            let root = if kind == "texlive" { texlive_root(&bin) } else { None };
            let system_packaged = kind == "texlive" && root.is_none() && !bundled;
            if kind == "texlive" {
                name = texlive_name(&name, hint, &bin, system_packaged);
            }
            (root, None, system_packaged)
        };
        let mut d = TexDistro {
            kind: kind.into(),
            name,
            version_line,
            bin_dir: bin,
            root,
            bundled,
            tools,
            texmf_local,
            system_packaged,
            sandbox: None,
        };
        if d.kind == "texlive" {
            // Query kpsewhich on all platforms (including Windows where standard TeX Live uses `<TEXDIR>/../texmf-local`).
            if let Some(local) = kpse_var(&d, "TEXMFLOCAL").filter(|p| p.is_dir()) {
                d.texmf_local = Some(local);
            } else if d.texmf_local.is_none() {
                d.texmf_local = d.root.as_ref().map(|r| r.join("texmf-local")).filter(|p| p.is_dir());
            }
        }
        return Some(d);
    }
    None
}

fn extract_paren(s: &str) -> Option<String> {
    let start = s.rfind('(')?;
    let end = s[start..].find(')')? + start;
    Some(s[start + 1..end].trim().to_string())
}

/// Inherited environment variables cleared for every TeX-related child process so external
/// user settings cannot redirect outputs or alter timestamps unexpectedly.
pub const TEX_ENV_REMOVALS: &[&str] = &["TEXMF_OUTPUT_DIRECTORY", "SOURCE_DATE_EPOCH"];

/// Environment applied to every TeX-related child process.
///
/// PATH starts with the TeX bin folder; on macOS/Linux the standard tool folders (Homebrew,
/// `/usr/local/bin` with MacTeX's Ghostscript, `~/.local/bin`, …) are appended when missing, because
/// TeX tools call `gs`, `perl` and friends by name.
pub fn tex_env(d: &TexDistro) -> Vec<(String, std::ffi::OsString)> {
    vec![
        ("PATH".into(), crate::util::prepend_path(&d.bin_dir)),
        // Unwrapped logs are far easier to parse reliably.
        ("max_print_line".into(), "10000".into()),
        ("error_line".into(), "254".into()),
        ("half_error_line".into(), "238".into()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn year_bins_newest_first_and_only_existing_platforms() {
        let tmp = std::env::temp_dir().join(format!("vt_test_tlyears_{}", crate::util::now_ms()));
        for (y, p) in [("2023", "x86_64-linux"), ("2026", "x86_64-linux"), ("2024", "universal-darwin"), ("2025", "x86_64-linux")] {
            std::fs::create_dir_all(tmp.join(y).join("bin").join(p)).unwrap();
        }
        std::fs::create_dir_all(tmp.join("texmf-local")).unwrap();
        std::fs::create_dir_all(tmp.join("20260").join("bin").join("x86_64-linux")).unwrap();
        let got = texlive_year_bins(&tmp, &["x86_64-linux"]);
        let want: Vec<PathBuf> = ["2026", "2025", "2023"].iter().map(|y| tmp.join(y).join("bin").join("x86_64-linux")).collect();
        assert_eq!(got, want);
        let mac = texlive_year_bins(&tmp, &["universal-darwin", "x86_64-darwinlegacy"]);
        assert_eq!(mac, vec![tmp.join("2024").join("bin").join("universal-darwin")]);
        assert!(texlive_year_bins(&tmp.join("missing"), &["x86_64-linux"]).is_empty());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn installed_bins_prefers_platform_then_scans_bin() {
        let tmp = std::env::temp_dir().join(format!("vt_test_tlinst_{}", crate::util::now_ms()));
        std::fs::create_dir_all(tmp.join("bin").join("custom-platform")).unwrap();
        std::fs::create_dir_all(tmp.join("bin").join(texlive_platforms()[0])).unwrap();
        let got = installed_bins(&tmp);
        assert_eq!(got[0], tmp.join("bin").join(texlive_platforms()[0]));
        assert!(got.contains(&tmp.join("bin").join("custom-platform")));
        assert_eq!(got.iter().filter(|p| **p == tmp.join("bin").join(texlive_platforms()[0])).count(), 1);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn platform_names_match_this_os() {
        let p = texlive_platforms();
        if cfg!(windows) {
            assert_eq!(p[0], "windows");
        } else if cfg!(target_os = "macos") {
            assert_eq!(p[0], "universal-darwin");
        } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            assert_eq!(p[0], "x86_64-linux");
        }
    }

    #[test]
    fn first_texmf_path_strips_braces_and_bangs() {
        assert_eq!(first_texmf_path("/usr/local/share/texmf\n"), Some(PathBuf::from("/usr/local/share/texmf")));
        assert_eq!(first_texmf_path("{!!/a/texmf-local,/b}"), Some(PathBuf::from("/a/texmf-local")));
        assert_eq!(first_texmf_path("  "), None);
    }

    #[test]
    fn names_describe_the_installation() {
        let b = Path::new("/x/bin");
        assert_eq!(texlive_name("TeX Live 2026", "MacTeX", b, false), "MacTeX (TeX Live 2026)");
        assert_eq!(texlive_name("TeX Live 2026", "", Path::new("/home/u/.TinyTeX/bin/x86_64-linux"), false), "TinyTeX (TeX Live 2026)");
        assert_eq!(texlive_name("TeX Live 2023/Debian", "", Path::new("/usr/bin"), true), "TeX Live 2023/Debian (system packages)");
        assert_eq!(texlive_name("TeX Live 2026", "Homebrew", b, false), "TeX Live 2026 (Homebrew)");
        assert_eq!(texlive_name("TeX Live 2026", "", b, false), "TeX Live 2026");
    }

    #[cfg(unix)]
    #[test]
    fn find_tool_requires_exec_bit_and_root_needs_texmf_dist() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = std::env::temp_dir().join(format!("vt_test_tltool_{}", crate::util::now_ms()));
        let bin = tmp.join("2026").join("bin").join("x86_64-linux");
        std::fs::create_dir_all(&bin).unwrap();
        let f = bin.join("pdflatex");
        std::fs::write(&f, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(find_tool(&bin, "pdflatex").is_none());
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(find_tool(&bin, "pdflatex"), Some(f));
        assert_eq!(texlive_root(&bin), None);
        std::fs::create_dir_all(tmp.join("2026").join("texmf-dist")).unwrap();
        assert_eq!(texlive_root(&bin), Some(tmp.join("2026")));
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
