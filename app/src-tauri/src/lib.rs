mod bridge;
mod cookies;
mod downloader;
mod errors;
mod library;
mod logging;
pub mod mcp;
mod settings;
mod tools;

use bridge::ExternalRequest;
use settings::Settings;
use std::sync::Mutex;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, WindowEvent};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt as _};
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_deep_link::DeepLinkExt;
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_opener::OpenerExt;

pub struct AppState {
    pub settings: Mutex<Settings>,
    pub external: Mutex<Vec<ExternalRequest>>,
}

pub fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

fn settings_of(app: &AppHandle) -> Settings {
    app.state::<AppState>().settings.lock().unwrap().clone()
}

/// Debug builds leave the Windows startup entry alone unless asked, so running
/// `tauri dev` doesn't register a dev binary to launch at sign-in.
fn may_touch_autostart() -> bool {
    !cfg!(debug_assertions) || std::env::var_os("DLH_TEST_AUTOSTART").is_some()
}

fn apply_autostart(app: &AppHandle, on: bool) -> Result<(), String> {
    if !may_touch_autostart() {
        return Ok(());
    }
    let al = app.autolaunch();
    let current = al.is_enabled().unwrap_or(false);
    if on && !current {
        al.enable().map_err(|e| e.to_string())?;
    } else if !on && current {
        al.disable().map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// `downloaderhub://add?url=<link>&q=<quality>` → request.
fn parse_deep_link(link: &str) -> Option<ExternalRequest> {
    let u = url::Url::parse(link).ok()?;
    if u.scheme() != "downloaderhub" {
        return None;
    }
    let mut target = None;
    let mut quality = "ask".to_string();
    for (k, v) in u.query_pairs() {
        match k.as_ref() {
            "url" => target = Some(v.into_owned()),
            "q" | "quality" => quality = v.into_owned(),
            _ => {}
        }
    }
    let target = target?;
    (target.starts_with("http://") || target.starts_with("https://")).then_some(ExternalRequest {
        url: target,
        quality,
        title: None,
    })
}

fn handle_links<'a>(app: &AppHandle, links: impl IntoIterator<Item = &'a str>) {
    for l in links {
        if let Some(r) = parse_deep_link(l) {
            bridge::submit(app, r);
        }
    }
}

// ---------------------------------------------------------------- commands

#[tauri::command]
fn get_settings(app: AppHandle) -> Settings {
    settings_of(&app)
}

#[tauri::command]
fn save_settings(app: AppHandle, new_settings: Settings) -> Result<Settings, String> {
    let mut s = new_settings;
    s.last_update_check = settings_of(&app).last_update_check;
    apply_autostart(&app, s.autostart)?;
    settings::save(&app, &s)?;
    *app.state::<AppState>().settings.lock().unwrap() = s.clone();
    allow_media_dirs(&app);
    // More parallel downloads allowed: start waiting ones now.
    downloader::pump(&app);
    Ok(s)
}

#[tauri::command]
fn autostart_enabled(app: AppHandle) -> bool {
    app.autolaunch().is_enabled().unwrap_or(false)
}

#[tauri::command]
async fn tools_status(app: AppHandle) -> tools::ToolsStatus {
    tauri::async_runtime::spawn_blocking(move || tools::status(&app))
        .await
        .expect("status task")
}

#[tauri::command]
async fn tools_setup(app: AppHandle) -> Result<tools::ToolsStatus, String> {
    tools::ensure(&app).await
}

#[tauri::command]
async fn tools_update(app: AppHandle) -> Result<String, String> {
    tools::update_ytdlp(&app).await
}

#[tauri::command]
async fn probe(app: AppHandle, url: String) -> Result<downloader::Info, String> {
    downloader::probe(&app, url.trim()).await
}

#[tauri::command]
fn start_download(app: AppHandle, id: Option<String>, url: String, quality: String, playlist: bool, title: Option<String>) -> String {
    downloader::start(
        &app,
        downloader::StartRequest { id, url, quality, playlist, title, source: Some("app".into()) },
    )
}

#[tauri::command]
fn list_jobs(app: AppHandle) -> Vec<downloader::Job> {
    downloader::list_jobs(&app)
}

/// Kind of an error message (probe errors in the UI), see `errors.rs`.
#[tauri::command]
fn error_code(text: String) -> &'static str {
    errors::classify(&text)
}

