//! Tauri commands (the frontend's API). Every path argument coming from the webview is validated:
//! project-relative paths go through `util::resolve_in`, and only build outputs may be read by
//! absolute path.

use crate::state::AppState;
use crate::util::{resolve_in, CmdResult};
use crate::{ai, cloud, git, history, overleaf, project, search};
use crate::tex::{build, packages};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::{Emitter, State};
use tokio::sync::watch;

type St<'a> = State<'a, Arc<AppState>>;

fn root(p: &str) -> anyhow::Result<PathBuf> {
    let pb = PathBuf::from(p);
    if !pb.is_absolute() || !pb.is_dir() {
        anyhow::bail!("project folder not found: {p}");
    }
    Ok(pb)
}

// ------------------------------------------------------------------ settings & environment

#[tauri::command]
pub async fn get_settings(state: St<'_>) -> CmdResult<serde_json::Value> {
    Ok(state.settings.get())
}

#[tauri::command]
pub async fn patch_settings(state: St<'_>, patch: serde_json::Value) -> CmdResult<serde_json::Value> {
    let bin_changed = patch.pointer("/tex/binDir").is_some();
    let sandbox_changed = patch.get("sandbox").is_some();
    let v = state.settings.patch(patch)?;
    if sandbox_changed {
        state.invalidate_sandbox();
    }
    if bin_changed {
        state.invalidate_distro();
    }
    Ok(v)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvInfo {
    pub tex: Option<crate::tex::distro::TexDistro>,
    pub projects_root: String,
    pub git: bool,
    pub gh: bool,
    pub cloud: Vec<cloud::CloudFolder>,
    pub app_version: String,
    pub build_root: String,
    /// "windows" | "macos" | "linux" (`std::env::consts::OS`), for platform-specific wording.
    pub os: String,
}

#[tauri::command]
pub async fn env_info(state: St<'_>, refresh: Option<bool>) -> CmdResult<EnvInfo> {
    let s = state.inner().clone();
    let info = tokio::task::spawn_blocking(move || {
        let tex = if refresh.unwrap_or(false) { s.refresh_distro() } else { s.distro() };
        EnvInfo {
            tex,
            projects_root: s.settings.projects_root().to_string_lossy().to_string(),
            git: crate::util::which("git").is_some(),
            gh: crate::util::which("gh").is_some(),
            cloud: cloud::detect_cloud_folders(),
            app_version: env!("CARGO_PKG_VERSION").into(),
            build_root: crate::util::local_dir().join("builds").to_string_lossy().to_string(),
            os: std::env::consts::OS.into(),
        }
    })
    .await?;
    Ok(info)
}

// ------------------------------------------------------------------ projects

#[tauri::command]
pub async fn list_projects(state: St<'_>) -> CmdResult<Vec<project::ProjectInfo>> {
    let s = state.inner().clone();
    Ok(tokio::task::spawn_blocking(move || project::list_projects(&s.settings.projects_root(), &s.settings.recent_projects())).await?)
}

#[tauri::command]
pub async fn open_project(app: tauri::AppHandle, state: St<'_>, path: String) -> CmdResult<project::ProjectInfo> {
    let r = root(&path)?;
    let s = state.inner().clone();
    tokio::task::spawn_blocking(move || -> anyhow::Result<project::ProjectInfo> {
        s.settings.push_recent(&r)?;
        let mut meta = project::read_meta(&r);
        meta.last_opened = crate::util::now_ms();
        if !project::meta_path(&r).exists() {
            let detected = project::detect_meta(&r);
            meta.main_file = detected.main_file;
            meta.engine = detected.engine;
        }
        let _ = project::write_meta(&r, &meta);
        let _ = s.watcher.lock().watch(app, &r);
        Ok(project::project_info(&r))
    })
    .await??
    .pipe(Ok)
}

trait PipeExt: Sized {
    fn pipe<T>(self, f: impl FnOnce(Self) -> T) -> T {
        f(self)
    }
}
impl<T> PipeExt for T {}

#[tauri::command]
pub async fn close_project(state: St<'_>, path: String) -> CmdResult<()> {
    let s = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        s.watcher.lock().unwatch();
        if let Ok(r) = root(&path) {
            let key = crate::util::path_key(&r);
            s.history_baselined.lock().remove(&key);
            s.lock_touched.lock().remove(&key);
            cloud::release_lock(&r);
        }
    })
    .await?;
    Ok(())
}

#[tauri::command]
pub async fn update_project_meta(path: String, meta: project::ProjectMeta) -> CmdResult<project::ProjectInfo> {
    let r = root(&path)?;
    Ok(tokio::task::spawn_blocking(move || -> anyhow::Result<project::ProjectInfo> {
        project::write_meta(&r, &meta)?;
        Ok(project::project_info(&r))
    })
    .await??)
}

#[tauri::command]
pub async fn create_project(state: St<'_>, name: String, template_id: Option<String>, location: Option<String>) -> CmdResult<project::ProjectInfo> {
    let s = state.inner().clone();
    Ok(tokio::task::spawn_blocking(move || -> anyhow::Result<project::ProjectInfo> {
        let parent = match location {
            Some(loc) => {
                let p = PathBuf::from(loc);
                if !p.is_absolute() || p.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
                    anyhow::bail!("project location must be an absolute path without `..`");
                }
                p
            }
            None => s.settings.projects_root(),
        };
        let templates = project::list_templates(builtin_dir(&s).as_deref());
        let explicit_tid = template_id.filter(|t| !t.trim().is_empty());
        let tid = explicit_tid.as_deref().unwrap_or("blank");
        let template = templates.iter().find(|t| t.id == tid);
        // A template the user added may come from anywhere.
        let own_content = template.is_none_or(|t| !t.user);
        let dst = if let Some(t) = template {
            project::create_from_template(Path::new(&t.path), &parent, &name)?
        } else if explicit_tid.is_some() && tid != "blank" {
            anyhow::bail!("unknown template `{tid}`");
        } else {
            // Minimal fallback when built-in templates are missing.
            std::fs::create_dir_all(&parent)?;
            let dst = project::unique_dir(&parent, &name);
            std::fs::create_dir_all(&dst)?;
            std::fs::write(
                dst.join("main.tex"),
                "\\documentclass{article}\n\\usepackage[utf8]{inputenc}\n\\usepackage{amsmath,graphicx}\n\n\\title{Untitled}\n\\author{}\n\\date{\\today}\n\n\\begin{document}\n\\maketitle\n\n\\section{Introduction}\n\n\\end{document}\n",
            )?;
            let mut m = project::detect_meta(&dst);
            m.created = crate::util::now_ms();
            project::write_meta(&dst, &m)?;
            dst
        };
        if own_content {
            s.trust.set_created(&dst)?;
        } else {
            s.trust.forget(&dst)?;
        }
        s.settings.push_recent(&dst)?;
        Ok(project::project_info(&dst))
    })
    .await??)
}

fn builtin_dir(state: &AppState) -> Option<PathBuf> {
    project::builtin_templates_dir(state.resource_dir.read().clone())
}

#[tauri::command]
pub async fn list_templates(state: St<'_>) -> CmdResult<Vec<project::TemplateInfo>> {
    let s = state.inner().clone();
    Ok(tokio::task::spawn_blocking(move || project::list_templates(builtin_dir(&s).as_deref())).await?)
}

#[tauri::command]
pub async fn save_as_template(state: St<'_>, path: String, name: String, category: String, description: String) -> CmdResult<String> {
    let r = root(&path)?;
    let s = state.inner().clone();
    Ok(tokio::task::spawn_blocking(move || -> anyhow::Result<String> {
        Ok(project::save_as_template(&r, &name, &category, &description, builtin_dir(&s).as_deref())?
            .to_string_lossy()
            .to_string())
    })
    .await??)
}

