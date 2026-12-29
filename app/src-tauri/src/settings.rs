use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tauri::{AppHandle, Manager};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Where finished files are saved.
    pub download_dir: String,
    /// Launch with Windows (on by default, can be turned off in Settings).
    pub autostart: bool,
    /// When launched by Windows at sign-in, stay in the tray instead of opening the window.
    pub start_minimized: bool,
    /// Closing the window hides it to the tray instead of quitting.
    pub close_to_tray: bool,
    /// best | 2160 | 1440 | 1080 | 720 | 480 | 360 | audio-mp3 | audio-m4a
    pub default_quality: String,
    /// Put files into a sub-folder per site (TikTok/, Youtube/ ...).
    pub folder_per_site: bool,
    /// Prefer H.264/AAC (plays everywhere) over VP9/AV1/HEVC, even if lower resolution.
    pub prefer_h264: bool,
    /// Update yt-dlp automatically once a day.
    pub auto_update: bool,
    /// Show a Windows notification when a download finishes.
    pub notify: bool,
    /// Accept links from the browser extension (local bridge on 127.0.0.1).
    pub bridge_enabled: bool,
    /// UI language: "auto" | "en" | "vi"
    pub language: String,
    /// Unix seconds of the last yt-dlp update check.
    pub last_update_check: u64,
    /// How many downloads run at once (1-8); the rest wait in the queue.
    pub max_parallel: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            download_dir: default_download_dir().to_string_lossy().into_owned(),
            autostart: true,
            start_minimized: true,
            close_to_tray: true,
            default_quality: "best".into(),
            folder_per_site: true,
            prefer_h264: false,
            auto_update: true,
            notify: true,
            bridge_enabled: true,
            language: "auto".into(),
            last_update_check: 0,
            max_parallel: 3,
        }
    }
}

fn default_download_dir() -> PathBuf {
    let base = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .map(|p| p.join("Downloads"))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("Downloader Hub")
}

fn settings_path(app: &AppHandle) -> PathBuf {
    app.path()
        .app_config_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("settings.json")
}

/// Returns the settings and whether they existed on disk (false on first run).
pub fn load(app: &AppHandle) -> (Settings, bool) {
    let path = settings_path(app);
    match std::fs::read_to_string(&path) {
        Ok(text) => (serde_json::from_str(&text).unwrap_or_default(), true),
        Err(_) => (Settings::default(), false),
    }
}

pub fn save(app: &AppHandle, s: &Settings) -> Result<(), String> {
    let path = settings_path(app);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let text = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
    std::fs::write(&path, text).map_err(|e| e.to_string())
}
