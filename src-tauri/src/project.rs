//! Projects are plain folders (fully Overleaf/Git/cloud compatible). VellTeX metadata lives in
//! `<project>/.velltex/project.json` and is ignored by Overleaf.

use crate::util::{is_text_file, rel_path, resolve_in, write_atomic};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProjectMeta {
    pub name: String,
    pub main_file: String,
    pub engine: String,
    pub bib_tool: String,
    /// Spelling language of this project, used only when `spell_language_chosen` (projects follow
    /// the app setting otherwise; older projects stored "en-US" without choosing it).
    pub spell_language: String,
    pub spell_language_chosen: bool,
    pub dictionary: Vec<String>,
    pub tags: Vec<String>,
    pub archived: bool,
    pub shell_escape: bool,
    pub created: i64,
    pub last_opened: i64,
    pub template: Option<String>,
}

impl Default for ProjectMeta {
    fn default() -> Self {
        ProjectMeta {
            name: String::new(),
            main_file: "main.tex".into(),
            engine: "pdflatex".into(),
            bib_tool: "auto".into(),
            spell_language: String::new(),
            spell_language_chosen: false,
            dictionary: vec![],
            tags: vec![],
            archived: false,
            shell_escape: false,
            created: 0,
            last_opened: 0,
            template: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectInfo {
    pub path: String,
    pub meta: ProjectMeta,
    pub modified: i64,
    pub is_git: bool,
    /// "OneDrive" | "Google Drive" | "Dropbox" | "iCloud" | "Box" when inside a synced folder.
    pub cloud: Option<String>,
    pub exists: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileNode {
    pub path: String,
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub children: Vec<FileNode>,
}

pub fn meta_path(root: &Path) -> PathBuf {
    root.join(".velltex").join("project.json")
}

pub fn read_meta(root: &Path) -> ProjectMeta {
    let mut m: ProjectMeta = std::fs::read_to_string(meta_path(root))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| detect_meta(root));
    if m.name.is_empty() {
        m.name = root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    }
    m
}

pub fn write_meta(root: &Path, m: &ProjectMeta) -> anyhow::Result<()> {
    let s = serde_json::to_string_pretty(m)?;
    write_atomic(&meta_path(root), s.as_bytes())
}

/// Guess main file, engine and bibliography tool for a folder without metadata (e.g. an Overleaf zip).
pub fn detect_meta(root: &Path) -> ProjectMeta {
    let mut m = ProjectMeta {
        name: root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
        ..Default::default()
    };
    m.main_file = detect_main_file(root).unwrap_or_else(|| "main.tex".into());
    if let Ok(text) = std::fs::read_to_string(root.join(&m.main_file)) {
        m.engine = detect_engine(root, &text);
        if text.contains("biblatex") {
            m.bib_tool = if text.contains("backend=bibtex") { "bibtex".into() } else { "biber".into() };
        }
    }
    m
}

/// Overleaf-like main file detection: main.tex, else a root .tex with \documentclass and \begin{document}.
pub fn detect_main_file(root: &Path) -> Option<String> {
    if root.join("main.tex").is_file() {
        return Some("main.tex".into());
    }
    let mut candidates: Vec<(i32, String)> = Vec::new();
    for e in walkdir::WalkDir::new(root).max_depth(3).into_iter().flatten() {
        let p = e.path();
        if p.extension().map(|x| x == "tex").unwrap_or(false) {
            if let Ok(t) = std::fs::read_to_string(p) {
                let has_class = t.contains("\\documentclass");
                let has_doc = t.contains("\\begin{document}");
                if has_class && has_doc {
                    let rel = rel_path(root, p);
                    let mut score = 10 - (e.depth() as i32) * 3;
                    let stem = p.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
                    if ["main", "thesis", "paper", "report", "article", "manuscript", "document"].contains(&stem.as_str()) {
                        score += 5;
                    }
                    if t.contains("\\subfile") || t.contains("{subfiles}") && t.contains("\\documentclass[") {
                        score -= 1;
                    }
                    candidates.push((score, rel));
                }
            }
        }
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    candidates.into_iter().next().map(|c| c.1)
}

pub fn detect_engine(root: &Path, main_text: &str) -> String {
    // latexmkrc used on Overleaf
    for rc in ["latexmkrc", ".latexmkrc"] {
        if let Ok(t) = std::fs::read_to_string(root.join(rc)) {
            let t = t.replace(' ', "");
            if t.contains("$pdf_mode=5") || t.contains("xelatex") {
                return "xelatex".into();
            }
            if t.contains("$pdf_mode=4") || t.contains("lualatex") {
                return "lualatex".into();
            }
        }
    }
    for line in main_text.lines().take(20) {
        let f = line.to_lowercase();
        if f.contains("ts-program") || f.contains("!tex program") {
            for e in ["xelatex", "lualatex", "pdflatex"] {
                if f.contains(e) {
                    return e.into();
                }
            }
        }
    }
    let mut needs_lua = false;
    for line in main_text.lines() {
        let code = crate::overleaf::strip_tex_comment(line);
        if code.contains("{fontspec}")
            || code.contains("{xeCJK}")
            || code.contains("{ctexart}")
            || code.contains("{ctexrep}")
            || code.contains("{ctexbook}")
            || code.contains("{ctexbeamer}")
            || code.contains("{polyglossia}")
            || code.contains("{unicode-math}")
            || code.contains("\\setmainfont")
        {
            return "xelatex".into();
        }
        if code.contains("{luacode}") || code.contains("\\directlua") || code.contains("{luatexja") {
            needs_lua = true;
        }
    }
    if needs_lua {
        return "lualatex".into();
    }
    "pdflatex".into()
}

fn cloud_of_with(path: &Path, clouds: &[crate::cloud::CloudFolder]) -> Option<String> {
    let p = crate::util::normalize_for_compare(path);
    for c in clouds {
        let cp = crate::util::normalize_for_compare(Path::new(&c.path));
        if p == cp || p.starts_with(&format!("{cp}/")) {
            return Some(c.provider.clone());
        }
    }
    None
}

fn mtime_ms(p: &Path) -> i64 {
    std::fs::metadata(p)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Latest modification time among the project's top-level text files (cheap).
fn project_mtime(root: &Path) -> i64 {
    let mut best = mtime_ms(root);
    for e in walkdir::WalkDir::new(root).max_depth(2).into_iter().flatten() {
        if e.file_type().is_file() && is_text_file(e.path()) {
            best = best.max(mtime_ms(e.path()));
        }
    }
    best
}

pub fn project_info_with_clouds(root: &Path, clouds: &[crate::cloud::CloudFolder]) -> ProjectInfo {
    let exists = root.is_dir();
    ProjectInfo {
        path: root.to_string_lossy().to_string(),
        meta: if exists { read_meta(root) } else { ProjectMeta::default() },
        modified: if exists { project_mtime(root) } else { 0 },
        is_git: root.join(".git").exists(),
        cloud: cloud_of_with(root, clouds),
        exists,
    }
}

pub fn project_info(root: &Path) -> ProjectInfo {
    let clouds = crate::cloud::detect_cloud_folders();
    project_info_with_clouds(root, &clouds)
}

/// All projects under the projects root plus recently opened projects elsewhere.
pub fn list_projects(projects_root: &Path, recent: &[PathBuf]) -> Vec<ProjectInfo> {
    let clouds = crate::cloud::detect_cloud_folders();
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(projects_root) {
        for e in rd.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            if !p.is_dir() || name.starts_with('.') {
                continue;
            }
            let is_project = meta_path(&p).is_file()
                || std::fs::read_dir(&p)
                    .map(|rd| rd.flatten().any(|f| f.path().extension().map(|x| x == "tex").unwrap_or(false)))
                    .unwrap_or(false);
            if is_project && seen.insert(crate::util::normalize_for_compare(&p)) {
                out.push(project_info_with_clouds(&p, &clouds));
            }
        }
    }
    for p in recent {
        if seen.insert(crate::util::normalize_for_compare(p)) {
            out.push(project_info_with_clouds(p, &clouds));
        }
    }
    out.sort_by_key(|b| std::cmp::Reverse(b.modified));
    out
}

const SKIP_DIRS: &[&str] = &[".git", ".velltex", "node_modules", "__pycache__", ".vscode", ".idea", "_minted", "svg-inkscape"];

pub fn file_tree(root: &Path) -> FileNode {
    fn walk(root: &Path, dir: &Path, depth: usize) -> Vec<FileNode> {
        let mut v = Vec::new();
        let Ok(rd) = std::fs::read_dir(dir) else { return v };
        for e in rd.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                if SKIP_DIRS.contains(&name.as_str()) || depth > 12 {
                    continue;
                }
                v.push(FileNode { path: rel_path(root, &p), name, is_dir: true, size: 0, children: walk(root, &p, depth + 1) });
            } else {
                if name.ends_with(".vt-tmp") || name == "desktop.ini" || name == ".DS_Store" || name == "Thumbs.db" {
                    continue;
                }
                let size = e.metadata().map(|m| m.len()).unwrap_or(0);
                v.push(FileNode { path: rel_path(root, &p), name, is_dir: false, size, children: vec![] });
            }
        }
        v.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        v
    }
    FileNode {
        path: String::new(),
        name: root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
        is_dir: true,
        size: 0,
        children: walk(root, root, 0),
    }
}

pub fn read_text(root: &Path, rel: &str) -> anyhow::Result<String> {
    let p = resolve_in(root, rel)?;
    let mut bytes = std::fs::read(&p)?;
    // Reuse the read buffer for UTF-8. Invalid UTF-8 still uses the original Latin-1 mapping.
    if bytes.starts_with(b"\xEF\xBB\xBF") {
        bytes.drain(..3);
    }
    Ok(match String::from_utf8(bytes) {
        Ok(s) => s,
        Err(e) => e.into_bytes().into_iter().map(char::from).collect(),
    })
}

/// Return a prefix in request order. Never combine more than 1 MiB with the
/// final file, which may itself be large. A failed read affects only its slot.
pub fn read_index_files(root: &Path, files: &[String]) -> anyhow::Result<Vec<Option<String>>> {
    anyhow::ensure!(files.len() <= 32, "too many files in an index batch");
    let mut out = Vec::with_capacity(files.len());
    let mut bytes = 0;
    for file in files {
        let text = read_text(root, file).ok();
        bytes += text.as_ref().map_or(0, String::len);
        out.push(text);
        if bytes >= 1024 * 1024 {
            break;
        }
    }
    Ok(out)
}

pub fn write_text(root: &Path, rel: &str, content: &str) -> anyhow::Result<()> {
    let p = resolve_in(root, rel)?;
    write_atomic(&p, content.as_bytes())
}

pub fn create_file(root: &Path, rel: &str, content: &str) -> anyhow::Result<()> {
    let p = resolve_in(root, rel)?;
    if p.exists() {
        anyhow::bail!("{rel} already exists");
    }
    write_atomic(&p, content.as_bytes())
}

pub fn create_folder(root: &Path, rel: &str) -> anyhow::Result<()> {
    let p = resolve_in(root, rel)?;
    std::fs::create_dir_all(p)?;
    Ok(())
}

pub fn rename_path(root: &Path, from: &str, to: &str) -> anyhow::Result<()> {
    let a = resolve_in(root, from)?;
    let b = resolve_in(root, to)?;
    if from.trim().is_empty() || to.trim().is_empty() || a == root || b == root {
        anyhow::bail!("refusing to rename the project root");
    }
    let same_path = crate::util::normalize_for_compare(&a) == crate::util::normalize_for_compare(&b)
        || same_inode(&a, &b);
    if b.exists() && !same_path {
        anyhow::bail!("{to} already exists");
    }
    if let Some(parent) = b.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::rename(a, b)?;
    Ok(())
}

#[cfg(unix)]
fn same_inode(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::symlink_metadata(a), std::fs::symlink_metadata(b)) {
        (Ok(ma), Ok(mb)) => ma.dev() == mb.dev() && ma.ino() == mb.ino(),
        _ => false,
    }
}

#[cfg(not(unix))]
fn same_inode(_a: &Path, _b: &Path) -> bool {
    false
}

/// Delete to the Recycle Bin (Windows) / Trash (macOS, Linux), so it is recoverable.
pub fn delete_path(root: &Path, rel: &str) -> anyhow::Result<()> {
    let p = resolve_in(root, rel)?;
    if rel.trim().is_empty() || p == root {
        anyhow::bail!("refusing to delete the project root");
    }
    trash::delete(&p).or_else(|_| if p.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) })?;
    Ok(())
}