#[tauri::command]
pub async fn import_template_zip(zip: String) -> CmdResult<String> {
    Ok(tokio::task::spawn_blocking(move || -> anyhow::Result<String> {
        let dir = overleaf::import_zip(Path::new(&zip), &project::user_templates_dir(), None)?;
        let _ = project::write_imported_template_json(&dir);
        Ok(dir.to_string_lossy().to_string())
    })
    .await??)
}

#[tauri::command]
pub async fn import_zip(state: St<'_>, zip: String) -> CmdResult<project::ProjectInfo> {
    let s = state.inner().clone();
    Ok(tokio::task::spawn_blocking(move || -> anyhow::Result<project::ProjectInfo> {
        let dst = overleaf::import_zip(Path::new(&zip), &s.settings.projects_root(), None)?;
        // Nothing decided about an earlier project of this name applies to this one.
        s.trust.forget(&dst)?;
        s.settings.push_recent(&dst)?;
        Ok(project::project_info(&dst))
    })
    .await??)
}

#[tauri::command]
pub async fn import_folder(state: St<'_>, folder: String) -> CmdResult<project::ProjectInfo> {
    let r = root(&folder)?;
    let s = state.inner().clone();
    Ok(tokio::task::spawn_blocking(move || -> anyhow::Result<project::ProjectInfo> {
        if !project::meta_path(&r).exists() {
            let mut m = project::detect_meta(&r);
            m.created = crate::util::now_ms();
            project::write_meta(&r, &m)?;
        } else if !s.settings.recent_projects().iter().any(|p| crate::util::path_key(p) == crate::util::path_key(&r)) {
            // Settings that came with a folder must not switch on shell-escape by themselves.
            let mut m = project::read_meta(&r);
            if m.shell_escape {
                m.shell_escape = false;
                project::write_meta(&r, &m)?;
            }
        }
        s.settings.push_recent(&r)?;
        Ok(project::project_info(&r))
    })
    .await??)
}

#[tauri::command]
pub async fn export_zip(state: St<'_>, path: String, dest: String, include_pdf: Option<String>, overwrite: Option<bool>) -> CmdResult<usize> {
    let r = root(&path)?;
    let pdf = include_pdf.map(PathBuf::from).filter(|p| is_build_output(p));
    let _ = &state;
    Ok(tokio::task::spawn_blocking(move || -> anyhow::Result<usize> {
        prepare_dest(Path::new(&dest), overwrite)?;
        overleaf::export_zip(&r, Path::new(&dest), pdf.as_deref())
    })
    .await??)
}

#[tauri::command]
pub async fn compat_check(path: String) -> CmdResult<overleaf::CompatReport> {
    let r = root(&path)?;
    Ok(tokio::task::spawn_blocking(move || overleaf::check_compat(&r)).await?)
}

#[tauri::command]
pub async fn duplicate_project(state: St<'_>, path: String, name: String) -> CmdResult<project::ProjectInfo> {
    let r = root(&path)?;
    let s = state.inner().clone();
    Ok(tokio::task::spawn_blocking(move || -> anyhow::Result<project::ProjectInfo> {
        let parent = r.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| s.settings.projects_root());
        let dst = project::unique_dir(&parent, &name);
        project::copy_tree(&r, &dst, &[".git"])?;
        let mut m = project::read_meta(&dst);
        m.name = dst.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        m.created = crate::util::now_ms();
        project::write_meta(&dst, &m)?;
        s.trust.copy(&r, &dst)?;
        s.settings.push_recent(&dst)?;
        Ok(project::project_info(&dst))
    })
    .await??)
}

fn require_writable(state: &AppState, root: &Path) -> anyhow::Result<()> {
    if state.collab.is_read_only(root) {
        anyhow::bail!("You have read-only access to this shared project.");
    }
    Ok(())
}

#[tauri::command]
pub async fn rename_project(state: St<'_>, path: String, name: String) -> CmdResult<project::ProjectInfo> {
    let r = root(&path)?;
    let s = state.inner().clone();
    let key = crate::util::path_key(&r);
    if let Some((_, tx)) = s.compiles.lock().remove(&key) {
        let _ = tx.send(true);
    }
    let lock = s.compile_lock(&r);
    let _guard = lock.lock().await;
    // Stop any running collab session so its watcher releases directory handles (Windows).
    let _ = s.collab.stop(&r, false).await;
    let r_orig = r.clone();
    let s_move = s.clone();
    let (info, dst) = tokio::task::spawn_blocking(move || -> anyhow::Result<(project::ProjectInfo, PathBuf)> {
        let parent = r.parent().ok_or_else(|| anyhow::anyhow!("no parent"))?;
        let dst = project::unique_dir(parent, &name);
        {
            let mut w = s_move.watcher.lock();
            if w.is_watching(&r) {
                w.unwatch();
                cloud::release_lock(&r);
            }
        }
        std::fs::rename(&r, &dst)?;
        let mut m = project::read_meta(&dst);
        m.name = dst.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        project::write_meta(&dst, &m)?;
        s_move.trust.relocate(&r, &dst)?;
        s_move.settings.remove_recent(&r)?;
        s_move.settings.push_recent(&dst)?;
        Ok((project::project_info(&dst), dst))
    })
    .await??;
    if let Err(e) = s.collab.relocate(&r_orig, &dst).await {
        eprintln!("collab: could not relocate session after rename: {e:#}");
    }
    Ok(info)
}

#[tauri::command]
pub async fn trash_project(state: St<'_>, path: String) -> CmdResult<()> {
    let r = root(&path)?;
    let s = state.inner().clone();
    let key = crate::util::path_key(&r);
    if let Some((_, tx)) = s.compiles.lock().remove(&key) {
        let _ = tx.send(true);
    }
    let lock = s.compile_lock(&r);
    let _guard = lock.lock().await;
    // Stop and forget any collab session so its watcher releases handles and a future project at
    // the same path never inherits this session's identity or uploads private files to old peers.
    let _ = s.collab.stop(&r, true).await;
    tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        {
            let mut w = s.watcher.lock();
            if w.is_watching(&r) {
                w.unwatch();
                cloud::release_lock(&r);
            }
        }
        trash::delete(&r)?;
        s.trust.forget(&r)?;
        s.settings.remove_recent(&r)?;
        Ok(())
    })
    .await??;
    Ok(())
}

#[tauri::command]
pub async fn forget_project(state: St<'_>, path: String) -> CmdResult<()> {
    state.settings.remove_recent(Path::new(&path))?;
    Ok(())
}

// ------------------------------------------------------------------ files

#[tauri::command]
pub async fn file_tree(path: String) -> CmdResult<project::FileNode> {
    let r = root(&path)?;
    Ok(tokio::task::spawn_blocking(move || project::file_tree(&r)).await?)
}

/// Must be called while holding `state.history_lock(project_root)`.
fn ensure_baseline_locked(state: &AppState, project_root: &Path, rel: &str, read_old: impl FnOnce() -> Option<String>, new_content: &str) {
    let key = crate::util::path_key(project_root);
    let loaded = state.history_baselined.lock().contains_key(&key);
    if !loaded {
        let existing: std::collections::HashSet<String> =
            history::read_index(project_root).into_iter().map(|e| e.file).collect();
        state.history_baselined.lock().insert(key.clone(), existing);
    }
    let already = state.history_baselined.lock().get(&key).map(|s| s.contains(rel)).unwrap_or(false);
    if !already {
        if let Some(old) = read_old() {
            if old != new_content {
                let _ = history::add_baseline(project_root, rel, &old);
            }
        }
        if let Some(set) = state.history_baselined.lock().get_mut(&key) {
            set.insert(rel.to_string());
        }
    }
}