#[tauri::command]
fn forget_jobs(app: AppHandle, ids: Vec<String>) {
    downloader::forget(&app, &ids)
}

#[tauri::command]
fn cancel_download(app: AppHandle, id: String) -> Result<bool, String> {
    downloader::cancel(&app, &id)
}

#[tauri::command]
async fn list_library(app: AppHandle, query: Option<String>, kind: Option<String>, limit: Option<usize>) -> Vec<library::MediaFile> {
    let dir = settings_of(&app).download_dir;
    tauri::async_runtime::spawn_blocking(move || {
        library::list(&dir, query.as_deref(), kind.as_deref(), limit.unwrap_or(500))
    })
    .await
    .unwrap_or_default()
}

fn thumbs_dir(app: &AppHandle) -> std::path::PathBuf {
    app.path().app_local_data_dir().unwrap_or_default().join("thumbs")
}

/// Lets the player load files from the download folder (and our thumbnails)
/// through the asset protocol. Nothing else on disk is reachable.
fn allow_media_dirs(app: &AppHandle) {
    static ALLOWED: std::sync::Mutex<Option<std::path::PathBuf>> = std::sync::Mutex::new(None);
    let scope = app.asset_protocol_scope();
    let dir = std::path::PathBuf::from(settings_of(app).download_dir);
    // The old download folder stops being readable when the user picks another.
    let mut prev = ALLOWED.lock().unwrap();
    if let Some(old) = prev.take().filter(|old| !dir.starts_with(old) && !old.starts_with(&dir)) {
        let _ = scope.forbid_directory(&old, true);
    }
    *prev = Some(dir.clone());
    let _ = std::fs::create_dir_all(&dir);
    let _ = scope.allow_directory(&dir, true);
    let _ = scope.allow_directory(thumbs_dir(app), false);
}

#[tauri::command]
async fn media_meta(app: AppHandle, path: String) -> Result<library::MediaMeta, String> {
    let root = std::fs::canonicalize(settings_of(&app).download_dir).map_err(|e| e.to_string())?;
    let p = std::fs::canonicalize(&path).map_err(|e| e.to_string())?;
    if !p.starts_with(&root) {
        return Err("outside the download folder".into());
    }
    let ffmpeg = tools::resolve(&app).ffmpeg;
    let cache = thumbs_dir(&app);
    tauri::async_runtime::spawn_blocking(move || library::meta(&p, ffmpeg.as_deref(), &cache))
        .await
        .map_err(|e| e.to_string())?
}

