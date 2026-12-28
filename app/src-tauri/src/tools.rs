//! Manages the external tools the app drives: yt-dlp (extraction/download),
//! ffmpeg (merging video+audio, audio conversion) and a JavaScript runtime
//! (Deno; yt-dlp needs one for full YouTube support).
//!
//! Tools live in the app's local data dir (`bin/`). A copy already on PATH is
//! used when present so we don't download what the user already has.

use futures_util::StreamExt;
use serde::Serialize;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Emitter, Manager};

const YTDLP_URL: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe";
const FFMPEG_URL: &str =
    "https://github.com/yt-dlp/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-win64-gpl.zip";
const DENO_URL: &str =
    "https://github.com/denoland/deno/releases/latest/download/deno-x86_64-pc-windows-msvc.zip";

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Serialize, Default)]
pub struct ToolPaths {
    pub ytdlp: Option<PathBuf>,
    pub ffmpeg: Option<PathBuf>,
    /// (runtime name for `--js-runtimes`, path)
    pub js_runtime: Option<(String, PathBuf)>,
}

impl ToolPaths {
    pub fn ready(&self) -> bool {
        self.ytdlp.is_some() && self.ffmpeg.is_some()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ToolsStatus {
    pub ready: bool,
    pub ytdlp: Option<String>,
    pub ytdlp_version: Option<String>,
    pub ytdlp_managed: bool,
    pub ffmpeg: Option<String>,
    pub js_runtime: Option<String>,
    pub bin_dir: String,
}

#[derive(Debug, Clone, Serialize)]
struct Progress<'a> {
    tool: &'a str,
    stage: &'a str,
    downloaded: u64,
    total: u64,
    message: String,
}

pub fn bin_dir(app: &AppHandle) -> PathBuf {
    app.path()
        .app_local_data_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("bin")
}

fn on_path(name: &str) -> Option<PathBuf> {
    which::which(name).ok()
}

pub fn resolve(app: &AppHandle) -> ToolPaths {
    let bin = bin_dir(app);
    let managed = |f: &str| {
        let p = bin.join(f);
        p.is_file().then_some(p)
    };
    let ytdlp = managed("yt-dlp.exe").or_else(|| on_path("yt-dlp"));
    let ffmpeg = managed("ffmpeg.exe").or_else(|| on_path("ffmpeg"));
    let js_runtime = managed("deno.exe")
        .or_else(|| on_path("deno"))
        .map(|p| ("deno".to_string(), p))
        .or_else(|| on_path("node").map(|p| ("node".to_string(), p)));
    ToolPaths { ytdlp, ffmpeg, js_runtime }
}

pub fn ytdlp_version(path: &Path) -> Option<String> {
    let mut cmd = std::process::Command::new(path);
    cmd.arg("--version");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd.output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

pub fn status(app: &AppHandle) -> ToolsStatus {
    let t = resolve(app);
    let bin = bin_dir(app);
    ToolsStatus {
        ready: t.ready(),
        ytdlp_version: t.ytdlp.as_deref().and_then(ytdlp_version),
        ytdlp_managed: t.ytdlp.as_ref().is_some_and(|p| p.starts_with(&bin)),
        ytdlp: t.ytdlp.map(|p| p.to_string_lossy().into_owned()),
        ffmpeg: t.ffmpeg.map(|p| p.to_string_lossy().into_owned()),
        js_runtime: t
            .js_runtime
            .map(|(n, p)| format!("{n} ({})", p.to_string_lossy())),
        bin_dir: bin.to_string_lossy().into_owned(),
    }
}

fn emit(app: &AppHandle, tool: &str, stage: &str, downloaded: u64, total: u64, message: impl Into<String>) {
    let _ = app.emit(
        "tools-progress",
        Progress { tool, stage, downloaded, total, message: message.into() },
    );
}

async fn download_to(app: &AppHandle, tool: &str, url: &str, dest: &Path) -> Result<(), String> {
    let client = reqwest::Client::builder()
        .user_agent(concat!("DownloaderHub/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .get(url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| format!("{tool}: {e}"))?;
    let total = resp.content_length().unwrap_or(0);
    let tmp = dest.with_extension("part");
    let mut file = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
    let mut stream = resp.bytes_stream();
    let mut done: u64 = 0;
    let mut last_emit = 0u64;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| format!("{tool}: {e}"))?;
        file.write_all(&chunk).map_err(|e| e.to_string())?;
        done += chunk.len() as u64;
        if done - last_emit > 512 * 1024 || done == total {
            last_emit = done;
            emit(app, tool, "download", done, total, "");
        }
    }
    file.flush().map_err(|e| e.to_string())?;
    drop(file);
    std::fs::rename(&tmp, dest).map_err(|e| e.to_string())
}

/// Copies the zip entries whose file name is in `wanted` into `out_dir`.
fn extract(zip_path: &Path, wanted: &[&str], out_dir: &Path) -> Result<(), String> {
    let f = std::fs::File::open(zip_path).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(f).map_err(|e| e.to_string())?;
    let mut found = 0;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
        let name = entry
            .enclosed_name()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
        let Some(name) = name else { continue };
        if entry.is_file() && wanted.contains(&name.as_str()) {
            let mut buf = Vec::with_capacity(entry.size() as usize);
            entry.read_to_end(&mut buf).map_err(|e| e.to_string())?;
            std::fs::write(out_dir.join(&name), buf).map_err(|e| e.to_string())?;
            found += 1;
        }
    }
    if found == 0 {
        return Err(format!("{} did not contain {:?}", zip_path.display(), wanted));
    }
    Ok(())
}

/// Downloads whatever is missing. Safe to call repeatedly.
pub async fn ensure(app: &AppHandle) -> Result<ToolsStatus, String> {
    let bin = bin_dir(app);
    std::fs::create_dir_all(&bin).map_err(|e| e.to_string())?;
    let t = resolve(app);

    if t.ytdlp.is_none() {
        emit(app, "yt-dlp", "start", 0, 0, "");
        download_to(app, "yt-dlp", YTDLP_URL, &bin.join("yt-dlp.exe")).await.inspect_err(|e| {
            emit(app, "yt-dlp", "error", 0, 0, e.clone());
        })?;
        emit(app, "yt-dlp", "done", 0, 0, "");
    }
    if t.ffmpeg.is_none() {
        emit(app, "ffmpeg", "start", 0, 0, "");
        let zip = bin.join("ffmpeg.zip");
        let r = async {
            download_to(app, "ffmpeg", FFMPEG_URL, &zip).await?;
            emit(app, "ffmpeg", "extract", 0, 0, "");
            extract(&zip, &["ffmpeg.exe", "ffprobe.exe"], &bin)
        }
        .await;
        let _ = std::fs::remove_file(&zip);
        r.inspect_err(|e| emit(app, "ffmpeg", "error", 0, 0, e.clone()))?;
        emit(app, "ffmpeg", "done", 0, 0, "");
    }
    if t.js_runtime.is_none() {
        emit(app, "deno", "start", 0, 0, "");
        let zip = bin.join("deno.zip");
        let r = async {
            download_to(app, "deno", DENO_URL, &zip).await?;
            emit(app, "deno", "extract", 0, 0, "");
            extract(&zip, &["deno.exe"], &bin)
        }
        .await;
        let _ = std::fs::remove_file(&zip);
        // Deno is optional (only improves YouTube), so don't fail setup on it.
        match r {
            Ok(()) => emit(app, "deno", "done", 0, 0, ""),
            Err(e) => emit(app, "deno", "error", 0, 0, e),
        }
    }
    Ok(status(app))
}

/// Runs `yt-dlp -U` for the managed copy. Returns yt-dlp's last output line.
pub async fn update_ytdlp(app: &AppHandle) -> Result<String, String> {
    let path = bin_dir(app).join("yt-dlp.exe");
    if !path.is_file() {
        return Err("yt-dlp is not managed by the app (found on PATH); update it the way you installed it.".into());
    }
    let mut cmd = tokio::process::Command::new(&path);
    cmd.arg("-U");
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let out = cmd.output().await.map_err(|e| e.to_string())?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let last = text.lines().rfind(|l| !l.trim().is_empty()).unwrap_or("").to_string();
    if out.status.success() {
        Ok(last)
    } else {
        Err(last)
    }
}

/// yt-dlp plugin pack shipped inside the exe (Douyin without cookies,
/// Kuaishou, Bilibili 412 fallback). Source: `plugins/dlh/...`.
const CHINA_PLUGIN: &str = include_str!("../plugins/dlh/yt_dlp_plugins/extractor/dlh_china.py");

/// Folder to pass to `--plugin-dirs`; writes the plugin pack when it changed.
pub fn plugins_dir(app: &AppHandle) -> Option<PathBuf> {
    let root = app.path().app_local_data_dir().ok()?.join("plugins");
    let file = root.join("dlh").join("yt_dlp_plugins").join("extractor").join("dlh_china.py");
    if std::fs::read_to_string(&file).ok().as_deref() != Some(CHINA_PLUGIN) {
        std::fs::create_dir_all(file.parent()?).ok()?;
        std::fs::write(&file, CHINA_PLUGIN).ok()?;
    }
    Some(root)
}