/// Amortize WebView round-trips during a project index rebuild. Each file goes
/// through the same resolver and decoder as read_text.
#[tauri::command]
pub async fn read_index_files(path: String, files: Vec<String>) -> CmdResult<Vec<Option<String>>> {
    let r = root(&path)?;
    Ok(tokio::task::spawn_blocking(move || project::read_index_files(&r, &files)).await??)
}

#[tauri::command]
pub async fn read_text(path: String, file: String) -> CmdResult<String> {
    let r = root(&path)?;
    Ok(tokio::task::spawn_blocking(move || project::read_text(&r, &file)).await??)
}

#[tauri::command]
pub async fn write_text(state: St<'_>, path: String, file: String, content: String) -> CmdResult<()> {
    let r = root(&path)?;
    require_writable(&state, &r)?;
    let s = state.inner().clone();
    tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        let abs = resolve_in(&r, &file)?;
        let hist_lock = s.history_lock(&r);
        {
            let _h = hist_lock.lock();
            // Before VellTeX first overwrites a file, keep its original content as a protected version.
            ensure_baseline_locked(
                &s,
                &r,
                &file,
                || if abs.is_file() { project::read_text(&r, &file).ok() } else { None },
                &content,
            );
            s.watcher.lock().note_own_write(&abs);
            project::write_text(&r, &file, &content)?;
            if file.to_ascii_lowercase().ends_with(".bib") {
                s.bib_words.invalidate(&r);
            }
            // Local history: coalesce edits made within 2 minutes into one version.
            let _ = history::snapshot(&r, &file, &content, 120_000);
        }
        // Throttle cloud lockfile writes to at most once every 45 s per project.
        let key = crate::util::path_key(&r);
        let should_touch = {
            let mut m = s.lock_touched.lock();
            let now = std::time::Instant::now();
            match m.get(&key) {
                Some(t) if now.saturating_duration_since(*t) < std::time::Duration::from_secs(45) => false,
                _ => {
                    m.insert(key, now);
                    true
                }
            }
        };
        if should_touch {
            let _ = cloud::touch_lock(&r);
        }
        Ok(())
    })
    .await??;
    Ok(())
}

#[tauri::command]
pub async fn read_binary(path: String, file: String) -> CmdResult<tauri::ipc::Response> {
    let r = root(&path)?;
    let bytes = tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<u8>> {
        let p = resolve_in(&r, &file)?;
        Ok(std::fs::read(p)?)
    })
    .await??;
    Ok(tauri::ipc::Response::new(bytes))
}

#[tauri::command]
pub async fn write_binary(state: St<'_>, path: String, file: String, data: Vec<u8>) -> CmdResult<()> {
    let r = root(&path)?;
    require_writable(&state, &r)?;
    let s = state.inner().clone();
    tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        let abs = resolve_in(&r, &file)?;
        s.watcher.lock().note_own_write(&abs);
        project::write_binary(&r, &file, &data)?;
        Ok(())
    })
    .await??;
    Ok(())
}

#[tauri::command]
pub async fn create_file(state: St<'_>, path: String, file: String, content: Option<String>) -> CmdResult<()> {
    let r = root(&path)?;
    require_writable(&state, &r)?;
    tokio::task::spawn_blocking(move || project::create_file(&r, &file, content.as_deref().unwrap_or(""))).await??;
    Ok(())
}

#[tauri::command]
pub async fn create_folder(state: St<'_>, path: String, folder: String) -> CmdResult<()> {
    let r = root(&path)?;
    require_writable(&state, &r)?;
    tokio::task::spawn_blocking(move || project::create_folder(&r, &folder)).await??;
    Ok(())
}

#[tauri::command]
pub async fn rename_path(state: St<'_>, path: String, from: String, to: String) -> CmdResult<()> {
    let r = root(&path)?;
    require_writable(&state, &r)?;
    tokio::task::spawn_blocking(move || project::rename_path(&r, &from, &to)).await??;
    Ok(())
}

#[tauri::command]
pub async fn delete_path(state: St<'_>, path: String, file: String) -> CmdResult<()> {
    let r = root(&path)?;
    require_writable(&state, &r)?;
    tokio::task::spawn_blocking(move || project::delete_path(&r, &file)).await??;
    Ok(())
}

#[tauri::command]
pub async fn import_paths(state: St<'_>, path: String, target_dir: String, sources: Vec<String>) -> CmdResult<Vec<String>> {
    let r = root(&path)?;
    require_writable(&state, &r)?;
    let src: Vec<PathBuf> = sources.into_iter().map(PathBuf::from).collect();
    Ok(tokio::task::spawn_blocking(move || project::import_paths(&r, &target_dir, &src)).await??)
}

/// Shows a folder (a project, the build folder) in Explorer, Finder or the file manager. The window
/// can open folders only this way: it has no permission for the opener plugin's `open_path`, which
/// would open (and so run) any file.
#[tauri::command]
pub async fn open_folder(path: String, within: Option<String>) -> CmdResult<()> {
    // On a fresh install before the first compile, the build cache folder does not exist yet.
    if within.is_none()
        && crate::util::normalize_for_compare(Path::new(&path))
            == crate::util::normalize_for_compare(&crate::util::local_dir().join("builds"))
    {
        let _ = std::fs::create_dir_all(&path);
    }
    let dir = crate::util::folder_to_open(&path)?;
    if let Some(w) = within {
        let r = root(&w)?;
        if !crate::util::is_within_dir(&r, &dir, true) {
            return Err(anyhow::anyhow!("folder escapes the project: {path}").into());
        }
    }
    tokio::task::spawn_blocking(move || tauri_plugin_opener::open_path(&dir, None::<&str>)).await??;
    Ok(())
}

// ------------------------------------------------------------------ compile

fn is_build_output(p: &Path) -> bool {
    crate::util::is_within_dir(&crate::util::local_dir().join("builds"), p, false)
}

