//! Manages the external tools the app drives: yt-dlp (extraction/download),
//! ffmpeg (merging video+audio, audio conversion) and a JavaScript runtime
//! (Deno; yt-dlp needs one for full YouTube support).
//!
//! Tools live in the app's local data dir (`bin/`). A copy already on PATH is
//! used when present so we don't download what the user already has.

use serde::Serialize;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

const YTDLP_URL: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_win.zip";
const YTDLP_SUMS: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download/SHA2-256SUMS";
/// The onedir build cannot `-U` itself ("Auto-update is not supported for
/// unpackaged executables"), so updates compare with the latest release tag
/// and reinstall the folder.
const YTDLP_LATEST_API: &str = "https://api.github.com/repos/yt-dlp/yt-dlp/releases/latest";
const FFMPEG_URL: &str =
    "https://github.com/yt-dlp/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-win64-gpl.zip";
const DENO_URL: &str =
    "https://github.com/denoland/deno/releases/latest/download/deno-x86_64-pc-windows-msvc.zip";
const FFMPEG_SUMS: &str =
    "https://github.com/yt-dlp/FFmpeg-Builds/releases/download/latest/checksums.sha256";
const DENO_SUMS: &str =
    "https://github.com/denoland/deno/releases/latest/download/deno-x86_64-pc-windows-msvc.zip.sha256sum";

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

// Fixed staging names must not be shared by simultaneous setup/update calls.
static TOOL_INSTALL_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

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
    let ytdlp = managed("yt-dlp/yt-dlp.exe")
        .or_else(|| managed("yt-dlp.exe"))
        .or_else(|| on_path("yt-dlp"));
    let ffmpeg = managed("ffmpeg.exe").or_else(|| on_path("ffmpeg"));
    let js_runtime = managed("deno.exe")
        .or_else(|| on_path("deno"))
        .map(|p| ("deno".to_string(), p))
        .or_else(|| on_path("node").map(|p| ("node".to_string(), p)));
    ToolPaths {
        ytdlp,
        ffmpeg,
        js_runtime,
    }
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

fn emit(
    app: &AppHandle,
    tool: &str,
    stage: &str,
    downloaded: u64,
    total: u64,
    message: impl Into<String>,
) {
    let _ = app.emit(
        "tools-progress",
        Progress {
            tool,
            stage,
            downloaded,
            total,
            message: message.into(),
        },
    );
}

/// Accept GNU sums, a bare digest, and Deno's PowerShell Get-FileHash output.
fn parse_sums(text: &str, filename: &str) -> Option<String> {
    let text = text.trim().trim_start_matches('\u{feff}');
    let valid = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
    if valid(text) {
        return Some(text.to_ascii_lowercase());
    }
    for line in text.lines() {
        let line = line.trim();
        if let Some(pos) = line.find(char::is_whitespace) {
            let (hash, name) = line.split_at(pos);
            if valid(hash) && name.trim_start().trim_start_matches('*') == filename {
                return Some(hash.to_ascii_lowercase());
            }
        }
    }
    let field = |key: &str| {
        text.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            (name.trim() == key).then(|| value.trim())
        })
    };
    let hash = field("Hash")?;
    let path = field("Path")?;
    (field("Algorithm")? == "SHA256"
        && valid(hash)
        && path.rsplit(['/', '\\']).next() == Some(filename))
    .then(|| hash.to_ascii_lowercase())
}

#[derive(Debug)]
struct DownloadError {
    message: String,
    retry: bool,
}

impl DownloadError {
    fn network(e: reqwest::Error) -> Self {
        let retry = e.status().is_none_or(|s| s.is_server_error());
        Self {
            message: e.to_string(),
            retry,
        }
    }

    fn permanent(message: impl ToString) -> Self {
        Self {
            message: message.to_string(),
            retry: false,
        }
    }
}