/// Copy external files/folders (drag & drop / upload) into a project folder.
pub fn import_paths(root: &Path, target_dir: &str, sources: &[PathBuf]) -> anyhow::Result<Vec<String>> {
    let dst_dir = resolve_in(root, target_dir)?;
    std::fs::create_dir_all(&dst_dir)?;
    let mut added = Vec::new();
    for s in sources {
        let name = s.file_name().ok_or_else(|| anyhow::anyhow!("bad source path"))?;
        let dst = dst_dir.join(name);
        if !crate::util::is_within_dir(root, &dst, false) {
            anyhow::bail!("destination escapes the project: {}", dst.display());
        }
        if s.is_dir() {
            if crate::util::is_within_dir(s, &dst, true) {
                anyhow::bail!("cannot import folder `{}` into itself", s.display());
            }
            for e in walkdir::WalkDir::new(s).into_iter().flatten() {
                if e.file_type().is_symlink() {
                    continue;
                }
                let rel = e.path().strip_prefix(s)?;
                let d = dst.join(rel);
                if !crate::util::is_within_dir(root, &d, false) {
                    anyhow::bail!("destination escapes the project: {}", d.display());
                }
                if e.file_type().is_dir() {
                    std::fs::create_dir_all(&d)?;
                } else {
                    if let Some(p) = d.parent() {
                        std::fs::create_dir_all(p)?;
                    }
                    if crate::util::normalize_for_compare(e.path()) != crate::util::normalize_for_compare(&d) {
                        std::fs::copy(e.path(), &d)?;
                    }
                    added.push(rel_path(root, &d));
                }
            }
        } else {
            if crate::util::normalize_for_compare(s) != crate::util::normalize_for_compare(&dst) {
                std::fs::copy(s, &dst)?;
            }
            added.push(rel_path(root, &dst));
        }
    }
    Ok(added)
}