#[tauri::command]
pub async fn compile(app: tauri::AppHandle, state: St<'_>, path: String, options: build::CompileOptions) -> CmdResult<build::CompileResult> {
    let r = root(&path)?;
    let s = state.inner().clone();
    let mut options = options;
    // A shared project's sources also come from collaborators: never let them run programs here.
    if s.collab.is_shared(&r) {
        options.shell_escape = false;
        if let Some(session) = s.collab.running(&r) {
            session.flush();
        }
    }
    let key = crate::util::path_key(&r);

    // Register before any await so slow TeX discovery cannot cancel a newer request.
    let seq = s.compile_seq.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let (tx, rx) = watch::channel(false);
    if let Some((_, old)) = s.compiles.lock().insert(key.clone(), (seq, tx)) {
        let _ = old.send(true);
    }
    let lock = s.compile_lock(&r);
    let _guard = lock.lock().await;
    if *rx.borrow() {
        return Ok(cancelled_result(&options));
    }
    let app2 = app.clone();
    let proj = path.clone();
    let progress = move |p: build::Progress| {
        let _ = app2.emit("compile-progress", serde_json::json!({ "project": proj, "stage": p.stage, "pass": p.pass }));
    };
    let mut fmt_job = None;
    let result = async {
        let decision = s.sandbox_decision(&r);
        let distro = tokio::task::spawn_blocking({
            let s = s.clone();
            // Without a working sandbox a project that needs it is not compiled at all.
            move || if decision.sandbox { s.sandbox_distro().map(Some) } else { Ok(s.distro()) }
        })
        .await??;
        if *rx.borrow() {
            return Ok(cancelled_result(&options));
        }
        let distro = distro.ok_or_else(|| anyhow::anyhow!("No TeX distribution found. Open Settings → TeX distribution to install or locate one."))?;
        let mut res = build::compile(&distro, &r, &options, rx, &progress, &mut fmt_job).await;
        match &mut res {
            Ok(done) => done.sandbox = decision.sandbox,
            // Docker may have been stopped, or its image removed: look again next time.
            Err(e) if e.is::<crate::tex::sandbox::SandboxError>() => s.invalidate_sandbox(),
            Err(_) => {}
        }
        res
    }.await;
    {
        let mut m = s.compiles.lock();
        if m.get(&key).map(|(q, _)| *q == seq).unwrap_or(false) {
            m.remove(&key);
        }
    }
    let clean_before = s.clean_seq(&r);
    drop(_guard);
    if let Some(job) = fmt_job {
        let bkey = key.clone();
        let mut building = s.fmt_building.lock();
        if building.insert(bkey.clone()) {
            drop(building);
            let s2 = s.clone();
            let app3 = app.clone();
            let r_fmt = r.clone();
            let proj_fmt = path.clone();
            tauri::async_runtime::spawn(async move {
                let fmt_lock = s2.compile_lock(&r_fmt);
                let _fmt_guard = fmt_lock.lock().await;
                let res = if s2.compiles.lock().contains_key(&bkey) || s2.clean_seq(&r_fmt) != clean_before || !job.bd.is_dir() {
                    Err(anyhow::anyhow!("skipped: new compile or clean queued"))
                } else {
                    build::build_preamble_format(job).await
                };
                drop(_fmt_guard);
                s2.fmt_building.lock().remove(&bkey);
                let _ = app3.emit(
                    "preamble-cache",
                    serde_json::json!({ "project": proj_fmt, "ok": res.is_ok(), "ms": res.as_ref().ok(), "error": res.err().map(|e| e.to_string()) }),
                );
            });
        }
    }
    Ok(result?)
}

fn cancelled_result(o: &build::CompileOptions) -> build::CompileResult {
    build::CompileResult {
        status: "cancelled".into(),
        pdf: None,
        synctex: None,
        duration_ms: 0,
        passes: vec![],
        entries: vec![],
        errors: 0,
        warnings: 0,
        typesetting: 0,
        raw_log: String::new(),
        bib_log: None,
        build_dir: String::new(),
        output_files: vec![],
        preamble_cache: "off".into(),
        engine: o.engine.clone(),
        main_file: o.main_file.clone(),
        tex_cwd: String::new(),
        console_tail: String::new(),
        page_count_hint: None,
        sandbox: false,
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSandbox {
    /// "off" | "untrusted" | "always"
    pub mode: &'static str,
    /// The user's decision for this project, if any.
    pub choice: Option<crate::trust::Choice>,
    pub decision: crate::trust::Decision,
}

fn project_sandbox(s: &AppState, r: &Path) -> ProjectSandbox {
    ProjectSandbox { mode: s.sandbox_mode().as_str(), choice: s.trust.get(r).choice, decision: s.sandbox_decision(r) }
}

/// Where a project compiles, and why.
#[tauri::command]
pub async fn sandbox_project(state: St<'_>, path: String) -> CmdResult<ProjectSandbox> {
    Ok(project_sandbox(&state, &root(&path)?))
}

/// Decide where a project compiles; `choice` None follows the app setting. Only the user may do this:
/// the agent interface deliberately has no tool for it.
#[tauri::command]
pub async fn sandbox_set_project(state: St<'_>, path: String, choice: Option<crate::trust::Choice>) -> CmdResult<ProjectSandbox> {
    let r = root(&path)?;
    state.trust.set_choice(&r, choice)?;
    Ok(project_sandbox(&state, &r))
}

#[tauri::command]
pub async fn cancel_compile(state: St<'_>, path: String) -> CmdResult<bool> {
    let key = crate::util::path_key(Path::new(&path));
    if let Some((_, tx)) = state.compiles.lock().remove(&key) {
        let _ = tx.send(true);
        return Ok(true);
    }
    Ok(false)
}

#[tauri::command]
pub async fn clean_build(state: St<'_>, path: String) -> CmdResult<()> {
    let r = root(&path)?;
    let key = crate::util::path_key(&r);
    if let Some((_, tx)) = state.compiles.lock().remove(&key) {
        let _ = tx.send(true);
    }
    let lock = state.compile_lock(&r);
    let _guard = lock.lock().await;
    state.bump_clean_seq(&r);
    let bd = build::build_dir_for(&r);
    let bd_norm = crate::util::normalize_for_compare(&bd);
    state.synctex_cache.lock().retain(|k, _| {
        let syn = k.split('|').next().unwrap_or("");
        !crate::util::normalize_for_compare(Path::new(syn)).starts_with(&bd_norm)
    });
    tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        if bd.exists() {
            std::fs::remove_dir_all(bd)?;
        }
        Ok(())
    })
    .await??;
    Ok(())
}

#[tauri::command]
pub async fn read_pdf(file: String) -> CmdResult<tauri::ipc::Response> {
    let p = PathBuf::from(&file);
    if !is_build_output(&p) {
        return Err(anyhow::anyhow!("access denied").into());
    }
    let bytes = tokio::task::spawn_blocking(move || std::fs::read(p)).await??;
    Ok(tauri::ipc::Response::new(bytes))
}

#[tauri::command]
pub async fn read_build_file(path: String, name: String) -> CmdResult<tauri::ipc::Response> {
    let r = root(&path)?;
    let bytes = tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<u8>> {
        let bd = build::build_dir_for(&r);
        let p = resolve_in(&bd, &name)?;
        Ok(std::fs::read(p)?)
    })
    .await??;
    Ok(tauri::ipc::Response::new(bytes))
}

/// Get an export's destination ready: refuse to replace an existing file when `overwrite` is
/// `Some(false)` (agents; the save dialog has already asked the user), and create the folder it goes
/// into (the save dialog only offers existing folders, agents may name new ones).
fn prepare_dest(dest: &Path, overwrite: Option<bool>) -> anyhow::Result<()> {
    if overwrite == Some(false) && dest.exists() {
        anyhow::bail!("{} already exists", dest.display());
    }
    if let Some(dir) = dest.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    Ok(())
}

/// Where a compiled PDF can be saved (e.g. "Download PDF").
#[tauri::command]
pub async fn copy_file_out(src: String, dest: String, overwrite: Option<bool>) -> CmdResult<()> {
    let p = PathBuf::from(&src);
    if !is_build_output(&p) {
        return Err(anyhow::anyhow!("access denied").into());
    }
    tokio::task::spawn_blocking(move || -> anyhow::Result<u64> {
        prepare_dest(Path::new(&dest), overwrite)?;
        Ok(std::fs::copy(p, &dest)?)
    })
    .await??;
    Ok(())
}

// ------------------------------------------------------------------ SyncTeX

fn synctex_for(state: &AppState, synctex: &str, base: &Path) -> anyhow::Result<Arc<vt_texlog::SyncTex>> {
    let p = PathBuf::from(synctex);
    if !is_build_output(&p) {
        anyhow::bail!("access denied");
    }
    let mtime = std::fs::metadata(&p)?.modified()?;
    let key = format!("{}|{}", synctex, base.display());
    if let Some((t, s)) = state.synctex_cache.lock().get(&key) {
        if *t == mtime {
            return Ok(s.clone());
        }
    }
    let s = Arc::new(vt_texlog::SyncTex::load(&p, base)?);
    let mut c = state.synctex_cache.lock();
    if c.len() > 8 {
        c.clear();
    }
    c.insert(key, (mtime, s.clone()));
    Ok(s)
}