async fn get(client: &reqwest::Client, url: &str) -> Result<reqwest::Response, DownloadError> {
    client
        .get(url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(DownloadError::network)
}

fn download_progress(app: Option<&AppHandle>, tool: &str, stage: &str, done: u64, total: u64) {
    if let Some(app) = app {
        emit(app, tool, stage, done, total, "");
    }
}

async fn download_attempt(
    client: &reqwest::Client,
    app: Option<&AppHandle>,
    tool: &str,
    url: &str,
    sums_url: &str,
    tmp: &Path,
) -> Result<(), DownloadError> {
    let filename = url.rsplit('/').next().unwrap_or("");
    let mut sums_resp = get(client, sums_url).await?;
    let mut sums = Vec::new();
    while let Some(chunk) = sums_resp.chunk().await.map_err(DownloadError::network)? {
        // Checksum manifests are small; never buffer an unbounded response.
        if sums.len() + chunk.len() > 1024 * 1024 {
            return Err(DownloadError::permanent("checksum manifest too large"));
        }
        sums.extend_from_slice(&chunk);
    }
    let expected = parse_sums(&String::from_utf8_lossy(&sums), filename)
        .ok_or_else(|| DownloadError::permanent(format!("missing SHA-256 for {filename}")))?;
    let mut resp = get(client, url).await?;
    let total = resp.content_length().unwrap_or(0);
    let mut file = std::fs::File::create(tmp).map_err(DownloadError::permanent)?;
    let mut hash = Sha256::new();
    let mut done = 0u64;
    let mut last_emit = 0u64;
    while let Some(chunk) = resp.chunk().await.map_err(DownloadError::network)? {
        file.write_all(&chunk).map_err(DownloadError::permanent)?;
        hash.update(&chunk);
        done += chunk.len() as u64;
        if done - last_emit > 512 * 1024 || done == total {
            last_emit = done;
            download_progress(app, tool, "download", done, total);
        }
    }
    download_progress(app, tool, "verify", done, total);
    let actual: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if actual != expected {
        return Err(DownloadError::permanent(format!(
            "checksum mismatch for {tool}"
        )));
    }
    file.flush().map_err(DownloadError::permanent)
}

async fn download_to(
    app: Option<&AppHandle>,
    tool: &str,
    url: &str,
    sums_url: &str,
    dest: &Path,
) -> Result<(), String> {
    let client = reqwest::Client::builder()
        .user_agent(concat!("DownloaderHub/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?;
    let tmp = dest.with_extension("part");
    for attempt in 0..3 {
        let result = download_attempt(&client, app, tool, url, sums_url, &tmp).await;
        match result {
            Ok(()) => {
                let result = std::fs::rename(&tmp, dest).map_err(|e| e.to_string());
                if result.is_err() {
                    let _ = std::fs::remove_file(&tmp);
                }
                return result;
            }
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                if !e.retry || attempt == 2 {
                    return Err(format!("{tool}: {}", e.message));
                }
                tokio::time::sleep(Duration::from_secs([2, 5][attempt])).await;
            }
        }
    }
    unreachable!()
}

/// Preserve the entire onedir tree. Only publish a complete, validated staging directory.
fn install_ytdlp(
    zip_path: &Path,
    bin: &Path,
    validate: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<(), String> {
    let staging = bin.join("yt-dlp.new");
    let result = (|| {
        if staging.exists() {
            std::fs::remove_dir_all(&staging).map_err(|e| e.to_string())?;
        }
        std::fs::create_dir(&staging).map_err(|e| e.to_string())?;
        let f = std::fs::File::open(zip_path).map_err(|e| e.to_string())?;
        let mut zip = zip::ZipArchive::new(f).map_err(|e| e.to_string())?;
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
            let relative = entry
                .enclosed_name()
                .ok_or_else(|| "unsafe ZIP path".to_string())?;
            if entry.is_symlink() {
                return Err("ZIP symlinks are not allowed".into());
            }
            let out = staging.join(relative);
            if entry.is_dir() {
                std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            } else {
                if let Some(parent) = out.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                let mut file = std::fs::File::create(out).map_err(|e| e.to_string())?;
                std::io::copy(&mut entry, &mut file).map_err(|e| e.to_string())?;
            }
        }
        let exe = staging.join("yt-dlp.exe");
        if !exe.is_file() {
            return Err("yt-dlp archive did not contain yt-dlp.exe".into());
        }
        validate(&exe)?;
        swap_in(&staging, &bin.join("yt-dlp"))
    })();
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    result
}

/// Replaces `target` with `staging`. The old folder is moved aside first and
/// put back if the new one cannot take its place (files in use).
fn swap_in(staging: &Path, target: &Path) -> Result<(), String> {
    let old = target.with_extension("old");
    if old.exists() {
        std::fs::remove_dir_all(&old).map_err(|e| format!("cannot remove {}: {e}", old.display()))?;
    }
    let had_old = target.exists();
    if had_old {
        std::fs::rename(target, &old).map_err(|e| format!("yt-dlp is in use, try again when downloads finish ({e})"))?;
    }
    if let Err(e) = std::fs::rename(staging, target) {
        if had_old {
            let _ = std::fs::rename(&old, target);
        }
        return Err(e.to_string());
    }
    if had_old {
        let _ = std::fs::remove_dir_all(&old);
    }
    Ok(())
}

/// Tag of the latest yt-dlp release, e.g. "2026.12.12".
async fn latest_ytdlp_tag() -> Result<String, String> {
    let client = reqwest::Client::builder()
        .user_agent(concat!("DownloaderHub/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?;
    let text = get(&client, YTDLP_LATEST_API).await.map_err(|e| e.message)?.text().await.map_err(|e| e.to_string())?;
    let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    v.get("tag_name")
        .and_then(|t| t.as_str())
        .map(str::to_string)
        .ok_or_else(|| "no tag_name in the latest yt-dlp release".into())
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
        return Err(format!(
            "{} did not contain {:?}",
            zip_path.display(),
            wanted
        ));
    }
    Ok(())
}

/// Downloads whatever is missing. Safe to call repeatedly.
pub async fn ensure(app: &AppHandle) -> Result<ToolsStatus, String> {
    let _guard = TOOL_INSTALL_LOCK.lock().await;
    let bin = bin_dir(app);
    std::fs::create_dir_all(&bin).map_err(|e| e.to_string())?;
    let t = resolve(app);

    let legacy = bin.join("yt-dlp.exe");
    let migrate = legacy.is_file() && !bin.join("yt-dlp/yt-dlp.exe").is_file();
    if t.ytdlp.is_none() || migrate {
        emit(app, "yt-dlp", "start", 0, 0, "");
        let zip = bin.join("yt-dlp.zip");
        let result: Result<(), String> = async {
            download_to(Some(app), "yt-dlp", YTDLP_URL, YTDLP_SUMS, &zip).await?;
            emit(app, "yt-dlp", "extract", 0, 0, "");
            install_ytdlp(&zip, &bin, |exe| {
                ytdlp_version(exe)
                    .map(|_| ())
                    .ok_or_else(|| "yt-dlp --version failed".into())
            })?;
            if migrate && ytdlp_version(&bin.join("yt-dlp/yt-dlp.exe")).is_none() {
                let _ = std::fs::remove_dir_all(bin.join("yt-dlp"));
                return Err("installed yt-dlp --version failed".into());
            }
            Ok(())
        }
        .await;
        let _ = std::fs::remove_file(&zip);
        match result {
            Ok(()) => {
                if migrate {
                    let _ = std::fs::remove_file(&legacy);
                }
                emit(app, "yt-dlp", "done", 0, 0, "");
            }
            Err(e) => {
                emit(app, "yt-dlp", "error", 0, 0, e.clone());
                // A failed migration must never make an existing setup unusable.
                if !migrate {
                    return Err(e);
                }
            }
        }
    }
    if t.ffmpeg.is_none() {
        emit(app, "ffmpeg", "start", 0, 0, "");
        let zip = bin.join("ffmpeg.zip");
        let r = async {
            download_to(Some(app), "ffmpeg", FFMPEG_URL, FFMPEG_SUMS, &zip).await?;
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
            download_to(Some(app), "deno", DENO_URL, DENO_SUMS, &zip).await?;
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
    let _guard = TOOL_INSTALL_LOCK.lock().await;
    let bin = bin_dir(app);
    let onedir = bin.join("yt-dlp/yt-dlp.exe");
    if onedir.is_file() {
        let exe = onedir.clone();
        let current = tokio::task::spawn_blocking(move || ytdlp_version(&exe)).await.ok().flatten();
        let latest = latest_ytdlp_tag().await?;
        if current.as_deref() == Some(latest.as_str()) {
            return Ok(format!("yt-dlp is up to date ({latest})"));
        }
        let zip = bin.join("yt-dlp.zip");
        let r = async {
            download_to(Some(app), "yt-dlp", YTDLP_URL, YTDLP_SUMS, &zip).await?;
            install_ytdlp(&zip, &bin, |exe| {
                ytdlp_version(exe).map(|_| ()).ok_or_else(|| "yt-dlp --version failed".into())
            })
        }
        .await;
        let _ = std::fs::remove_file(&zip);
        r?;
        return Ok(format!(
            "Updated yt-dlp {} to {latest}",
            current.unwrap_or_else(|| "?".into())
        ));
    }
    let path = if onedir.is_file() {
        onedir
    } else {
        bin.join("yt-dlp.exe")
    };
    if !path.is_file() {
        return Err(
            "yt-dlp is not managed by the app (found on PATH); update it the way you installed it."
                .into(),
        );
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
    let last = text
        .lines()
        .rfind(|l| !l.trim().is_empty())
        .unwrap_or("")
        .to_string();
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
    let file = root
        .join("dlh")
        .join("yt_dlp_plugins")
        .join("extractor")
        .join("dlh_china.py");
    if std::fs::read_to_string(&file).ok().as_deref() != Some(CHINA_PLUGIN) {
        std::fs::create_dir_all(file.parent()?).ok()?;
        std::fs::write(&file, CHINA_PLUGIN).ok()?;
    }
    Some(root)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "dlh-tools-{}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
                NEXT.fetch_add(1, Ordering::Relaxed),
            ));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn archive(&self, entries: &[(&str, &[u8])]) -> PathBuf {
            let path = self.0.join("test.zip");
            let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
            for (name, bytes) in entries {
                zip.start_file(*name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                zip.write_all(bytes).unwrap();
            }
            zip.finish().unwrap();
            path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn parse_checksum_formats() {
        let hash = "a".repeat(64);
        for sums in [
            format!("{hash}  yt-dlp_win.zip\r\n"),
            format!("{hash} *yt-dlp_win.zip\n"),
            format!("\u{feff}{hash}\r\n"),
            format!("  {}  ", hash.to_uppercase()),
            format!("{}  other.zip\n{hash}  yt-dlp_win.zip", "b".repeat(64)),
        ] {
            assert_eq!(parse_sums(&sums, "yt-dlp_win.zip"), Some(hash.clone()));
        }
        let deno = "deno-x86_64-pc-windows-msvc.zip";
        let sums = format!("\r\nAlgorithm : SHA256\r\nHash      : {}\r\nPath      : C:\\a\\deno\\target\\release\\{deno}\r\n", hash.to_uppercase());
        assert_eq!(parse_sums(&sums, deno), Some(hash));
        assert_eq!(parse_sums(&sums, "other.zip"), None);
        assert_eq!(parse_sums(&sums.replace("SHA256", "SHA512"), deno), None);
    }

    #[test]
    fn reject_invalid_or_wrong_checksum() {
        for sums in [
            String::new(),
            "a".repeat(63),
            "a".repeat(65),
            "g".repeat(64),
            format!("{}  other.zip", "a".repeat(64)),
            format!("{}  dir/yt-dlp_win.zip", "a".repeat(64)),
            format!("{} extra", "a".repeat(64)),
        ] {
            assert_eq!(parse_sums(&sums, "yt-dlp_win.zip"), None);
        }
    }

    #[test]
    fn onedir_stages_entire_tree_before_publish() {
        let tmp = TempDir::new();
        let zip = tmp.archive(&[
            ("yt-dlp.exe", b"exe"),
            ("_internal/python.dll", b"python"),
            ("_internal/pkg/data/file.dat", b"data"),
            ("README.txt", b"readme"),
        ]);
        install_ytdlp(&zip, &tmp.0, |exe| {
            assert_eq!(exe, tmp.0.join("yt-dlp.new/yt-dlp.exe"));
            assert!(!tmp.0.join("yt-dlp").exists());
            assert_eq!(
                std::fs::read(tmp.0.join("yt-dlp.new/_internal/pkg/data/file.dat")).unwrap(),
                b"data"
            );
            Ok(())
        })
        .unwrap();
        assert!(!tmp.0.join("yt-dlp.new").exists());
        assert_eq!(
            std::fs::read(tmp.0.join("yt-dlp/yt-dlp.exe")).unwrap(),
            b"exe"
        );
        assert_eq!(
            std::fs::read(tmp.0.join("yt-dlp/_internal/python.dll")).unwrap(),
            b"python"
        );
        assert_eq!(
            std::fs::read(tmp.0.join("yt-dlp/README.txt")).unwrap(),
            b"readme"
        );
    }

    #[test]
    fn onedir_failure_keeps_legacy_and_cleans_staging() {
        let tmp = TempDir::new();
        std::fs::write(tmp.0.join("yt-dlp.exe"), b"legacy").unwrap();
        let zip = tmp.archive(&[("yt-dlp.exe", b"bad exe")]);
        assert!(install_ytdlp(&zip, &tmp.0, |_| Err("version failed".into())).is_err());
        assert!(!tmp.0.join("yt-dlp.new").exists());
        assert!(!tmp.0.join("yt-dlp").exists());
        assert_eq!(std::fs::read(tmp.0.join("yt-dlp.exe")).unwrap(), b"legacy");
        let zip = tmp.archive(&[("_internal/file", b"missing exe")]);
        assert!(install_ytdlp(&zip, &tmp.0, |_| Ok(())).is_err());
        assert!(!tmp.0.join("yt-dlp.new").exists());
    }

    #[test]
    fn swap_replaces_existing_folder() {
        let base = std::env::temp_dir().join(format!("dlh-swap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (target, staging) = (base.join("yt-dlp"), base.join("yt-dlp.new"));
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("yt-dlp.exe"), b"old").unwrap();
        std::fs::create_dir_all(staging.join("_internal")).unwrap();
        std::fs::write(staging.join("yt-dlp.exe"), b"new").unwrap();
        super::swap_in(&staging, &target).unwrap();
        assert_eq!(std::fs::read(target.join("yt-dlp.exe")).unwrap(), b"new");
        assert!(target.join("_internal").is_dir());
        assert!(!staging.exists() && !base.join("yt-dlp.old").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn onedir_rejects_zip_slip() {
        let tmp = TempDir::new();
        let bin = tmp.0.join("bin");
        std::fs::create_dir(&bin).unwrap();
        for path in [
            "../escape.txt",
            "_internal/../../escape.txt",
            "/escape.txt",
            "C:/escape.txt",
        ] {
            let zip = tmp.archive(&[("yt-dlp.exe", b"exe"), (path, b"evil")]);
            assert!(install_ytdlp(&zip, &bin, |_| Ok(())).is_err(), "{path}");
            assert!(!bin.join("yt-dlp.new").exists());
            assert!(!bin.join("yt-dlp").exists());
            assert!(!bin.join("escape.txt").exists());
            assert!(!tmp.0.join("escape.txt").exists());
        }
    }

    /// A short-lived local server: record requests without external networking.
    fn serve(responses: Vec<(u16, String)>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let server = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for (status, body) in responses {
                let deadline = std::time::Instant::now() + Duration::from_secs(15);
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            assert!(std::time::Instant::now() < deadline, "missing request");
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        Err(e) => panic!("{e}"),
                    }
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut request = Vec::new();
                let mut byte = [0];
                while !request.ends_with(b"\r\n\r\n") {
                    stream.read_exact(&mut byte).unwrap();
                    request.push(byte[0]);
                }
                requests.push(String::from_utf8(request).unwrap());
                write!(stream, "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
            requests
        });
        (url, server)
    }

    #[tokio::test]
    async fn download_retries_5xx_then_verifies_before_publish() {
        let tmp = TempDir::new();
        let dest = tmp.0.join("tool.zip");
        let digest: String = Sha256::digest(b"verified payload")
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let (url, server) = serve(vec![
            (500, "temporary".into()),
            (503, "temporary".into()),
            (200, format!("{digest} *tool.zip\n")),
            (200, "verified payload".into()),
        ]);
        download_to(
            None,
            "test",
            &format!("{url}/tool.zip"),
            &format!("{url}/sums"),
            &dest,
        )
        .await
        .unwrap();
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 4);
        assert!(requests[..3].iter().all(|r| r.starts_with("GET /sums ")));
        assert!(requests[3].starts_with("GET /tool.zip "));
        assert_eq!(std::fs::read(dest).unwrap(), b"verified payload");
        assert!(!tmp.0.join("tool.part").exists());
    }

    #[tokio::test]
    async fn download_4xx_and_mismatch_never_publish() {
        let tmp = TempDir::new();
        let dest = tmp.0.join("tool.zip");
        std::fs::write(&dest, b"previous verified file").unwrap();
        for responses in [
            vec![(404, "missing checksum".into())],
            vec![(200, "a".repeat(64)), (200, "corrupt payload".into())],
        ] {
            let mismatch = responses.len() == 2;
            let (url, server) = serve(responses);
            let error = download_to(
                None,
                "test",
                &format!("{url}/tool.zip"),
                &format!("{url}/sums"),
                &dest,
            )
            .await
            .unwrap_err();
            if mismatch {
                assert!(error.contains("checksum mismatch for test"), "{error}");
            } else {
                assert!(error.contains("404"), "{error}");
            }
            assert_eq!(server.join().unwrap().len(), if mismatch { 2 } else { 1 });
            assert_eq!(std::fs::read(&dest).unwrap(), b"previous verified file");
            assert!(!tmp.0.join("tool.part").exists());
        }
    }

    #[tokio::test]
    #[ignore = "downloads the official yt-dlp onedir and checks SHA-256; needs network"]
    async fn real_ytdlp_download() {
        let tmp = TempDir::new();
        let zip = tmp.0.join("yt-dlp.zip");
        download_to(None, "yt-dlp", YTDLP_URL, YTDLP_SUMS, &zip)
            .await
            .unwrap();
        install_ytdlp(&zip, &tmp.0, |exe| {
            #[cfg(windows)]
            assert!(
                ytdlp_version(exe).is_some(),
                "staged yt-dlp --version failed"
            );
            #[cfg(not(windows))]
            assert!(exe.is_file());
            Ok(())
        })
        .unwrap();
        assert!(tmp.0.join("yt-dlp/_internal").is_dir());
        #[cfg(windows)]
        println!(
            "SHA-256 verified; installed yt-dlp version: {}",
            ytdlp_version(&tmp.0.join("yt-dlp/yt-dlp.exe")).unwrap()
        );
    }
}