/// Library: deletes files for good (no Recycle Bin), only inside the
/// download folder (checked in `library::delete`).
#[tauri::command]
async fn delete_media(app: AppHandle, paths: Vec<String>) -> Result<Vec<library::Deleted>, String> {
    let root = std::path::PathBuf::from(settings_of(&app).download_dir);
    let cache = thumbs_dir(&app);
    tauri::async_runtime::spawn_blocking(move || library::delete(&root, &paths, &cache))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn cookies_list(app: AppHandle) -> Vec<cookies::SiteCookies> {
    cookies::list(&app)
}

#[tauri::command]
fn cookies_clear(app: AppHandle, site: Option<String>) -> Result<(), String> {
    cookies::clear(&app, site.as_deref())
}

/// What to paste into Claude / Codex to use the MCP server.
#[tauri::command]
fn mcp_setup() -> serde_json::Value {
    let exe = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let toml_path = exe.replace('\\', "\\\\");
    serde_json::json!({
        "exe": exe,
        "claudeCode": format!("claude mcp add downloader-hub --scope user -- \"{exe}\" --mcp"),
        "codex": format!("[mcp_servers.downloader-hub]\ncommand = \"{toml_path}\"\nargs = [\"--mcp\"]"),
        "claudeDesktop": serde_json::to_string_pretty(&serde_json::json!({
            "mcpServers": { "downloader-hub": { "command": exe, "args": ["--mcp"] } }
        })).unwrap_or_default(),
    })
}

#[tauri::command]
fn open_path(app: AppHandle, path: String) -> Result<(), String> {
    app.opener().open_path(path, None::<&str>).map_err(|e| e.to_string())
}

#[tauri::command]
fn reveal_path(app: AppHandle, path: String) -> Result<(), String> {
    app.opener().reveal_item_in_dir(path).map_err(|e| e.to_string())
}

#[tauri::command]
fn open_download_dir(app: AppHandle) -> Result<(), String> {
    let dir = settings_of(&app).download_dir;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    app.opener().open_path(dir, None::<&str>).map_err(|e| e.to_string())
}

#[tauri::command]
async fn pick_folder(app: AppHandle) -> Option<String> {
    app.dialog()
        .file()
        .blocking_pick_folder()
        .and_then(|p| p.into_path().ok())
        .map(|p| p.to_string_lossy().into_owned())
}

#[tauri::command]
fn take_external(app: AppHandle) -> Vec<ExternalRequest> {
    std::mem::take(&mut *app.state::<AppState>().external.lock().unwrap())
}

#[tauri::command]
fn notify(app: AppHandle, title: String, body: String) {
    let _ = app.notification().builder().title(title).body(body).show();
}

#[tauri::command]
fn read_clipboard(app: AppHandle) -> String {
    app.clipboard().read_text().unwrap_or_default()
}

#[tauri::command]
fn app_info() -> serde_json::Value {
    serde_json::json!({ "version": env!("CARGO_PKG_VERSION"), "bridgePort": bridge::PORT })
}

// ---------------------------------------------------------------- app

fn build_tray(app: &tauri::App) -> tauri::Result<()> {
    let show = MenuItem::with_id(app, "show", "Open Downloader Hub", true, None::<&str>)?;
    let folder = MenuItem::with_id(app, "folder", "Open downloads folder", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(app, &[&show, &folder, &sep, &quit])?;
    TrayIconBuilder::with_id("main")
        .icon(app.default_window_icon().cloned().expect("app icon"))
        .tooltip("Downloader Hub")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, e| match e.id.as_ref() {
            "show" => show_main(app),
            "folder" => {
                let _ = open_download_dir(app.clone());
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, ev| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
                show_main(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        // Must be first: a second launch (or a deep link) is forwarded here.
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            let links: Vec<&str> = argv.iter().map(String::as_str).filter(|a| a.starts_with("downloaderhub://")).collect();
            if links.is_empty() {
                show_main(app);
            } else {
                handle_links(app, links);
            }
        }))
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, Some(vec!["--minimized"])))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .manage(downloader::Jobs::default())
        .manage(downloader::ProbeCache::default())
        .invoke_handler(tauri::generate_handler![
            get_settings,
            save_settings,
            autostart_enabled,
            tools_status,
            tools_setup,
            tools_update,
            probe,
            start_download,
            list_jobs,
            cancel_download,
            forget_jobs,
            error_code,
            list_library,
            delete_media,
            media_meta,
            cookies_list,
            cookies_clear,
            mcp_setup,
            open_path,
            reveal_path,
            open_download_dir,
            pick_folder,
            take_external,
            notify,
            read_clipboard,
            app_info,
            logging::export_diagnostics,
        ])
        .setup(|app| {
            logging::init(app.handle());
            let handle = app.handle().clone();
            let (s, existed) = settings::load(&handle);
            if !existed {
                let _ = settings::save(&handle, &s);
            }
            // Keep the Windows startup entry in step with the setting.
            if let Err(e) = apply_autostart(&handle, s.autostart) {
                eprintln!("autostart: {e}");
            }
            let minimized = s.start_minimized && std::env::args().any(|a| a == "--minimized");
            logging::info(format!("start v{}, minimized={minimized}", env!("CARGO_PKG_VERSION")));
            app.manage(AppState { settings: Mutex::new(s), external: Mutex::new(Vec::new()) });

            allow_media_dirs(&handle);
            // Downloads left unfinished last time come back in the queue.
            downloader::restore(&handle);
            build_tray(app)?;
            bridge::start(handle.clone());

            #[cfg(all(debug_assertions, windows))]
            let _ = app.deep_link().register_all();
            if let Ok(Some(urls)) = app.deep_link().get_current() {
                let links: Vec<String> = urls.iter().map(|u| u.to_string()).collect();
                handle_links(&handle, links.iter().map(String::as_str));
            }
            let h = handle.clone();
            app.deep_link().on_open_url(move |e| {
                let links: Vec<String> = e.urls().iter().map(|u| u.to_string()).collect();
                handle_links(&h, links.iter().map(String::as_str));
            });

            if !minimized {
                show_main(&handle);
            }

            // Install missing tools, then update yt-dlp at most once a day.
            tauri::async_runtime::spawn(async move {
                let ready = match tools::ensure(&handle).await {
                    Ok(st) => {
                        logging::info(format!("tools ready={} yt-dlp={}", st.ready, st.ytdlp_version.as_deref().unwrap_or("-")));
                        true
                    }
                    Err(e) => {
                        logging::warn(format!("tool setup failed: {e}"));
                        false
                    }
                };
                // Restored downloads start once yt-dlp is there.
                downloader::pump(&handle);
                if !ready {
                    return;
                }
                let s = settings_of(&handle);
                if s.auto_update && now_secs().saturating_sub(s.last_update_check) > 24 * 3600 {
                    match tools::update_ytdlp(&handle).await {
                        Ok(m) => logging::info(format!("daily yt-dlp update: {m}")),
                        Err(e) => logging::warn(format!("daily yt-dlp update failed: {e}")),
                    }
                    let mut s = settings_of(&handle);
                    s.last_update_check = now_secs();
                    let _ = settings::save(&handle, &s);
                    *handle.state::<AppState>().settings.lock().unwrap() = s;
                }
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let to_tray = window
                    .app_handle()
                    .try_state::<AppState>()
                    .is_some_and(|s| s.settings.lock().unwrap().close_to_tray);
                if to_tray {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running Downloader Hub");
}

#[cfg(test)]
mod tests {
    use super::parse_deep_link;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    pub(crate) struct TempDir(pub PathBuf);

    impl TempDir {
        pub(crate) fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            loop {
                let path = std::env::temp_dir().join(format!("dlh-ci-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
                match std::fs::create_dir(&path) {
                    Ok(()) => return Self(path),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(e) => panic!("cannot create test directory: {e}"),
                }
            }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).expect("remove test directory");
        }
    }

    #[test]
    fn deep_link_decodes_target_and_quality() {
        let r = parse_deep_link("downloaderhub://add?url=https%3A%2F%2Fexample.com%2Fwatch%3Fv%3D123%26list%3Dabc&q=720p").unwrap();
        assert_eq!(r.url, "https://example.com/watch?v=123&list=abc");
        assert_eq!(r.quality, "720p");
        assert!(r.title.is_none());
        assert_eq!(parse_deep_link("downloaderhub://add?url=http%3A%2F%2Fexample.com").unwrap().quality, "ask");
        assert_eq!(parse_deep_link("downloaderhub://add?url=https://example.com&quality=audio").unwrap().quality, "audio");
    }

    #[test]
    fn deep_link_rejects_missing_target_wrong_scheme_and_non_http() {
        for link in ["downloaderhub://add?q=720p", "https://add?url=https://example.com", "downloaderhub://add?url=javascript%3Aalert(1)", "downloaderhub://add?url=file%3A%2F%2F%2Fvideo.mp4", "downloaderhub://add?url=", "invalid"] {
            assert!(parse_deep_link(link).is_none(), "{link}");
        }
    }
}