#[tauri::command]
pub async fn synctex_forward(state: St<'_>, path: String, synctex: String, tex_cwd: String, file: String, line: u32) -> CmdResult<Vec<vt_texlog::PdfRect>> {
    let r = root(&path)?;
    let s = state.inner().clone();
    let abs = resolve_in(&r, &file)?;
    Ok(tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<vt_texlog::PdfRect>> {
        let st = synctex_for(&s, &synctex, Path::new(&tex_cwd))?;
        Ok(st.forward(&abs, line))
    })
    .await??)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InverseResult {
    pub file: String,
    pub line: u32,
    pub column: Option<u32>,
    pub in_project: bool,
}

#[tauri::command]
pub async fn synctex_inverse(state: St<'_>, path: String, synctex: String, tex_cwd: String, page: u32, x: f64, y: f64) -> CmdResult<Option<InverseResult>> {
    let r = root(&path)?;
    let s = state.inner().clone();
    Ok(tokio::task::spawn_blocking(move || -> anyhow::Result<Option<InverseResult>> {
        let st = synctex_for(&s, &synctex, Path::new(&tex_cwd))?;
        Ok(st.inverse(page, x, y).map(|loc| {
            let rel = crate::util::project_relative(&r, &loc.file);
            let in_project = rel.is_some();
            let file = rel.unwrap_or_else(|| loc.file.to_string_lossy().to_string());
            InverseResult { file, line: loc.line, column: loc.column, in_project }
        }))
    })
    .await??)
}

// ------------------------------------------------------------------ lint, word count, search

/// Lints a LaTeX file. With `project` (the project folder), the names and title words of the
/// project's bibliography count as correctly spelled.
#[tauri::command]
pub async fn lint(state: St<'_>, text: String, options: vt_lint::LintOptions, project: Option<String>) -> CmdResult<Vec<vt_lint::LintDiagnostic>> {
    let s = state.inner().clone();
    Ok(tokio::task::spawn_blocking(move || {
        let root = project.filter(|p| !p.is_empty()).map(std::path::PathBuf::from).filter(|p| p.is_dir());
        match root {
            Some(root) => {
                let words = s.bib_words.words(&root);
                s.linter().lint_with_words(&text, &options, &words)
            }
            None => s.linter().lint(&text, &options),
        }
    })
    .await?)
}

#[tauri::command]
pub async fn warm_linter(state: St<'_>) -> CmdResult<()> {
    let s = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        let _ = s.linter();
    })
    .await?;
    Ok(())
}

#[tauri::command]
pub async fn word_count(path: String, main_file: String) -> CmdResult<vt_texlog::WordCount> {
    let r = root(&path)?;
    let main = resolve_in(&r, &main_file)?;
    Ok(tokio::task::spawn_blocking(move || vt_texlog::count_project(&r, &main)).await??)
}

#[tauri::command]
pub async fn search_project(path: String, query: String, regex: bool, case_sensitive: bool, whole_word: bool) -> CmdResult<Vec<search::SearchHit>> {
    let r = root(&path)?;
    Ok(tokio::task::spawn_blocking(move || search::search(&r, &query, regex, case_sensitive, whole_word, 2000)).await??)
}

#[tauri::command]
pub async fn replace_project(
    state: St<'_>,
    path: String,
    query: String,
    replacement: String,
    regex: bool,
    case_sensitive: bool,
    whole_word: bool,
) -> CmdResult<usize> {
    let r = root(&path)?;
    require_writable(&state, &r)?;
    let s = state.inner().clone();
    Ok(tokio::task::spawn_blocking(move || {
        let hist_lock = s.history_lock(&r);
        let _h = hist_lock.lock();
        search::replace_all_with_hooks(
            &r,
            &query,
            &replacement,
            regex,
            case_sensitive,
            whole_word,
            |abs, rel, old_text, new_text| {
                ensure_baseline_locked(&s, &r, rel, || Some(old_text.to_string()), new_text);
                s.watcher.lock().note_own_write(abs);
            },
            |_abs, rel, new_text| {
                let _ = history::snapshot(&r, rel, new_text, 120_000);
            },
        )
    })
    .await??)
}

// ------------------------------------------------------------------ history

#[tauri::command]
pub async fn history_list(state: St<'_>, path: String, file: Option<String>) -> CmdResult<Vec<history::HistoryEntry>> {
    let r = root(&path)?;
    let s = state.inner().clone();
    Ok(tokio::task::spawn_blocking(move || {
        let hist_lock = s.history_lock(&r);
        let _h = hist_lock.lock();
        let mut v = history::read_index(&r);
        if let Some(f) = file {
            v.retain(|e| e.file == f);
        }
        v.sort_by_key(|e| std::cmp::Reverse(e.ts));
        v.truncate(2000);
        v
    })
    .await?)
}

#[tauri::command]
pub async fn history_get(path: String, hash: String) -> CmdResult<String> {
    let r = root(&path)?;
    Ok(tokio::task::spawn_blocking(move || history::load(&r, &hash)).await??)
}

#[tauri::command]
pub async fn history_diff(path: String, old_hash: Option<String>, new_hash: Option<String>, file: String) -> CmdResult<Vec<history::DiffLine>> {
    let r = root(&path)?;
    Ok(tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<history::DiffLine>> {
        let old = match old_hash {
            Some(h) => history::load(&r, &h)?,
            None => String::new(),
        };
        let new = match new_hash {
            Some(h) => history::load(&r, &h)?,
            None => project::read_text(&r, &file).unwrap_or_default(),
        };
        Ok(history::diff(&old, &new))
    })
    .await??)
}

#[tauri::command]
pub async fn history_label(state: St<'_>, path: String, label: String) -> CmdResult<usize> {
    let r = root(&path)?;
    let s = state.inner().clone();
    Ok(tokio::task::spawn_blocking(move || {
        let hist_lock = s.history_lock(&r);
        let _h = hist_lock.lock();
        history::add_label(&r, &label)
    })
    .await??)
}

// ------------------------------------------------------------------ Word (.docx)

fn docx_choice(s: &AppState) -> (crate::docx::Converter, Option<PathBuf>) {
    let choice = crate::docx::Converter::parse(&s.settings.str_at("/docx/converter").unwrap_or_default());
    let pandoc = crate::docx::find_pandoc(&s.settings.str_at("/docx/pandocPath").unwrap_or_default());
    (choice, pandoc)
}

fn docx_source(docx: &str) -> anyhow::Result<PathBuf> {
    let p = PathBuf::from(docx);
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if !p.is_file() || !(ext == "docx" || ext == "docm") {
        anyhow::bail!("Choose a Word document (.docx). Older .doc files must be saved as .docx in Word first.");
    }
    Ok(p)
}