/// Write binary data (pasted images, uploads from the webview).
pub fn write_binary(root: &Path, rel: &str, data: &[u8]) -> anyhow::Result<()> {
    let p = resolve_in(root, rel)?;
    write_atomic(&p, data)
}

fn is_windows_reserved_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL"
            | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9"
            | "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9"
    )
}

/// A unique, filesystem-safe folder name inside `parent`.
pub fn unique_dir(parent: &Path, name: &str) -> PathBuf {
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                '-'
            } else {
                c
            }
        })
        .collect::<String>()
        .trim()
        .trim_end_matches('.')
        .to_string();
    let clean = if clean.is_empty() {
        "Untitled Project".to_string()
    } else if is_windows_reserved_name(&clean) {
        format!("project-{clean}")
    } else {
        clean
    };
    let mut p = parent.join(&clean);
    let mut i = 2;
    while p.exists() {
        p = parent.join(format!("{clean} ({i})"));
        i += 1;
    }
    p
}

/// Copy a directory tree (used for templates and "duplicate project").
pub fn copy_tree(src: &Path, dst: &Path, skip: &[&str]) -> anyhow::Result<()> {
    if crate::util::is_within_dir(src, dst, true) {
        anyhow::bail!("cannot copy a folder into itself");
    }
    for e in walkdir::WalkDir::new(src).into_iter().filter_entry(|e| {
        e.depth() == 0 || !skip.contains(&e.file_name().to_string_lossy().as_ref())
    }) {
        let e = e?;
        if e.file_type().is_symlink() {
            continue;
        }
        let rel = e.path().strip_prefix(src)?;
        let d = dst.join(rel);
        if e.file_type().is_dir() {
            std::fs::create_dir_all(&d)?;
        } else {
            if let Some(p) = d.parent() {
                std::fs::create_dir_all(p)?;
            }
            if crate::util::normalize_for_compare(e.path()) != crate::util::normalize_for_compare(&d) {
                std::fs::copy(e.path(), &d)?;
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Templates
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TemplateInfo {
    pub id: String,
    pub name: String,
    pub category: String,
    pub description: String,
    pub engine: String,
    pub main_file: String,
    pub bib_tool: Option<String>,
    pub tags: Vec<String>,
    #[serde(skip_deserializing)]
    pub path: String,
    #[serde(skip_deserializing)]
    pub user: bool,
}

impl Default for TemplateInfo {
    fn default() -> Self {
        TemplateInfo {
            id: String::new(),
            name: String::new(),
            category: "Other".into(),
            description: String::new(),
            engine: "pdflatex".into(),
            main_file: "main.tex".into(),
            bib_tool: None,
            tags: vec![],
            path: String::new(),
            user: false,
        }
    }
}

/// Built-in templates directory: next to the executable (installed) or in the source tree (dev).
pub fn builtin_templates_dir(resource_dir: Option<PathBuf>) -> Option<PathBuf> {
    let mut cands = Vec::new();
    if let Some(r) = resource_dir {
        cands.push(r.join("templates"));
    }
    if let Ok(exe) = std::env::current_exe() {
        let mut d = exe.parent().map(|p| p.to_path_buf());
        for _ in 0..5 {
            if let Some(x) = d.clone() {
                cands.push(x.join("templates"));
                d = x.parent().map(|p| p.to_path_buf());
            }
        }
    }
    if let Some(repo) = PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent() {
        cands.push(repo.join("templates"));
    }
    cands.into_iter().find(|p| p.is_dir() && std::fs::read_dir(p).map(|mut r| r.next().is_some()).unwrap_or(false))
}

pub fn user_templates_dir() -> PathBuf {
    crate::util::config_dir().join("templates")
}

pub fn list_templates(builtin: Option<&Path>) -> Vec<TemplateInfo> {
    let mut out = Vec::new();
    let mut scan = |dir: &Path, user: bool| {
        if let Ok(rd) = std::fs::read_dir(dir) {
            for e in rd.flatten() {
                let p = e.path();
                if !p.is_dir() {
                    continue;
                }
                let mut t: TemplateInfo = std::fs::read_to_string(p.join("template.json"))
                    .ok()
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or_else(|| {
                        let m = detect_meta(&p);
                        TemplateInfo {
                            id: e.file_name().to_string_lossy().to_string(),
                            name: e.file_name().to_string_lossy().to_string(),
                            category: "My templates".into(),
                            engine: m.engine,
                            main_file: m.main_file,
                            ..Default::default()
                        }
                    });
                if t.id.is_empty() {
                    t.id = e.file_name().to_string_lossy().to_string();
                }
                t.path = p.to_string_lossy().to_string();
                t.user = user;
                if user && t.category.is_empty() {
                    t.category = "My templates".into();
                }
                out.push(t);
            }
        }
    };
    if let Some(b) = builtin {
        scan(b, false);
    }
    scan(&user_templates_dir(), true);
    out
}

pub fn create_from_template(template_dir: &Path, projects_root: &Path, name: &str) -> anyhow::Result<PathBuf> {
    std::fs::create_dir_all(projects_root)?;
    let dst = unique_dir(projects_root, name);
    copy_tree(template_dir, &dst, &["template.json", ".git", ".velltex"])?;
    let tpl: Option<TemplateInfo> = std::fs::read_to_string(template_dir.join("template.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok());
    let mut meta = detect_meta(&dst);
    meta.name = dst.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    if let Some(t) = tpl {
        if !t.main_file.is_empty() && dst.join(&t.main_file).is_file() {
            meta.main_file = t.main_file;
        }
        if !t.engine.is_empty() {
            meta.engine = t.engine;
        }
        if let Some(bib) = t.bib_tool {
            if !bib.is_empty() {
                meta.bib_tool = bib;
            }
        }
        meta.template = Some(t.id).filter(|s| !s.is_empty());
    }
    meta.created = crate::util::now_ms();
    write_meta(&dst, &meta)?;
    Ok(dst)
}

/// Write a `template.json` for an imported user template folder if none is present.
pub fn write_imported_template_json(dir: &Path) -> anyhow::Result<()> {
    let tj = dir.join("template.json");
    if tj.is_file() {
        return Ok(());
    }
    let meta = detect_meta(dir);
    let name = dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let t = TemplateInfo {
        id: name.clone(),
        name,
        category: "My templates".into(),
        description: String::new(),
        engine: meta.engine,
        main_file: meta.main_file,
        bib_tool: Some(meta.bib_tool),
        tags: vec![],
        path: String::new(),
        user: true,
    };
    write_atomic(&tj, serde_json::to_string_pretty(&t)?.as_bytes())
}

/// Save a project as a user template. Avoids folder/template IDs already used by built-in templates
/// so a user template named e.g. "article" is never shadowed when creating a project from it.
pub fn save_as_template(
    project: &Path,
    name: &str,
    category: &str,
    description: &str,
    builtin: Option<&Path>,
) -> anyhow::Result<PathBuf> {
    let taken: std::collections::HashSet<String> = builtin
        .map(|b| list_templates(Some(b)).into_iter().filter(|t| !t.user).map(|t| t.id.to_lowercase()).collect())
        .unwrap_or_default();
    let user_dir = user_templates_dir();
    let mut dir = unique_dir(&user_dir, name);
    let base = dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    if taken.contains(&base.to_lowercase()) {
        let mut i = 2;
        loop {
            let cand_name = format!("{base} ({i})");
            let cand = user_dir.join(&cand_name);
            if !cand.exists() && !taken.contains(&cand_name.to_lowercase()) {
                dir = cand;
                break;
            }
            i += 1;
        }
    }
    copy_tree(project, &dir, &[".git", ".velltex"])?;
    let meta = read_meta(project);
    let t = TemplateInfo {
        id: dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
        name: name.into(),
        category: if category.is_empty() { "My templates".into() } else { category.into() },
        description: description.into(),
        engine: meta.engine,
        main_file: meta.main_file,
        bib_tool: Some(meta.bib_tool),
        tags: meta.tags,
        path: String::new(),
        user: true,
    };
    write_atomic(&dir.join("template.json"), serde_json::to_string_pretty(&t)?.as_bytes())?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_batches_keep_path_checks_encoding_order_and_individual_failures() {
        let dir = std::env::temp_dir().join(format!("vt-index-{}", std::process::id()));
        let root = dir.join("project");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(dir.join("outside.tex"), "outside").unwrap();
        std::fs::write(root.join("a.tex"), b"\xef\xbb\xbfA\r\n").unwrap();
        std::fs::write(root.join("b.bib"), b"\xe9").unwrap();
        let files = ["a.tex", "../outside.tex", "missing.tex", "b.bib"].map(String::from);
        assert_eq!(
            read_index_files(&root, &files).unwrap(),
            [Some("A\r\n".into()), None, None, Some("é".into())]
        );
        assert!(read_index_files(&root, &vec!["a.tex".into(); 33]).is_err());
        let big = "β".repeat(512 * 1024);
        std::fs::write(root.join("a.tex"), &big).unwrap();
        assert_eq!(read_index_files(&root, &files).unwrap(), [Some(big)]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn read_text_preserves_encodings_and_line_endings() {
        let dir = std::env::temp_dir().join(format!("vt-read-encoding-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (bytes, expected) in [
            (&b""[..], ""),
            ("a🦀\r\nβ\n".as_bytes(), "a🦀\r\nβ\n"),
            ("\u{feff}\u{feff}é".as_bytes(), "\u{feff}é"),
            (b"\xef\xbb\xbf", ""),
            (b"\xef\xbb\xbf\xff\r\n", "ÿ\r\n"),
            (b"\xc3\xa9\xa0\xe9", "Ã©\u{a0}é"),
        ] {
            std::fs::write(dir.join("test.tex"), bytes).unwrap();
            assert_eq!(read_text(&dir, "test.tex").unwrap(), expected);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn detect_engine_ignores_comments_and_reads_magic_comments() {
        let dir = std::env::temp_dir().join(format!("vt_test_eng_{}", crate::util::now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(detect_engine(&dir, "% \\usepackage{fontspec}\n\\documentclass{article}\n"), "pdflatex");
        assert_eq!(detect_engine(&dir, "% header\n% !TEX program = lualatex\n\\documentclass{article}\n"), "lualatex");
        assert_eq!(detect_engine(&dir, "% !TeX program = xelatex\n\\documentclass{article}\n"), "xelatex");
        assert_eq!(detect_engine(&dir, "% !TeX TS-program = xelatex\n\\documentclass{article}\n"), "xelatex");
        assert_eq!(detect_engine(&dir, "\\documentclass{article}\n\\usepackage{fontspec}\n"), "xelatex");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unique_dir_guards_reserved_names_and_control_chars() {
        let base = std::env::temp_dir().join(format!("vt_test_udir_{}", crate::util::now_ms()));
        std::fs::create_dir_all(&base).unwrap();
        let con = unique_dir(&base, "CON");
        assert_ne!(con.file_name().unwrap().to_string_lossy().to_ascii_uppercase(), "CON");
        let nul = unique_dir(&base, "NUL.txt");
        assert!(!nul.file_name().unwrap().to_string_lossy().to_ascii_uppercase().starts_with("NUL."));
        let ctrl = unique_dir(&base, "bad\x01\x1fname");
        assert!(!ctrl.file_name().unwrap().to_string_lossy().chars().any(|c| c.is_control()));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn rename_path_rejects_project_root() {
        let base = std::env::temp_dir().join(format!("vt_test_renroot_{}", crate::util::now_ms()));
        std::fs::create_dir_all(&base).unwrap();
        assert!(rename_path(&base, "", "other").is_err());
        assert!(rename_path(&base, ".", "other").is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn create_from_template_preserves_detected_engine_without_template_json() {
        let base = std::env::temp_dir().join(format!("vt_test_tpl_{}", crate::util::now_ms()));
        let tpl = base.join("tpl");
        let projs = base.join("projects");
        std::fs::create_dir_all(&tpl).unwrap();
        std::fs::write(
            tpl.join("thesis.tex"),
            "\\documentclass{ctexart}\n\\usepackage{fontspec}\n\\begin{document}Hi\\end{document}\n",
        )
        .unwrap();
        let created = create_from_template(&tpl, &projs, "MyThesis").unwrap();
        let meta = read_meta(&created);
        assert_eq!(meta.engine, "xelatex");
        assert_eq!(meta.main_file, "thesis.tex");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn copy_tree_rejects_self_descendant() {
        let dir = std::env::temp_dir().join(format!("vt_test_selfcopy_{}", crate::util::now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(copy_tree(&dir, &dir.join("nested"), &[]).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
