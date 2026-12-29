use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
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
    /// Total download speed cap in MB/s, shared by the running downloads (0 = none).
    pub speed_limit: u32,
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
            speed_limit: 0,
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
    load_from(&settings_path(app))
}

fn load_from(path: &Path) -> (Settings, bool) {
    match std::fs::read(path) {
        Ok(bytes) => {
            match serde_json::from_slice(&bytes) {
                Ok(s) => (s, true),
                Err(_) => {
                    if std::fs::copy(path, path.with_extension("json.bad")).is_ok() {
                        crate::logging::warn(
                            "Invalid settings JSON; preserved as settings.json.bad, using defaults",
                        );
                    } else {
                        crate::logging::warn("Invalid settings JSON; backup failed, keeping original and using defaults");
                    }
                    (Settings::default(), true)
                }
            }
        }
        Err(_) => (Settings::default(), path.exists()),
    }
}

pub fn save(app: &AppHandle, s: &Settings) -> Result<(), String> {
    save_to(&settings_path(app), s).map_err(|e| e.to_string())
}

fn save_to(path: &Path, s: &Settings) -> std::io::Result<()> {
    // All writers share the fixed temporary filename.
    static SAVE_LOCK: Mutex<()> = Mutex::new(());
    let _guard = SAVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_vec_pretty(s)?;
    let tmp = path.with_extension("json.tmp");
    let mut file = std::fs::File::create(&tmp)?;
    file.write_all(&text)?;
    file.flush()?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_save_replaces_existing_file() {
        let dir = crate::logging::tests::TempDir::new();
        let path = dir.0.join("settings.json");
        save_to(&path, &Settings::default()).unwrap();
        let changed = Settings {
            language: "vi".into(),
            ..Settings::default()
        };
        save_to(&path, &changed).unwrap();
        assert_eq!(load_from(&path).0.language, "vi");
        assert!(!path.with_extension("json.tmp").exists());
    }

    #[test]
    fn corrupt_settings_are_preserved() {
        let dir = crate::logging::tests::TempDir::new();
        let path = dir.0.join("settings.json");
        assert!(!load_from(&path).1);
        let broken = b"{broken JSON";
        std::fs::write(&path, broken).unwrap();
        let (s, existed) = load_from(&path);
        assert!(existed);
        assert_eq!(s.language, Settings::default().language);
        assert_eq!(std::fs::read(&path).unwrap(), broken);
        assert_eq!(
            std::fs::read(path.with_extension("json.bad")).unwrap(),
            broken
        );
    }
}