#[tauri::command]
pub async fn docx_tools(state: St<'_>) -> CmdResult<crate::docx::ToolsInfo> {
    let s = state.inner().clone();
    Ok(tokio::task::spawn_blocking(move || crate::docx::tools_info(&s.settings.str_at("/docx/pandocPath").unwrap_or_default())).await?)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DocxImportResult {
    pub project: project::ProjectInfo,
    pub report: crate::docx::ConvertReport,
}

/// Create a new project from a Word document.
#[tauri::command]
pub async fn docx_import(state: St<'_>, docx: String, location: Option<String>) -> CmdResult<DocxImportResult> {
    let s = state.inner().clone();
    Ok(tokio::task::spawn_blocking(move || -> anyhow::Result<DocxImportResult> {
        let src = docx_source(&docx)?;
        let parent = match location {
            Some(loc) if !loc.trim().is_empty() => {
                let p = PathBuf::from(loc.trim());
                if !p.is_absolute() || p.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
                    anyhow::bail!("Project location must be an absolute folder path without '..'.");
                }
                p
            }
            _ => s.settings.projects_root(),
        };
        std::fs::create_dir_all(&parent)?;
        let name = src.file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "Imported document".into());
        let dst = project::unique_dir(&parent, &name);
        std::fs::create_dir_all(&dst)?;
        let (choice, pandoc) = docx_choice(&s);
        let (engine, report) = match crate::docx::import_docx(&src, &dst, choice, pandoc.as_deref()) {
            Ok(r) => r,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&dst);
                return Err(e);
            }
        };
        let mut m = project::detect_meta(&dst);
        m.name = dst.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or(name);
        m.main_file = "main.tex".into();
        m.engine = engine;
        m.created = crate::util::now_ms();
        project::write_meta(&dst, &m)?;
        s.trust.forget(&dst)?;
        s.settings.push_recent(&dst)?;
        Ok(DocxImportResult { project: project::project_info(&dst), report })
    })
    .await??)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DocxImportIntoResult {
    pub file: String,
    pub report: crate::docx::ConvertReport,
}

/// Convert a Word document into a new `.tex` file (body only) inside an open project.
#[tauri::command]
pub async fn docx_import_into(state: St<'_>, path: String, docx: String) -> CmdResult<DocxImportIntoResult> {
    let r = root(&path)?;
    require_writable(&state, &r)?;
    let s = state.inner().clone();
    Ok(tokio::task::spawn_blocking(move || -> anyhow::Result<DocxImportIntoResult> {
        let src = docx_source(&docx)?;
        let meta = project::read_meta(&r);
        let (choice, pandoc) = docx_choice(&s);
        let (file, report) = crate::docx::import_docx_into(&src, &r, &meta.main_file, choice, pandoc.as_deref())?;
        s.watcher.lock().note_own_write(&r.join(&file));
        Ok(DocxImportIntoResult { file, report })
    })
    .await??)
}

/// Export the project to a Word document at `out`.
#[tauri::command]
pub async fn docx_export(state: St<'_>, path: String, out: String, overwrite: Option<bool>) -> CmdResult<crate::docx::ConvertReport> {
    let r = root(&path)?;
    let s = state.inner().clone();
    Ok(tokio::task::spawn_blocking(move || -> anyhow::Result<crate::docx::ConvertReport> {
        let out = PathBuf::from(&out);
        if out.extension().map(|e| e.to_string_lossy().to_lowercase()) != Some("docx".into()) {
            anyhow::bail!("The file name must end in .docx");
        }
        prepare_dest(&out, overwrite)?;
        let meta = project::read_meta(&r);
        let (choice, pandoc) = docx_choice(&s);
        let distro = s.distro();
        crate::docx::export_docx(&r, &meta.main_file, &build::build_dir_for(&r), &out, choice, pandoc.as_deref(), distro.as_ref())
    })
    .await??)
}

/// Pin the file's current on-disk content as a labelled history version (e.g. before a restore).
#[tauri::command]
pub async fn history_checkpoint(state: St<'_>, path: String, file: String, label: String) -> CmdResult<bool> {
    let r = root(&path)?;
    let s = state.inner().clone();
    Ok(tokio::task::spawn_blocking(move || -> anyhow::Result<bool> {
        resolve_in(&r, &file)?;
        let content = project::read_text(&r, &file)?;
        let hist_lock = s.history_lock(&r);
        let _h = hist_lock.lock();
        history::checkpoint(&r, &file, &content, &label)
    })
    .await??)
}

// ------------------------------------------------------------------ git & cloud

#[tauri::command]
pub async fn git_status(path: String) -> CmdResult<git::GitStatus> {
    let r = root(&path)?;
    Ok(tokio::task::spawn_blocking(move || git::status(&r)).await?)
}

#[tauri::command]
pub async fn git_action(state: St<'_>, path: String, action: String, arg: Option<String>) -> CmdResult<String> {
    let r = root(&path)?;
    if matches!(
        action.as_str(),
        "init" | "commit" | "pull" | "resolve-ours" | "resolve-theirs" | "mark-resolved" | "set-remote" | "set-identity" | "publish-github"
    ) {
        require_writable(&state, &r)?;
    }
    Ok(tokio::task::spawn_blocking(move || -> anyhow::Result<String> {
        match action.as_str() {
            "init" => git::init(&r),
            "commit" => git::commit_all(&r, arg.as_deref().filter(|s| !s.trim().is_empty()).unwrap_or("Update from VellTeX")),
            "pull" => git::pull(&r),
            "push" => git::push(&r),
            "fetch" => git::run_git(&r, &["fetch", "--all"]),
            "set-remote" => git::set_remote(&r, arg.as_deref().unwrap_or("")),
            "resolve-ours" => git::resolve(&r, arg.as_deref().unwrap_or(""), "ours"),
            "resolve-theirs" => git::resolve(&r, arg.as_deref().unwrap_or(""), "theirs"),
            "mark-resolved" => git::run_git(&r, &["add", "--", arg.as_deref().unwrap_or("")]),
            "set-identity" => {
                let a = arg.unwrap_or_default();
                let (name, email) = a.split_once('|').unwrap_or((&a, ""));
                git::set_identity(&r, name, email)
            }
            "publish-github" => {
                let a = arg.unwrap_or_default();
                let (name, vis) = a.split_once('|').unwrap_or((&a, "private"));
                git::publish_github(&r, name, vis != "public")
            }
            _ => anyhow::bail!("unknown git action {action}"),
        }
    })
    .await??)
}

#[tauri::command]
pub async fn git_log(path: String) -> CmdResult<Vec<git::Commit>> {
    let r = root(&path)?;
    Ok(tokio::task::spawn_blocking(move || git::log(&r, 100)).await??)
}

