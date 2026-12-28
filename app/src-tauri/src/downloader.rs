//! Runs yt-dlp: probing a link for its info/qualities, and downloading with
//! live progress events sent to the UI.

use crate::settings::Settings;
use crate::tools::{self, ToolPaths};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::process::Stdio;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::{AsyncBufReadExt, BufReader};

/// Running downloads: job id -> process id (and cancelled flag).
#[derive(Default)]
pub struct Jobs(pub Mutex<HashMap<String, (u32, bool)>>);

#[derive(Debug, Serialize)]
pub struct Info {
    pub kind: String,
    pub id: String,
    pub title: String,
    pub thumbnail: Option<String>,
    pub uploader: Option<String>,
    pub duration: Option<f64>,
    pub site: String,
    pub url: String,
    /// Available resolutions (short side, e.g. 1080), highest first.
    pub resolutions: Vec<u32>,
    /// Approximate size in bytes per resolution (video + best audio).
    pub sizes: BTreeMap<u32, u64>,
    pub audio_size: Option<u64>,
    pub has_video: bool,
    pub has_audio: bool,
    pub entries: usize,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct JobEvent {
    pub id: String,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub percent: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speed: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eta: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub downloaded: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stream: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub index: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

fn base_command(t: &ToolPaths) -> Result<tokio::process::Command, String> {
    let ytdlp = t
        .ytdlp
        .as_ref()
        .ok_or("yt-dlp is not installed yet. Open Settings → Tools and run setup.")?;
    let mut cmd = tokio::process::Command::new(ytdlp);
    cmd.env("PYTHONIOENCODING", "utf-8")
        .env("PYTHONUTF8", "1")
        .args(["--encoding", "utf-8", "--color", "never", "--ignore-config"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some((name, path)) = &t.js_runtime {
        cmd.arg("--js-runtimes")
            .arg(format!("{name}:{}", path.to_string_lossy()));
    }
    if let Some(ff) = &t.ffmpeg {
        cmd.arg("--ffmpeg-location").arg(ff);
    }
    #[cfg(windows)]
    cmd.creation_flags(tools::CREATE_NO_WINDOW);
    Ok(cmd)
}

fn last_error(stderr: &str) -> String {
    stderr
        .lines()
        .rev()
        .find(|l| l.starts_with("ERROR:"))
        .or_else(|| stderr.lines().rev().find(|l| !l.trim().is_empty()))
        .unwrap_or("yt-dlp failed")
        .trim_start_matches("ERROR:")
        .trim()
        .to_string()
}

fn num(v: &Value) -> Option<f64> {
    v.as_f64()
}

/// Short side of a format, which is what "1080p" means for portrait videos too.
fn short_side(f: &Value) -> Option<u32> {
    let w = f.get("width").and_then(num);
    let h = f.get("height").and_then(num);
    match (w, h) {
        (Some(w), Some(h)) => Some(w.min(h) as u32),
        (None, Some(h)) => Some(h as u32),
        _ => None,
    }
}

fn size_of(f: &Value) -> Option<u64> {
    f.get("filesize")
        .and_then(num)
        .or_else(|| f.get("filesize_approx").and_then(num))
        .map(|s| s as u64)
}

pub async fn probe(app: &AppHandle, url: &str) -> Result<Info, String> {
    let t = tools::resolve(app);
    let mut cmd = base_command(&t)?;
    cmd.args(["-J", "--flat-playlist", "--no-playlist", "--extractor-retries", "3", "--", url]);
    let out = cmd.output().await.map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(last_error(&String::from_utf8_lossy(&out.stderr)));
    }
    let v: Value = serde_json::from_slice(&out.stdout).map_err(|e| format!("Bad yt-dlp output: {e}"))?;
    let s = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_string);

    let kind = s("_type").unwrap_or_else(|| "video".into());
    let thumbnail = s("thumbnail").or_else(|| {
        v.get("thumbnails")
            .and_then(|t| t.as_array())
            .and_then(|a| a.last())
            .and_then(|t| t.get("url"))
            .and_then(|u| u.as_str())
            .map(str::to_string)
    });

    let formats = v.get("formats").and_then(|f| f.as_array()).cloned().unwrap_or_default();
    let is_video = |f: &Value| f.get("vcodec").and_then(|c| c.as_str()).is_some_and(|c| c != "none");
    let is_audio = |f: &Value| f.get("acodec").and_then(|c| c.as_str()).is_some_and(|c| c != "none");

    let best_audio = formats
        .iter()
        .filter(|f| is_audio(f) && !is_video(f))
        .filter_map(size_of)
        .max();
    let mut sizes: BTreeMap<u32, u64> = BTreeMap::new();
    for f in formats.iter().filter(|f| is_video(f)) {
        if let Some(r) = short_side(f) {
            let extra = if is_audio(f) { 0 } else { best_audio.unwrap_or(0) };
            let size = size_of(f).map(|s| s + extra).unwrap_or(0);
            let e = sizes.entry(r).or_insert(0);
            *e = (*e).max(size);
        }
    }
    let mut resolutions: Vec<u32> = sizes.keys().copied().collect();
    resolutions.sort_unstable_by(|a, b| b.cmp(a));
    sizes.retain(|_, s| *s > 0);

    let has_video = formats.iter().any(|f| is_video(f)) || (formats.is_empty() && kind == "video");
    let has_audio = formats.iter().any(|f| is_audio(f)) || formats.is_empty();

    Ok(Info {
        id: s("id").unwrap_or_default(),
        title: s("title").or_else(|| s("fulltitle")).unwrap_or_else(|| url.to_string()),
        thumbnail,
        uploader: s("uploader").or_else(|| s("channel")).or_else(|| s("uploader_id")),
        duration: v.get("duration").and_then(num),
        site: s("extractor_key").or_else(|| s("extractor")).unwrap_or_default(),
        url: s("webpage_url").unwrap_or_else(|| url.to_string()),
        entries: v.get("entries").and_then(|e| e.as_array()).map_or(0, |a| a.len()),
        kind,
        resolutions,
        sizes,
        audio_size: best_audio,
        has_video,
        has_audio,
    })
}

/// yt-dlp arguments for a quality choice.
pub fn format_args(quality: &str, prefer_h264: bool) -> Vec<String> {
    let v = |xs: &[&str]| xs.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    match quality {
        "audio-mp3" => v(&["-f", "ba/b", "-x", "--audio-format", "mp3", "--audio-quality", "0", "--embed-thumbnail"]),
        "audio-m4a" => v(&["-f", "ba[ext=m4a]/ba/b", "-x", "--audio-format", "m4a", "--embed-thumbnail"]),
        q => {
            let res = match q.parse::<u32>() {
                Ok(h) => format!("res:{h}"),
                Err(_) => "res".to_string(),
            };
            let sort = if prefer_h264 {
                format!("vcodec:h264,{res},acodec:aac,ext:mp4:m4a")
            } else {
                format!("{res},vcodec:h264,ext:mp4:m4a")
            };
            // Skip formats TikTok marks as watermarked; fall back to anything.
            let mut a = v(&[
                "-f",
                "bv*[format_note!*=?watermarked]+ba/b[format_note!*=?watermarked]/bv*+ba/b",
                "--merge-output-format",
                "mp4",
            ]);
            a.push("-S".into());
            a.push(sort);
            a
        }
    }
}

fn emit(app: &AppHandle, ev: JobEvent) {
    let _ = app.emit("job", ev);
}

fn parse_f(s: &str) -> Option<f64> {
    s.trim().parse::<f64>().ok()
}

pub async fn download(
    app: AppHandle,
    id: String,
    url: String,
    quality: String,
    playlist: bool,
    settings: Settings,
) -> Result<(), String> {
    let t = tools::resolve(&app);
    let mut cmd = base_command(&t)?;

    std::fs::create_dir_all(&settings.download_dir)
        .map_err(|e| format!("Cannot create download folder: {e}"))?;

    let site = if settings.folder_per_site { "%(extractor_key)s/" } else { "" };
    // Capped qualities get their own file name, so 720p and 1080p of the
    // same video don't collide (yt-dlp would skip as "already downloaded").
    let suffix = match quality.parse::<u32>() {
        Ok(h) => format!(" {h}p"),
        Err(_) => String::new(),
    };
    let template = if playlist {
        format!("{site}%(playlist_title,playlist_id).80B/%(playlist_index)03d - %(title).100B [%(id)s]{suffix}.%(ext)s")
    } else {
        format!("{site}%(title).120B [%(id)s]{suffix}.%(ext)s")
    };

    cmd.arg("-P")
        .arg(&settings.download_dir)
        .args(["-o", &template])
        .args(format_args(&quality, settings.prefer_h264))
        .args([
            if playlist { "--yes-playlist" } else { "--no-playlist" },
            "--newline",
            "--progress",
            "--no-mtime",
            "--embed-metadata",
            "--concurrent-fragments",
            "4",
            "--retries",
            "5",
            "--extractor-retries",
            "3",
            "--progress-template",
            "download:DLH_P|%(progress.status)s|%(progress.downloaded_bytes)s|%(progress.total_bytes)s|%(progress.total_bytes_estimate)s|%(progress.speed)s|%(progress.eta)s|%(info.vcodec)s|%(info.acodec)s",
            "--print",
            "before_dl:DLH_START|%(playlist_index|)s|%(playlist_count|)s|%(title)s",
            "--print",
            "post_process:DLH_PP",
            "--print",
            "after_move:DLH_FILE|%(filepath)s",
            "--",
            &url,
        ]);

    let mut child = cmd.spawn().map_err(|e| format!("Cannot start yt-dlp: {e}"))?;
    if let Some(pid) = child.id() {
        app.state::<Jobs>().0.lock().unwrap().insert(id.clone(), (pid, false));
    }
    emit(&app, JobEvent { id: id.clone(), kind: "queued".into(), ..Default::default() });

    let stderr = child.stderr.take().unwrap();
    let err_task = tokio::spawn(async move {
        let mut lines = BufReader::new(stderr).lines();
        let mut buf = String::new();
        while let Ok(Some(l)) = lines.next_line().await {
            buf.push_str(&l);
            buf.push('\n');
            if buf.len() > 64 * 1024 {
                buf.drain(..32 * 1024);
            }
        }
        buf
    });

    let stdout = child.stdout.take().unwrap();
    let mut lines = BufReader::new(stdout).lines();
    let mut files: Vec<String> = Vec::new();
    while let Ok(Some(line)) = lines.next_line().await {
        let line = line.trim_end();
        if let Some(rest) = line.strip_prefix("DLH_P|") {
            let p: Vec<&str> = rest.split('|').collect();
            if p.len() < 8 {
                continue;
            }
            let done = parse_f(p[1]);
            let total = parse_f(p[2]).or_else(|| parse_f(p[3]));
            let percent = match (done, total) {
                (Some(d), Some(t)) if t > 0.0 => Some((d / t * 100.0).min(100.0)),
                _ => None,
            };
            let stream = match (p[6] != "none" && p[6] != "NA", p[7] != "none" && p[7] != "NA") {
                (true, false) => "video",
                (false, true) => "audio",
                _ => "av",
            };
            emit(&app, JobEvent {
                id: id.clone(),
                kind: "progress".into(),
                percent,
                downloaded: done,
                total,
                speed: parse_f(p[4]),
                eta: parse_f(p[5]),
                stream: Some(stream.into()),
                ..Default::default()
            });
        } else if let Some(rest) = line.strip_prefix("DLH_START|") {
            let mut p = rest.splitn(3, '|');
            let index = p.next().and_then(|s| s.parse().ok());
            let count = p.next().and_then(|s| s.parse().ok());
            let title = p.next().map(str::to_string);
            emit(&app, JobEvent { id: id.clone(), kind: "start".into(), title, index, count, ..Default::default() });
        } else if line == "DLH_PP" {
            emit(&app, JobEvent { id: id.clone(), kind: "processing".into(), ..Default::default() });
        } else if let Some(file) = line.strip_prefix("DLH_FILE|") {
            files.push(file.to_string());
            emit(&app, JobEvent { id: id.clone(), kind: "file".into(), file: Some(file.into()), ..Default::default() });
        }
    }

    let status = child.wait().await.map_err(|e| e.to_string())?;
    let stderr = err_task.await.unwrap_or_default();
    let cancelled = app
        .state::<Jobs>()
        .0
        .lock()
        .unwrap()
        .remove(&id)
        .is_some_and(|(_, c)| c);

    let ev = if cancelled {
        JobEvent { id, kind: "cancelled".into(), ..Default::default() }
    } else if status.success() && !files.is_empty() {
        JobEvent { id, kind: "done".into(), file: files.last().cloned(), count: Some(files.len() as u32), ..Default::default() }
    } else {
        let mut msg = last_error(&stderr);
        if status.success() {
            msg = "Nothing was downloaded (already downloaded or no matching format).".into();
        }
        JobEvent { id, kind: "error".into(), message: Some(msg), ..Default::default() }
    };
    emit(&app, ev);
    Ok(())
}

pub fn cancel(app: &AppHandle, id: &str) -> Result<(), String> {
    let pid = {
        let state = app.state::<Jobs>();
        let mut jobs = state.0.lock().unwrap();
        match jobs.get_mut(id) {
            Some(entry) => {
                entry.1 = true;
                entry.0
            }
            None => return Ok(()),
        }
    };
    // yt-dlp.exe is a PyInstaller bundle that spawns a child, so kill the tree.
    let mut cmd = std::process::Command::new("taskkill");
    cmd.args(["/PID", &pid.to_string(), "/T", "/F"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(tools::CREATE_NO_WINDOW);
    }
    cmd.output().map_err(|e| e.to_string())?;
    Ok(())
}
