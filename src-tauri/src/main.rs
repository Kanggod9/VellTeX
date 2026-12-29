// Prevents an additional console window on Windows in release.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use velltex_core::commands::*;
use velltex_core::state::AppState;
use std::sync::Arc;
use tauri::{Emitter, Manager};

fn main() {
    // `velltex mcp` (MCP server on stdio) and `velltex agent …` (CLI) run without a window.
    let args: Vec<String> = std::env::args().collect();
    vt_agent::set_app_version(env!("CARGO_PKG_VERSION"));
    if let Some(code) = vt_agent::cli::dispatch(&args) {
        std::process::exit(code);
    }
    // macOS apps started from Finder/Dock get a minimal PATH: add Homebrew, /usr/local/bin, TeX's texbin.
    velltex_core::util::fix_gui_path();
    let state = Arc::new(AppState::new());
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(state.clone())
        .manage(velltex_core::updates::UpdateState::default())
        .invoke_handler(tauri::generate_handler![
            get_settings,
            patch_settings,
            env_info,
            list_projects,
            open_project,
            close_project,
            update_project_meta,
            create_project,
            list_templates,
            save_as_template,
            import_template_zip,
            import_zip,
            import_folder,
            export_zip,
            compat_check,
            duplicate_project,
            rename_project,
            trash_project,
            forget_project,
            file_tree,
            read_index_files,
            read_text,
            write_text,
            read_binary,
            write_binary,
            create_file,
            create_folder,
            rename_path,
            delete_path,
            import_paths,
            open_folder,
            compile,
            cancel_compile,
            clean_build,
            read_pdf,
            read_build_file,
            copy_file_out,
            synctex_forward,
            synctex_inverse,
            lint,
            warm_linter,
            word_count,
            search_project,
            replace_project,
            history_list,
            history_get,
            history_diff,
            history_label,
            history_checkpoint,
            docx_tools,
            docx_import,
            docx_import_into,
            docx_export,
            git_status,
            git_action,
            git_log,
            git_clone,
            cloud_status,
            move_project_to,
            pkg_installed,
            pkg_search,
            pkg_provides,
            pkg_install,
            pkg_update_all,
            pkg_import,
            ai_set_key,
            ai_has_key,
            ai_chat,
            ai_cancel,
            papers_search,
            paper_bibtex,
            velltex_core::setup::setup_status,
            velltex_core::setup::setup_choose_dir,
            velltex_core::setup::setup_install_pandoc,
            velltex_core::setup::setup_install_texlive,
            velltex_core::setup::setup_cancel,
            velltex_core::setup::docker_status,
            velltex_core::setup::setup_pull_image,
            sandbox_project,
            sandbox_set_project,
            agent_respond,
            agent_ready,
            agent_info,
            agent_set_enabled,
            collab_default_name,
            collab_status,
            collab_resume,
            collab_share,
            collab_join,
            collab_stop,
            collab_state,
            collab_push,
            collab_flush,
            collab_awareness,
            collab_invite,
            collab_renew_invites,
            collab_remove_member,
            collab_set_role,
            collab_set_cohost_perms,
            collab_set_viewer_perms,
            collab_set_mode,
            collab_resolve_deletion,
            collab_activity,
            velltex_core::updates::update_info,
            velltex_core::updates::update_check,
            velltex_core::updates::update_download,
            velltex_core::updates::update_cancel,
            velltex_core::updates::update_install,
        ])
        .setup(move |app| {
            *state.resource_dir.write() = app.path().resource_dir().ok();
            state.collab.set_events(Arc::new(TauriCollabEvents(app.handle().clone())));
            // Copies of projects this computer was removed from that the host had deleted, and
            // that were in use then.
            for root in state.collab.finish_pending_wipes() {
                let _ = state.settings.remove_recent(&root);
            }
            // Local control API for AI agents (agent/README.md); on unless turned off in Settings.
            let agent_on = state.settings.get().pointer("/agent/enabled").and_then(|v| v.as_bool()).unwrap_or(true);
            // An installed release tells agents where the newest release is (and on Windows refreshes
            // the MCP launcher copy); development builds don't, so agents keep using the release.
            let kind = velltex_core::updates::install_kind();
            vt_agent::set_release(kind.can_install());
            if kind.can_install() {
                let kind = format!("{kind:?}").to_lowercase();
                std::thread::spawn(move || {
                    if let Err(e) = vt_agent::release::register(&kind) {
                        eprintln!("could not register this release for agents: {e}");
                    }
                });
            }
            let handle = app.handle().clone();
            vt_agent::relay::init(
                Box::new(move |req| handle.emit_to("main", "agent-request", req).map_err(|e| e.to_string())),
                agent_on,
            );
            // Warm up slow-to-initialise pieces off the UI thread.
            let s = state.clone();
            std::thread::spawn(move || {
                let _ = s.distro();
                let _ = s.linter();
            });
            // Delete what a portable update set aside (the old executable, the old templates).
            if velltex_core::updates::install_kind() == velltex_core::updates::InstallKind::Portable {
                std::thread::spawn(velltex_core::updates::cleanup_after_update);
            }
            let builder = tauri::WebviewWindowBuilder::new(app, "main", tauri::WebviewUrl::default())
                .title("VellTeX")
                .inner_size(1440.0, 920.0)
                .min_inner_size(960.0, 600.0)
                .disable_drag_drop_handler();
            // Chromium switches only exist for WebView2 (Windows); WKWebView/WebKitGTK ignore them.
            #[cfg(windows)]
            let builder = {
                let mut args = String::from("--enable-gpu-rasterization --enable-zero-copy --ignore-gpu-blocklist --enable-features=CanvasOopRasterization");
                if let Ok(port_str) = std::env::var("VELLTEX_DEVTOOLS_PORT") {
                    if let Ok(port) = port_str.trim().parse::<u16>() {
                        if port >= 1024 {
                            args.push_str(&format!(" --remote-debugging-port={port}"));
                        }
                    }
                }
                builder.additional_browser_args(&args)
            };
            builder.build()?;
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while running VellTeX")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                vt_agent::relay::shutdown();
                // Save shared documents and say goodbye to collaborators.
                let st = app.state::<Arc<AppState>>().inner().clone();
                tauri::async_runtime::block_on(async move {
                    let _ = tokio::time::timeout(std::time::Duration::from_secs(3), st.collab.stop_all()).await;
                });
            }
        });
}

// ------------------------------------------------------------------ AI-agent API (agent/bridge/src/relay.rs)

/// The webview's answer to an `agent-request` event.
#[tauri::command]
fn agent_respond(id: u64, ok: bool, result: Option<serde_json::Value>, error: Option<String>) {
    vt_agent::relay::respond(id, ok, result, error);
}

/// The webview's agent handlers are listening.
#[tauri::command]
fn agent_ready() {
    vt_agent::relay::ready();
}

#[tauri::command]
fn agent_info() -> vt_agent::relay::AgentInfo {
    vt_agent::relay::info()
}

#[tauri::command]
fn agent_set_enabled(enabled: bool) -> Result<vt_agent::relay::AgentInfo, String> {
    vt_agent::relay::set_enabled(enabled)
}