#[tauri::command]
pub async fn git_clone(state: St<'_>, url: String) -> CmdResult<project::ProjectInfo> {
    let pr = state.settings.projects_root();
    let dst = tokio::task::spawn_blocking(move || git::clone(&url, &pr)).await??;
    if !project::meta_path(&dst).exists() {
        let mut m = project::detect_meta(&dst);
        m.created = crate::util::now_ms();
        let _ = project::write_meta(&dst, &m);
    } else {
        // A repository must not switch on shell-escape by itself.
        let mut m = project::read_meta(&dst);
        if m.shell_escape {
            m.shell_escape = false;
            project::write_meta(&dst, &m)?;
        }
    }
    state.trust.forget(&dst)?;
    state.settings.push_recent(&dst)?;
    Ok(project::project_info(&dst))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudStatus {
    pub provider: Option<String>,
    pub conflicts: Vec<String>,
    pub other_editor: Option<cloud::EditLock>,
}

#[tauri::command]
pub async fn cloud_status(path: String) -> CmdResult<CloudStatus> {
    let r = root(&path)?;
    Ok(tokio::task::spawn_blocking(move || CloudStatus {
        provider: project::project_info(&r).cloud,
        conflicts: cloud::find_conflict_copies(&r),
        other_editor: cloud::touch_lock(&r),
    })
    .await?)
}

#[tauri::command]
pub async fn move_project_to(state: St<'_>, path: String, dest_parent: String, copy: bool) -> CmdResult<project::ProjectInfo> {
    let r = root(&path)?;
    let s = state.inner().clone();
    if !copy {
        let key = crate::util::path_key(&r);
        if let Some((_, tx)) = s.compiles.lock().remove(&key) {
            let _ = tx.send(true);
        }
    }
    let lock = s.compile_lock(&r);
    let _guard = if !copy { Some(lock.lock().await) } else { None };
    if !copy {
        let _ = s.collab.stop(&r, false).await;
    }
    let r_orig = r.clone();
    let s_move = s.clone();
    let (info, dst) = tokio::task::spawn_blocking(move || -> anyhow::Result<(project::ProjectInfo, PathBuf)> {
        let parent = PathBuf::from(&dest_parent);
        if !parent.is_absolute() || parent.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
            anyhow::bail!("destination must be an absolute path without `..`");
        }
        let canon_r = std::fs::canonicalize(&r).unwrap_or_else(|_| r.clone());
        let check_parent = parent
            .ancestors()
            .find(|a| a.exists())
            .and_then(|a| std::fs::canonicalize(a).ok())
            .unwrap_or_else(|| parent.clone());
        if crate::util::is_within_dir(&r, &parent, true) || crate::util::is_within_dir(&canon_r, &check_parent, true) {
            anyhow::bail!("cannot move or copy a project into itself");
        }
        std::fs::create_dir_all(&parent)?;
        let name = r.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "project".into());
        let dst = project::unique_dir(&parent, &name);
        if !copy {
            let mut w = s_move.watcher.lock();
            if w.is_watching(&r) {
                w.unwatch();
                cloud::release_lock(&r);
            }
        }
        project::copy_tree(&r, &dst, &[])?;
        s_move.trust.copy(&r, &dst)?;
        if !copy {
            trash::delete(&r).map_err(|e| anyhow::anyhow!("copied to {}, but could not remove original folder: {e}", dst.display()))?;
            s_move.trust.forget(&r)?;
            s_move.settings.remove_recent(&r)?;
        }
        s_move.settings.push_recent(&dst)?;
        Ok((project::project_info(&dst), dst))
    })
    .await??;
    if !copy {
        if let Err(e) = s.collab.relocate(&r_orig, &dst).await {
            eprintln!("collab: could not relocate session after move: {e:#}");
        }
    }
    Ok(info)
}

// ------------------------------------------------------------------ packages

#[tauri::command]
pub async fn pkg_installed(state: St<'_>, refresh: Option<bool>) -> CmdResult<Vec<packages::PackageInfo>> {
    if !refresh.unwrap_or(false) {
        if let Some(c) = state.pkg_cache.lock().clone() {
            return Ok(c);
        }
    }
    let s = state.inner().clone();
    let list = tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<packages::PackageInfo>> {
        let gen = s.pkg_cache_gen();
        let d = s.distro().ok_or_else(|| anyhow::anyhow!("No TeX distribution found"))?;
        let list = packages::list_installed(&d)?;
        s.set_pkg_cache_if_current(gen, list.clone());
        Ok(list)
    })
    .await??;
    Ok(list)
}

#[tauri::command]
pub async fn pkg_search(state: St<'_>, term: String) -> CmdResult<Vec<packages::PackageInfo>> {
    let s = state.inner().clone();
    Ok(tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<packages::PackageInfo>> {
        let d = s.distro().ok_or_else(|| anyhow::anyhow!("No TeX distribution found"))?;
        let cache = s.pkg_cache.lock().clone();
        packages::search(&d, &term, cache.as_deref())
    })
    .await??)
}

#[tauri::command]
pub async fn pkg_provides(state: St<'_>, file: String) -> CmdResult<Vec<String>> {
    let s = state.inner().clone();
    Ok(tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<String>> {
        let d = s.distro().ok_or_else(|| anyhow::anyhow!("No TeX distribution found"))?;
        packages::which_package_provides(&d, &file)
    })
    .await??)
}

#[tauri::command]
pub async fn pkg_install(state: St<'_>, names: Vec<String>) -> CmdResult<String> {
    let s = state.inner().clone();
    Ok(tokio::task::spawn_blocking(move || -> anyhow::Result<String> {
        let d = s.distro().ok_or_else(|| anyhow::anyhow!("No TeX distribution found"))?;
        let out = packages::install(&d, &names)?;
        s.invalidate_pkg_cache();
        Ok(out)
    })
    .await??)
}

#[tauri::command]
pub async fn pkg_update_all(state: St<'_>) -> CmdResult<String> {
    let s = state.inner().clone();
    Ok(tokio::task::spawn_blocking(move || -> anyhow::Result<String> {
        let d = s.distro().ok_or_else(|| anyhow::anyhow!("No TeX distribution found"))?;
        let out = packages::update_all(&d)?;
        s.invalidate_pkg_cache();
        Ok(out)
    })
    .await??)
}

#[tauri::command]
pub async fn pkg_import(state: St<'_>, sources: Vec<String>, scope: String, project: Option<String>) -> CmdResult<packages::ImportResult> {
    let s = state.inner().clone();
    let proj = match project {
        Some(p) => Some(root(&p)?),
        None => None,
    };
    if scope == "project" {
        if let Some(ref pr) = proj {
            require_writable(&state, pr)?;
        }
    }
    let src: Vec<PathBuf> = sources.into_iter().map(PathBuf::from).collect();
    Ok(tokio::task::spawn_blocking(move || {
        let d = s.distro();
        packages::import_local(d.as_ref(), &src, &scope, proj.as_deref())
    })
    .await??)
}

// ------------------------------------------------------------------ AI & citations

#[tauri::command]
pub async fn ai_set_key(provider: String, key: String) -> CmdResult<()> {
    tokio::task::spawn_blocking(move || ai::set_key(&provider, &key)).await??;
    Ok(())
}

#[tauri::command]
pub async fn ai_has_key(provider: String) -> CmdResult<bool> {
    Ok(tokio::task::spawn_blocking(move || ai::has_key(&provider)).await?)
}

#[tauri::command]
pub async fn ai_chat(
    app: tauri::AppHandle,
    state: St<'_>,
    request_id: String,
    config: ai::AiConfig,
    system: String,
    messages: Vec<ai::ChatMessage>,
) -> CmdResult<ai::AiDone> {
    let (tx, rx) = watch::channel(false);
    state.ai_cancels.lock().insert(request_id.clone(), tx);
    let done = ai::chat(app, request_id.clone(), config, system, messages, rx).await;
    state.ai_cancels.lock().remove(&request_id);
    Ok(done)
}

#[tauri::command]
pub async fn ai_cancel(state: St<'_>, request_id: String) -> CmdResult<()> {
    if let Some(tx) = state.ai_cancels.lock().remove(&request_id) {
        let _ = tx.send(true);
    }
    Ok(())
}

#[tauri::command]
pub async fn papers_search(query: String) -> CmdResult<Vec<ai::Paper>> {
    Ok(ai::search_papers(&query).await?)
}

#[tauri::command]
pub async fn paper_bibtex(doi: Option<String>, arxiv: Option<String>) -> CmdResult<String> {
    Ok(ai::bibtex_for(doi, arxiv).await?)
}

// ------------------------------------------------------------------ live collaboration (collab/)

/// Forwards collaboration events to the window.
pub struct TauriCollabEvents(pub tauri::AppHandle);

fn b64(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn unb64(s: &str) -> anyhow::Result<Vec<u8>> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.decode(s.as_bytes()).map_err(|_| anyhow::anyhow!("bad update encoding"))
}

impl crate::collab::session::Events for TauriCollabEvents {
    fn doc_update(&self, root: &str, update: &[u8]) {
        let _ = self.0.emit("collab-update", serde_json::json!({ "root": root, "update": b64(update) }));
    }
    fn changed(&self, root: &str) {
        let _ = self.0.emit("collab-changed", serde_json::json!({ "root": root }));
    }
    fn activity(&self, root: &str, entries: &[crate::collab::store::Entry]) {
        let _ = self.0.emit("collab-activity", serde_json::json!({ "root": root, "entries": entries }));
    }
    fn files_written(&self, root: &str, paths: &[String]) {
        let _ = self.0.emit("collab-files", serde_json::json!({ "root": root, "paths": paths }));
    }
    fn awareness(&self, root: &str, update: &[u8]) {
        let _ = self.0.emit("collab-awareness", serde_json::json!({ "root": root, "update": b64(update) }));
    }
    fn not_shared(&self, root: &str, files: &[(String, String)]) {
        let files: Vec<_> = files.iter().map(|(file, shared)| serde_json::json!({ "file": file, "shared": shared })).collect();
        let _ = self.0.emit("collab-not-shared", serde_json::json!({ "root": root, "files": files }));
    }
    /// Shared files are written by the session, not by `write_text`: keep their local history
    /// the same way (the original as a protected version, then versions two minutes apart).
    fn text_written(&self, root: &str, written: &crate::collab::core::Written) {
        use tauri::Manager;
        let Some(st) = self.0.try_state::<Arc<AppState>>() else { return };
        let s = st.inner().clone();
        let r = PathBuf::from(root);
        let hist_lock = s.history_lock(&r);
        let _h = hist_lock.lock();
        ensure_baseline_locked(&s, &r, &written.path, || written.old.clone(), &written.new);
        let _ = history::snapshot(&r, &written.path, &written.new, 120_000);
    }
    fn wiped(&self, root: &str, detail: &str, done: bool) {
        use tauri::Manager;
        if done {
            // Gone for good: not a "missing" recent project either.
            if let Some(st) = self.0.try_state::<Arc<AppState>>() {
                let _ = st.settings.remove_recent(Path::new(root));
            }
        }
        let _ = self.0.emit("collab-wiped", serde_json::json!({ "root": root, "detail": detail, "done": done }));
    }
}

type CollabStatus = crate::collab::session::Status;

fn running_session(state: &AppState, path: &str) -> anyhow::Result<Arc<crate::collab::session::Session>> {
    state.collab.running(&root(path)?).ok_or_else(|| anyhow::anyhow!("This project is not shared, or not open."))
}

#[tauri::command]
pub async fn collab_default_name() -> CmdResult<String> {
    Ok(cloud::username())
}

#[tauri::command]
pub async fn collab_status(state: St<'_>, path: String) -> CmdResult<Option<CollabStatus>> {
    Ok(state.collab.status(&root(&path)?))
}

/// Start the saved session of a project that was shared or joined (called when it is opened).
#[tauri::command]
pub async fn collab_resume(state: St<'_>, path: String) -> CmdResult<Option<CollabStatus>> {
    Ok(state.collab.resume(&root(&path)?).await?)
}

#[tauri::command]
pub async fn collab_share(
    state: St<'_>,
    path: String,
    name: String,
    relay: crate::collab::proto::RelayChoice,
    mode: crate::collab::roster::SyncMode,
) -> CmdResult<CollabStatus> {
    Ok(state.collab.share(&root(&path)?, &name, relay, mode).await?)
}

/// Join from an invite link into a new folder under the projects folder; returns that folder.
#[tauri::command]
pub async fn collab_join(state: St<'_>, ticket: String, name: String) -> CmdResult<String> {
    let parent = state.settings.projects_root();
    let r = state.collab.join(&ticket, &name, &parent).await?;
    state.trust.forget(&r)?;
    Ok(r.to_string_lossy().to_string())
}

/// Stop collaborating here; with `forget`, the host stops sharing for everyone / a member leaves.
#[tauri::command]
pub async fn collab_stop(state: St<'_>, path: String, forget: bool) -> CmdResult<()> {
    Ok(state.collab.stop(&root(&path)?, forget).await?)
}

/// The whole shared document (Yjs update, base64) for the editor.
#[tauri::command]
pub async fn collab_state(state: St<'_>, path: String) -> CmdResult<String> {
    let s = running_session(&state, &path)?;
    let st = s.core.lock().full_state();
    Ok(b64(&st))
}

/// An update made in the editor (Yjs update, base64). Refused for read-only members.
#[tauri::command]
pub async fn collab_push(state: St<'_>, path: String, update: String) -> CmdResult<()> {
    let s = running_session(&state, &path)?;
    s.push_local(&unb64(&update)?)?;
    Ok(())
}

/// Write files changed by collaborators or the editor to disk now.
#[tauri::command]
pub async fn collab_flush(state: St<'_>, path: String) -> CmdResult<()> {
    if let Some(s) = state.collab.running(&root(&path)?) {
        s.flush();
    }
    Ok(())
}

/// A y-protocols awareness update (this editor's cursor) for the other members.
#[tauri::command]
pub async fn collab_awareness(state: St<'_>, path: String, update: String) -> CmdResult<()> {
    let s = running_session(&state, &path)?;
    s.push_awareness(unb64(&update)?);
    Ok(())
}

#[tauri::command]
pub async fn collab_invite(state: St<'_>, path: String, role: crate::collab::roster::MemberRole) -> CmdResult<String> {
    Ok(state.collab.invite(&root(&path)?, role).await?)
}

#[tauri::command]
pub async fn collab_renew_invites(state: St<'_>, path: String) -> CmdResult<CollabStatus> {
    Ok(state.collab.renew_invites(&root(&path)?)?)
}

#[tauri::command]
pub async fn collab_remove_member(state: St<'_>, path: String, id: String, delete_copy: Option<bool>) -> CmdResult<CollabStatus> {
    Ok(state.collab.remove_member(&root(&path)?, &id, delete_copy.unwrap_or(false))?)
}

#[tauri::command]
pub async fn collab_set_role(state: St<'_>, path: String, id: String, role: crate::collab::roster::MemberRole) -> CmdResult<CollabStatus> {
    Ok(state.collab.set_role(&root(&path)?, &id, role)?)
}

#[tauri::command]
pub async fn collab_set_cohost_perms(state: St<'_>, path: String, id: String, perms: crate::collab::roster::CoHostPerms) -> CmdResult<CollabStatus> {
    Ok(state.collab.set_cohost_perms(&root(&path)?, &id, perms)?)
}

#[tauri::command]
pub async fn collab_set_viewer_perms(state: St<'_>, path: String, perms: crate::collab::roster::ViewerPerms) -> CmdResult<CollabStatus> {
    Ok(state.collab.set_viewer_perms(&root(&path)?, perms)?)
}

#[tauri::command]
pub async fn collab_set_mode(state: St<'_>, path: String, mode: crate::collab::roster::SyncMode) -> CmdResult<CollabStatus> {
    Ok(state.collab.set_mode(&root(&path)?, mode)?)
}

/// A file deleted on this computer while the project was closed: `action` "restore" or "delete"
/// (for everyone).
#[tauri::command]
pub async fn collab_resolve_deletion(state: St<'_>, path: String, file: String, action: String) -> CmdResult<CollabStatus> {
    let restore = match action.as_str() {
        "restore" => true,
        "delete" => false,
        _ => return Err(anyhow::anyhow!("unknown action {action}").into()),
    };
    Ok(state.collab.resolve_deletion(&root(&path)?, &file, restore)?)
}

#[tauri::command]
pub async fn collab_activity(state: St<'_>, path: String) -> CmdResult<Vec<crate::collab::store::Entry>> {
    Ok(state.collab.activity(&root(&path)?))
}
