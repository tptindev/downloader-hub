//! Runs yt-dlp: probing a link for its info/qualities, and downloading with
//! live progress. Jobs live here (not in the UI) so the bridge and the MCP
//! server can start and follow them too.
//!
//! Jobs wait in a queue: at most `Settings::max_parallel` run at once, in the
//! order they were added. The list is saved to `jobs.json`, so unfinished
//! downloads come back (and resume their `.part` files) after a restart.
//! Network failures are retried with growing delays.

use crate::settings::Settings;
use crate::tools::{self, ToolPaths};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::process::Stdio;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::{AsyncBufReadExt, BufReader};

/// One download, as the UI, the bridge and MCP see it.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Job {
    pub id: String,
    pub url: String,
    pub quality: String,
    pub playlist: bool,
    pub title: Option<String>,
    /// Who started it: "app", "extension", "mcp".
    pub source: String,
    /// queued | progress | processing | done | error | cancelled
    pub status: String,
    pub percent: Option<f64>,
    pub speed: Option<f64>,
    pub eta: Option<f64>,
    pub downloaded: Option<f64>,
    pub total: Option<f64>,
    pub stream: Option<String>,
    pub index: Option<u32>,
    pub count: Option<u32>,
    /// Last finished file.
    pub file: Option<String>,
    pub files: Vec<String>,
    pub error: Option<String>,
    pub created: u64,
    pub finished: Option<u64>,
    /// `queued` and still waiting for a free slot (or for its retry time);
    /// false once it has a slot and yt-dlp is starting.
    pub waiting: bool,
    /// 1 for the first try, 2.. for automatic retries (up to `MAX_ATTEMPTS`).
    pub attempt: u32,
    /// Unix seconds when a retry may start.
    pub retry_at: Option<u64>,
    /// Kind of failure (`errors::classify`), for the UI and MCP to explain.
    pub error_code: Option<String>,
    /// yt-dlp was updated for this job after a "site changed" error.
    pub updated: bool,
}

impl Job {
    pub fn running(&self) -> bool {
        matches!(self.status.as_str(), "queued" | "progress" | "processing")
    }
}

#[derive(Default)]
pub struct JobsInner {
    list: Vec<Job>,
    /// Running process per job, and whether it was cancelled.
    procs: HashMap<String, (u32, bool)>,
    /// Jobs holding a download slot (from the moment they are picked until
    /// their final event).
    active: HashSet<String>,
    /// Cancel asked while a job had a slot but no process yet.
    cancel_asked: HashSet<String>,
    /// yt-dlp is being replaced: no job may start until it is done.
    updating: bool,
}

#[derive(Default)]
pub struct Jobs(pub Mutex<JobsInner>);

const KEEP_FINISHED: usize = 200;
/// First try plus three automatic retries.
pub const MAX_ATTEMPTS: u32 = 4;
/// Seconds before retry 1, 2, 3.
const RETRY_DELAYS: [u64; 3] = [5, 15, 45];

fn jobs_path(app: &AppHandle) -> Option<std::path::PathBuf> {
    Some(app.path().app_local_data_dir().ok()?.join("jobs.json"))
}

/// Writes the job list (atomically: temp file, then rename).
fn save_jobs(app: &AppHandle) {
    let Some(path) = jobs_path(app) else { return };
    let list = app.state::<Jobs>().0.lock().unwrap().list.clone();
    let Ok(text) = serde_json::to_vec(&list) else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

/// Jobs as saved: unfinished ones wait again, from their current attempt.
fn revive(mut list: Vec<Job>) -> Vec<Job> {
    for j in list.iter_mut().filter(|j| j.running()) {
        j.status = "queued".into();
        j.waiting = true;
        j.retry_at = None;
        j.percent = None;
        j.speed = None;
        j.eta = None;
        j.attempt = j.attempt.max(1);
    }
    list
}

/// Loads the saved jobs at startup and clears work folders no unfinished job
/// owns. Call `pump` once the tools are ready to start them.
pub fn restore(app: &AppHandle) {
    // Saved link info lives only for minutes: none of it outlives the app.
    if let Some(dir) = probe_dir(app) {
        let _ = std::fs::remove_dir_all(dir);
    }
    let saved: Vec<Job> = jobs_path(app)
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let list = revive(saved);
    let keep: HashSet<String> = list.iter().filter(|j| j.running()).map(|j| work_dir_name(&j.id)).collect();
    let root = app.state::<crate::AppState>().settings.lock().unwrap().download_dir.clone();
    if let Ok(rd) = std::fs::read_dir(&root) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with(WORK_PREFIX) && !keep.contains(&name) && e.path().is_dir() {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
    app.state::<Jobs>().0.lock().unwrap().list = list;
}

fn work_dir_name(id: &str) -> String {
    format!("{WORK_PREFIX}{id}")
}

/// Starts waiting jobs while there are free slots, oldest first.
pub fn pump(app: &AppHandle) {
    let max = app.state::<crate::AppState>().settings.lock().unwrap().max_parallel.clamp(1, 8) as usize;
    let t = now();
    let picked: Vec<Job> = {
        let state = app.state::<Jobs>();
        let mut inner = state.0.lock().unwrap();
        let free = if inner.updating { 0 } else { max.saturating_sub(inner.active.len()) };
        let ids: Vec<String> = inner
            .list
            .iter()
            .filter(|j| j.status == "queued" && j.waiting && j.retry_at.is_none_or(|r| r <= t))
            .filter(|j| !inner.active.contains(&j.id))
            .take(free)
            .map(|j| j.id.clone())
            .collect();
        let mut picked = Vec::new();
        for id in ids {
            inner.active.insert(id.clone());
            if let Some(j) = inner.list.iter_mut().find(|j| j.id == id) {
                j.waiting = false;
                j.retry_at = None;
                j.error = None;
                picked.push(j.clone());
            }
        }
        picked
    };
    for job in picked {
        crate::logging::info(format!("job {} start attempt={} quality={} source={} url={}", job.id, job.attempt, job.quality, job.source, job.url));
        let _ = app.emit("job", JobEvent { id: job.id.clone(), kind: "begin".into(), job: Some(job.clone()), ..Default::default() });
        let app2 = app.clone();
        tauri::async_runtime::spawn(run(app2, job.id));
    }
}

/// Runs one job in its slot, then retries it later or reports the end.
async fn run(app: AppHandle, id: String) {
    let settings: Settings = app.state::<crate::AppState>().settings.lock().unwrap().clone();
    let root = std::path::PathBuf::from(&settings.download_dir);
    let finish = match download(app.clone(), id.clone(), settings).await {
        Ok(f) => f,
        Err(e) => Finish { ev: JobEvent { id: id.clone(), kind: "error".into(), message: Some(e), ..Default::default() }, retryable: false, keep_work: false, stale_info: false },
    };
    let (cancel_asked, attempt) = {
        let state = app.state::<Jobs>();
        let mut inner = state.0.lock().unwrap();
        inner.active.remove(&id);
        let asked = inner.cancel_asked.remove(&id);
        (asked, inner.list.iter().find(|j| j.id == id).map_or(1, |j| j.attempt))
    };
    let mut ev = finish.ev;
    if cancel_asked && ev.kind == "error" {
        ev = JobEvent { id: id.clone(), kind: "cancelled".into(), ..Default::default() };
    }
    if ev.kind == "error" {
        let code = crate::errors::classify(ev.message.as_deref().unwrap_or(""));
        crate::logging::warn(format!("job {id} error attempt={attempt} code={code}: {}", ev.message.as_deref().unwrap_or("")));
        // The site changed: a newer yt-dlp usually reads it again. Update
        // (when nothing else is downloading) and run the job once more.
        if crate::errors::fixable_by_update(code) && update_for(&app, &id).await {
            crate::logging::info(format!("job {id} requeued after yt-dlp update"));
            pump(&app);
            return;
        }
    } else {
        crate::logging::info(format!("job {id} {}", ev.kind));
    }
    if ev.kind == "error" && finish.retryable && attempt < MAX_ATTEMPTS {
        // Keep the work folder and .part files: the retry continues them.
        let delay = if finish.stale_info { 0 } else { RETRY_DELAYS[(attempt as usize - 1).min(RETRY_DELAYS.len() - 1)] };
        let job = {
            let state = app.state::<Jobs>();
            let mut inner = state.0.lock().unwrap();
            inner.list.iter_mut().find(|j| j.id == id).map(|j| {
                j.status = "queued".into();
                j.waiting = true;
                j.attempt = attempt + 1;
                j.retry_at = Some(now() + delay);
                j.error = ev.message.clone();
                j.error_code = Some(crate::errors::classify(ev.message.as_deref().unwrap_or("")).to_string());
                j.percent = None;
                j.speed = None;
                j.eta = None;
                j.clone()
            })
        };
        let _ = app.emit("job", JobEvent { id: id.clone(), kind: "retry".into(), job, message: ev.message, ..Default::default() });
        save_jobs(&app);
        let app2 = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(delay)).await;
            pump(&app2);
        });
    } else {
        if !finish.keep_work {
            let _ = std::fs::remove_dir_all(root.join(work_dir_name(&id)));
        }
        emit(&app, ev);
    }
    pump(&app);
}

/// Unix seconds of the last update made because of a "site changed" error.
static LAST_FIX_UPDATE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
const FIX_UPDATE_EVERY: u64 = 6 * 3600;

/// Updates yt-dlp for a job that failed with an extractor error, at most once
/// per job and once every 6 hours, and only while no other job runs (the
/// update replaces files a running yt-dlp holds). Requeues the job on success.
async fn update_for(app: &AppHandle, id: &str) -> bool {
    use std::sync::atomic::Ordering;
    if now().saturating_sub(LAST_FIX_UPDATE.load(Ordering::Relaxed)) < FIX_UPDATE_EVERY {
        return false;
    }
    {
        // Checked and claimed under one lock: while `updating` is set, pump
        // starts nothing, and the job keeps its slot so Cancel still reaches it.
        let state = app.state::<Jobs>();
        let mut inner = state.0.lock().unwrap();
        let fresh = inner.list.iter().any(|j| j.id == id && !j.updated);
        if !fresh || inner.updating || !inner.active.is_empty() || !inner.procs.is_empty() {
            return false;
        }
        inner.updating = true;
        inner.active.insert(id.to_string());
    }
    let _ = app.emit("job", JobEvent { id: id.to_string(), kind: "updating".into(), ..Default::default() });
    let result = tools::update_ytdlp(app).await;
    let cancelled = {
        let state = app.state::<Jobs>();
        let mut inner = state.0.lock().unwrap();
        inner.updating = false;
        inner.active.remove(id);
        inner.cancel_asked.remove(id)
    };
    if result.is_ok() {
        LAST_FIX_UPDATE.store(now(), Ordering::Relaxed);
    }
    if cancelled {
        let job = {
            let state = app.state::<Jobs>();
            let mut inner = state.0.lock().unwrap();
            inner.list.iter_mut().find(|j| j.id == id).map(|j| {
                j.status = "cancelled".into();
                j.waiting = false;
                j.finished = Some(now());
                j.clone()
            })
        };
        crate::logging::info(format!("job {id} cancelled during yt-dlp update"));
        let _ = app.emit("job", JobEvent { id: id.to_string(), kind: "cancelled".into(), job, ..Default::default() });
        save_jobs(app);
        return true;
    }
    match result {
        // Only a real new version is worth running the job again.
        Ok(msg) if msg.starts_with("Updated") => {
            crate::logging::info(format!("yt-dlp update for job {id}: {msg}"));
        }
        Ok(msg) => {
            crate::logging::info(format!("yt-dlp update for job {id}: {msg}"));
            return false;
        }
        // A failed check (GitHub limit, offline) may be tried again on the next error.
        Err(e) => {
            crate::logging::warn(format!("yt-dlp update for job {id} failed: {e}"));
            return false;
        }
    }
    let job = {
        let state = app.state::<Jobs>();
        let mut inner = state.0.lock().unwrap();
        inner.list.iter_mut().find(|j| j.id == id).map(|j| {
            j.status = "queued".into();
            j.waiting = true;
            j.updated = true;
            j.retry_at = None;
            j.clone()
        })
    };
    let _ = app.emit("job", JobEvent { id: id.to_string(), kind: "retry".into(), job, ..Default::default() });
    save_jobs(app);
    true
}

/// How a download attempt ended.
struct Finish {
    ev: JobEvent,
    /// The failure looks temporary (network, server, rate limit).
    retryable: bool,
    /// Leave the job's work folder (it holds a file that could not be moved).
    keep_work: bool,
    /// Failed while using saved link info (links in it may have expired):
    /// run again at once, extracting afresh.
    stale_info: bool,
}

/// Is this yt-dlp error output worth another try later?
pub fn retryable(stderr: &str) -> bool {
    let e = stderr.to_ascii_lowercase();
    const PERMANENT: &[&str] = &[
        "unsupported url",
        "private video",
        "video unavailable",
        "this video is unavailable",
        "has been removed",
        "this video is not available",
        "sign in to confirm your age",
        "not available in your country",
        "requested format is not available",
        "no video formats found",
        "is not a valid url",
        "no space left",
        "permission denied",
        "http error 403",
        "http error 404",
        "http error 410",
    ];
    if PERMANENT.iter().any(|p| e.contains(p)) {
        return false;
    }
    const TEMPORARY: &[&str] = &[
        "timed out",
        "timeout",
        "connection reset",
        "connection aborted",
        "connection refused",
        "remote end closed",
        "getaddrinfo failed",
        "temporary failure in name resolution",
        "network is unreachable",
        "incompleteread",
        "http error 5",
        "http error 429",
        "too many requests",
        "unable to download webpage",
        "giving up after",
        "winerror 10054",
    ];
    TEMPORARY.iter().any(|p| e.contains(p))
}

pub fn list_jobs(app: &AppHandle) -> Vec<Job> {
    app.state::<Jobs>().0.lock().unwrap().list.clone()
}

pub fn get_job(app: &AppHandle, id: &str) -> Option<Job> {
    app.state::<Jobs>().0.lock().unwrap().list.iter().find(|j| j.id == id).cloned()
}

#[derive(Debug, Clone, Deserialize)]
pub struct StartRequest {
    /// The UI may pick its own id; otherwise one is made.
    #[serde(default)]
    pub id: Option<String>,
    pub url: String,
    #[serde(default = "default_quality")]
    pub quality: String,
    #[serde(default)]
    pub playlist: bool,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
}

fn default_quality() -> String {
    "default".into()
}

#[derive(Debug, Clone, Serialize)]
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
    /// TikTok shop video whose picture neither TikTok's web data nor TikTok
    /// Lite gave (usually TikTok limiting requests). Set by the dlh plugin.
    pub shop_video: bool,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct JobEvent {
    pub id: String,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub job: Option<Job>,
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

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn base_command(app: &AppHandle, t: &ToolPaths, url: &str) -> Result<tokio::process::Command, String> {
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
    if let Some(dir) = tools::plugins_dir(app) {
        cmd.arg("--plugin-dirs").arg(dir);
    }
    // Cookies the browser extension sent for this site (Douyin web, Bilibili HD…).
    if let Some(c) = crate::cookies::file_for_url(app, url) {
        cmd.arg("--cookies").arg(c);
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

// ------------------------------------------------------------------ probe cache

/// How long a link's info is reused (the app, the extension popup and MCP all
/// ask for it, and a download right after can skip extracting it again).
const PROBE_TTL: std::time::Duration = std::time::Duration::from_secs(10 * 60);

#[derive(Default)]
pub struct ProbeCache(Mutex<ProbeInner>);

#[derive(Default)]
struct ProbeInner {
    map: HashMap<String, Cached>,
    /// One yt-dlp per link at a time: a second caller waits for the first.
    locks: HashMap<String, std::sync::Arc<tokio::sync::Mutex<()>>>,
    /// Last failure per link, handed to the callers that were waiting for it.
    failed: HashMap<String, (std::time::Instant, String)>,
}

#[derive(Clone)]
struct Cached {
    at: std::time::Instant,
    info: Info,
    /// yt-dlp's info JSON of a single video, for `--load-info-json`.
    json: Option<std::path::PathBuf>,
}

fn probe_dir(app: &AppHandle) -> Option<std::path::PathBuf> {
    app.path().app_local_data_dir().ok().map(|d| d.join("probe"))
}

fn cached(app: &AppHandle, url: &str) -> Option<Cached> {
    let state = app.state::<ProbeCache>();
    let inner = state.0.lock().unwrap();
    inner.map.get(url).filter(|c| c.at.elapsed() < PROBE_TTL).cloned()
}

/// Fresh info JSON saved for this link, if any.
fn cached_info_json(app: &AppHandle, url: &str) -> Option<std::path::PathBuf> {
    cached(app, url)?.json.filter(|p| p.is_file())
}

/// Drops a link's saved info (its download failed with it).
fn forget_probe(app: &AppHandle, url: &str) {
    app.state::<ProbeCache>().0.lock().unwrap().map.retain(|k, c| k != url && c.info.url != url);
}

fn store_probe(app: &AppHandle, url: &str, info: &Info, raw: &[u8]) {
    let json = (info.kind == "video")
        .then(|| probe_dir(app))
        .flatten()
        .and_then(|dir| {
            std::fs::create_dir_all(&dir).ok()?;
            // Old files: anything past the time it could still be used.
            if let Ok(rd) = std::fs::read_dir(&dir) {
                for e in rd.flatten() {
                    let old = e.metadata().and_then(|m| m.modified()).ok()
                        .and_then(|t| t.elapsed().ok())
                        .is_some_and(|age| age > PROBE_TTL * 2);
                    if old {
                        let _ = std::fs::remove_file(e.path());
                    }
                }
            }
            let path = dir.join(format!("{}.info.json", new_id()));
            std::fs::write(&path, raw).ok()?;
            Some(path)
        });
    let entry = Cached { at: std::time::Instant::now(), info: info.clone(), json };
    let state = app.state::<ProbeCache>();
    let mut inner = state.0.lock().unwrap();
    inner.map.retain(|_, c| c.at.elapsed() < PROBE_TTL);
    inner.map.insert(url.to_string(), entry.clone());
    if info.url != url {
        inner.map.insert(info.url.clone(), entry);
    }
}

/// Info about a link: from the cache when it was asked for in the last few
/// minutes, else from yt-dlp (one run per link even with several callers).
pub async fn probe(app: &AppHandle, url: &str) -> Result<Info, String> {
    if let Some(c) = cached(app, url) {
        return Ok(c.info);
    }
    let asked = std::time::Instant::now();
    let lock = app.state::<ProbeCache>().0.lock().unwrap().locks.entry(url.to_string()).or_default().clone();
    let _turn = lock.lock().await;
    if let Some(c) = cached(app, url) {
        return Ok(c.info);
    }
    // The run this caller waited for failed: share its error. A later ask
    // (the user tries again) runs yt-dlp again.
    if let Some((at, e)) = app.state::<ProbeCache>().0.lock().unwrap().failed.get(url) {
        if *at > asked {
            return Err(e.clone());
        }
    }
    let r = probe_fresh(app, url).await;
    {
        let state = app.state::<ProbeCache>();
        let mut inner = state.0.lock().unwrap();
        inner.locks.remove(url);
        inner.failed.retain(|_, (at, _)| at.elapsed() < std::time::Duration::from_secs(60));
        if let Err(e) = &r {
            inner.failed.insert(url.to_string(), (std::time::Instant::now(), e.clone()));
        }
    }
    let (info, raw) = r?;
    store_probe(app, url, &info, &raw);
    Ok(info)
}

async fn probe_fresh(app: &AppHandle, url: &str) -> Result<(Info, Vec<u8>), String> {
    let t = tools::resolve(app);
    let mut cmd = base_command(app, &t, url)?;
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
    // Some sites don't name codecs: a format with a size is still video.
    let codec = |f: &Value, k: &str| f.get(k).and_then(|c| c.as_str()).map(str::to_string);
    let is_video = |f: &Value| match codec(f, "vcodec").as_deref() {
        Some("none") => false,
        Some(c) if c != "unknown" => true,
        _ => f.get("height").and_then(num).is_some(),
    };
    let is_audio = |f: &Value| match codec(f, "acodec").as_deref() {
        Some("none") => false,
        Some(c) if c != "unknown" => true,
        _ => codec(f, "vcodec").as_deref() != Some("none") || f.get("height").is_none(),
    };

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

    let has_video = formats.iter().any(is_video) || (formats.is_empty() && kind == "video");
    let has_audio = formats.iter().any(is_audio) || formats.is_empty();

    let info = Info {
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
        shop_video: !has_video && v.get("dlh_shop_video").and_then(|b| b.as_bool()).unwrap_or(false),
    };
    Ok((info, out.stdout))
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

/// Applies an event to the registry, then tells the UI.
fn emit(app: &AppHandle, mut ev: JobEvent) {
    {
        let state = app.state::<Jobs>();
        let mut inner = state.0.lock().unwrap();
        if let Some(j) = inner.list.iter_mut().find(|j| j.id == ev.id) {
            match ev.kind.as_str() {
                "start" => {
                    if !j.playlist {
                        if let Some(t) = &ev.title {
                            j.title = Some(t.clone());
                        }
                    }
                    j.index = ev.index;
                    j.count = ev.count;
                    j.status = "progress".into();
                    j.percent = None;
                }
                "progress" => {
                    j.status = "progress".into();
                    j.percent = ev.percent;
                    j.speed = ev.speed;
                    j.eta = ev.eta;
                    j.downloaded = ev.downloaded;
                    j.total = ev.total;
                    j.stream = ev.stream.clone();
                }
                "processing" => j.status = "processing".into(),
                "file" => {
                    if let Some(f) = &ev.file {
                        j.file = Some(f.clone());
                        j.files.push(f.clone());
                    }
                }
                "done" | "error" | "cancelled" => {
                    j.status = ev.kind.clone();
                    j.finished = Some(now());
                    j.waiting = false;
                    // A retry that worked leaves no error behind.
                    j.error = if ev.kind == "error" { ev.message.clone() } else { None };
                    j.error_code = (ev.kind == "error")
                        .then(|| crate::errors::classify(ev.message.as_deref().unwrap_or("")).to_string());
                    if ev.file.is_some() {
                        j.file = ev.file.clone();
                    }
                    ev.job = Some(j.clone());
                }
                _ => {}
            }
        }
    }
    let persist = ev.kind != "progress";
    let _ = app.emit("job", ev);
    if persist {
        save_jobs(app);
    }
}

fn new_id() -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static SEQ: AtomicU32 = AtomicU32::new(0);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("j{t:x}{n:x}")
}

/// Registers a job and starts it in the background. Returns its id.
pub fn start(app: &AppHandle, req: StartRequest) -> String {
    let default_quality = app.state::<crate::AppState>().settings.lock().unwrap().default_quality.clone();
    let quality = match req.quality.as_str() {
        "" | "default" | "ask" => default_quality,
        q => q.to_string(),
    };
    // The id names the job's work folder: letters and digits only.
    let id = req
        .id
        .filter(|s| !s.is_empty() && s.len() < 64 && s.chars().all(|c| c.is_ascii_alphanumeric()))
        .unwrap_or_else(new_id);
    let job = Job {
        id: id.clone(),
        url: req.url,
        quality,
        playlist: req.playlist,
        title: req.title,
        source: req.source.unwrap_or_else(|| "app".into()),
        status: "queued".into(),
        created: now(),
        waiting: true,
        attempt: 1,
        ..Default::default()
    };
    {
        let state = app.state::<Jobs>();
        let mut inner = state.0.lock().unwrap();
        // The same link at the same quality already queued or running: two
        // yt-dlp would write the same file. Hand back that job instead.
        if let Some(j) = inner
            .list
            .iter()
            .find(|j| j.running() && j.id != id && j.url == job.url && j.quality == job.quality && j.playlist == job.playlist)
        {
            return j.id.clone();
        }
        inner.list.retain(|j| j.id != id);
        inner.list.push(job.clone());
        // Forget the oldest finished jobs.
        let finished = inner.list.iter().filter(|j| !j.running()).count();
        if finished > KEEP_FINISHED {
            let mut drop = finished - KEEP_FINISHED;
            inner.list.retain(|j| {
                if drop > 0 && !j.running() {
                    drop -= 1;
                    false
                } else {
                    true
                }
            });
        }
    }
    let _ = app.emit("job", JobEvent { id: id.clone(), kind: "created".into(), job: Some(job), ..Default::default() });
    save_jobs(app);
    pump(app);
    id
}

fn parse_f(s: &str) -> Option<f64> {
    s.trim().parse::<f64>().ok()
}

async fn download(app: AppHandle, id: String, settings: Settings) -> Result<Finish, String> {
    let job = get_job(&app, &id).ok_or("job not found")?;
    let (url, quality, playlist) = (job.url, job.quality, job.playlist);
    // A single video whose info was just fetched: skip extracting it again
    // (~4 s on YouTube). Retries always extract afresh.
    let info_json = (!playlist && job.attempt <= 1).then(|| cached_info_json(&app, &url)).flatten();
    let t = tools::resolve(&app);
    let mut cmd = base_command(&app, &t, &url)?;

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

    // Audio is extracted in a folder of this job's own. In the download
    // folder yt-dlp would take a finished file of the other audio format
    // with the same name (an .mp3 when asked for .m4a of a TikTok video) as
    // its source, and delete it after converting. The folder is named after
    // the job, so a retry or a restart continues its partial files.
    let root = std::path::PathBuf::from(&settings.download_dir);
    let work = quality.starts_with("audio").then(|| root.join(work_dir_name(&id)));
    cmd.arg("-P")
        .arg(work.as_ref().unwrap_or(&root))
        .args(["-o", &template])
        .args(format_args(&quality, settings.prefer_h264))
        .args([
            if playlist { "--yes-playlist" } else { "--no-playlist" },
            "--newline",
            "--progress",
            "--no-mtime",
            "--embed-metadata",
            // HLS/DASH: 8 pieces at once measured ~40% faster than 4 (#15).
            "--concurrent-fragments",
            "8",
            "--retries",
            "5",
            "--fragment-retries",
            "10",
            "--socket-timeout",
            "30",
            "--extractor-retries",
            "3",
            "--progress-template",
            "download:DLH_P|%(progress.status)s|%(progress.downloaded_bytes)s|%(progress.total_bytes)s|%(progress.total_bytes_estimate)s|%(progress.speed)s|%(progress.eta)s|%(info.vcodec)s|%(info.acodec)s",
            "--print",
            "before_dl:DLH_START|%(playlist_index|)s|%(playlist_count|)s|%(title)s",
            "--print",
            "before_dl:DLH_TMP|%(filename)s",
            "--print",
            "post_process:DLH_PP",
            "--print",
            "after_move:DLH_FILE|%(filepath)s",
            "--print",
            "after_move:DLH_SHOP|%(dlh_shop_video|)s",
        ]);
    if settings.speed_limit > 0 {
        // The cap is for the whole app: share it between the download slots.
        let per = (settings.speed_limit as u64 * 1024 / settings.max_parallel.clamp(1, 8) as u64).max(64);
        // yt-dlp caps each fragment, not the whole download: with 8 at once
        // HLS ran 8x over the cap. A capped download needs no parallel pieces.
        cmd.arg("--limit-rate").arg(format!("{per}K")).args(["--concurrent-fragments", "1"]);
    }
    match &info_json {
        Some(p) => cmd.arg("--load-info-json").arg(p),
        None => cmd.args(["--", &url]),
    };

    let mut child = cmd.spawn().map_err(|e| format!("Cannot start yt-dlp: {e}"))?;
    if let Some(pid) = child.id() {
        let asked = {
            let state = app.state::<Jobs>();
            let mut inner = state.0.lock().unwrap();
            let asked = inner.cancel_asked.remove(&id);
            inner.procs.insert(id.clone(), (pid, asked));
            asked
        };
        // Cancelled while yt-dlp was starting.
        if asked {
            kill_tree(pid);
        }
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
    let mut targets: Vec<String> = Vec::new();
    // Set by the dlh plugin: a TikTok shop video it could not get the picture of.
    let mut shop_audio_only = false;
    let mut move_error: Option<String> = None;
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
        } else if let Some(f) = line.strip_prefix("DLH_TMP|") {
            targets.push(f.to_string());
        } else if line == "DLH_PP" {
            emit(&app, JobEvent { id: id.clone(), kind: "processing".into(), ..Default::default() });
        } else if let Some(flag) = line.strip_prefix("DLH_SHOP|") {
            shop_audio_only = flag == "True" && files.last().is_some_and(|f| is_audio_file(f));
        } else if let Some(file) = line.strip_prefix("DLH_FILE|") {
            let file = match &work {
                Some(w) => match settle(w, &root, file) {
                    Ok(f) => f,
                    Err(e) => {
                        move_error = Some(e);
                        continue;
                    }
                },
                None => file.to_string(),
            };
            emit(&app, JobEvent { id: id.clone(), kind: "file".into(), file: Some(file.clone()), ..Default::default() });
            files.push(file);
        }
    }

    let status = child.wait().await.map_err(|e| e.to_string())?;
    let stderr = err_task.await.unwrap_or_default();
    let cancelled = app
        .state::<Jobs>()
        .0
        .lock()
        .unwrap()
        .procs
        .remove(&id)
        .is_some_and(|(_, c)| c);
    // A file that could not be moved stays in the job's own folder.
    let keep_work = move_error.is_some();
    let mut retry = false;
    let ev = if let Some(msg) = move_error {
        JobEvent { id, kind: "error".into(), message: Some(msg), ..Default::default() }
    } else if cancelled {
        for t in &targets {
            remove_partials(std::path::Path::new(t));
        }
        JobEvent { id, kind: "cancelled".into(), ..Default::default() }
    } else if status.success() && !playlist && shop_audio_only && !quality.starts_with("audio") {
        // Shop video TikTok gave no picture for: say so instead of leaving
        // an audio-only file that looks like a finished video.
        JobEvent { id, kind: "error".into(), message: Some(TIKTOK_SHOP_MSG.into()), file: files.last().cloned(), ..Default::default() }
    } else if status.success() && !files.is_empty() {
        JobEvent { id, kind: "done".into(), file: files.last().cloned(), count: Some(files.len() as u32), ..Default::default() }
    } else {
        let mut msg = last_error(&stderr);
        if status.success() {
            msg = "Nothing was downloaded (already downloaded or no matching format).".into();
        } else {
            retry = retryable(&stderr);
        }
        JobEvent { id, kind: "error".into(), message: Some(msg), ..Default::default() }
    };
    // Only yt-dlp itself failing can come from old info (not a shop video or
    // "nothing downloaded").
    let stale_info = info_json.is_some() && ev.kind == "error" && !keep_work && !status.success();
    if stale_info {
        forget_probe(&app, &url);
    }
    Ok(Finish { ev, retryable: retry || stale_info, keep_work, stale_info })
}

/// Folders (in the download folder) where audio downloads are made; the
/// Library does not list what is inside them.
pub const WORK_PREFIX: &str = ".dlh-work-";

/// Moves a finished file from a job's own folder `work` to the same place
/// under `root`, replacing a file of that name (the same download again).
fn settle(work: &std::path::Path, root: &std::path::Path, file: &str) -> Result<String, String> {
    let from = std::path::Path::new(file);
    let rel = from.strip_prefix(work).map_err(|_| format!("Unexpected file location: {file}"))?;
    let to = root.join(rel);
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Cannot create folder {}: {e}", dir.display()))?;
    }
    std::fs::rename(from, &to).map_err(|e| format!("Cannot move the file into {}: {e}", to.display()))?;
    Ok(to.to_string_lossy().into_owned())
}

/// The UI translates this exact message (`job.tiktokShop`).
pub const TIKTOK_SHOP_MSG: &str = "TikTok shop video: TikTok gave only the audio this time. \
TikTok may be limiting requests; try again in a few minutes.";

fn is_audio_file(path: &str) -> bool {
    std::path::Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .and_then(crate::library::kind_of)
        == Some("audio")
}

/// Deletes what a cancelled download leaves next to `target`: `.part` files,
/// fragments and unmerged `.f123` streams. Finished files are kept.
fn remove_partials(target: &std::path::Path) {
    let (Some(dir), Some(stem)) = (target.parent(), target.file_stem().and_then(|s| s.to_str())) else { return };
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(rest) = name.strip_prefix(stem).filter(|r| r.starts_with('.')) else { continue };
        let partial = rest.ends_with(".part")
            || rest.contains(".part-Frag")
            || rest.ends_with(".ytdl")
            || rest.starts_with(".temp.")
            || (rest.starts_with(".f") && rest[2..].chars().next().is_some_and(|c| c.is_ascii_digit()));
        if partial {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Removes finished jobs from the list (the UI's Remove / Clear finished).
/// Running ones are kept.
pub fn forget(app: &AppHandle, ids: &[String]) {
    app.state::<Jobs>().0.lock().unwrap().list.retain(|j| j.running() || !ids.contains(&j.id));
    save_jobs(app);
}

/// Stops a job: kills its yt-dlp, or takes it out of the queue. Returns
/// false if it had already finished.
pub fn cancel(app: &AppHandle, id: &str) -> Result<bool, String> {
    let pid = {
        let state = app.state::<Jobs>();
        let mut inner = state.0.lock().unwrap();
        if let Some(entry) = inner.procs.get_mut(id) {
            entry.1 = true;
            entry.0
        } else if inner.active.contains(id) {
            // Has a slot, yt-dlp not started yet: `download` kills it on start.
            inner.cancel_asked.insert(id.to_string());
            return Ok(true);
        } else {
            let Some(j) = inner.list.iter_mut().find(|j| j.id == id && j.status == "queued") else {
                return Ok(false);
            };
            j.status = "cancelled".into();
            j.waiting = false;
            j.retry_at = None;
            j.finished = Some(now());
            let job = j.clone();
            drop(inner);
            let _ = app.emit("job", JobEvent { id: id.to_string(), kind: "cancelled".into(), job: Some(job), ..Default::default() });
            save_jobs(app);
            return Ok(true);
        }
    };
    kill_tree(pid);
    Ok(true)
}

/// yt-dlp.exe is a PyInstaller bundle that spawns a child, so kill the tree.
fn kill_tree(pid: u32) {
    let mut cmd = std::process::Command::new("taskkill");
    cmd.args(["/PID", &pid.to_string(), "/T", "/F"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(tools::CREATE_NO_WINDOW);
    }
    let _ = cmd.output();
}

#[cfg(test)]
mod tests {
    use super::{retryable, revive, settle, Job};

    #[test]
    fn retry_only_temporary_failures() {
        assert!(retryable("ERROR: [youtube] x: Unable to download webpage: The read operation timed out"));
        assert!(retryable("ERROR: unable to download video data: HTTP Error 503: Service Unavailable"));
        assert!(retryable("ERROR: HTTP Error 429: Too Many Requests"));
        assert!(retryable("[download] Got error: [WinError 10054] An existing connection was forcibly closed"));
        assert!(!retryable("ERROR: [youtube] x: Private video. Sign in if you've been granted access"));
        assert!(!retryable("ERROR: Unsupported URL: https://example.com/"));
        assert!(!retryable("ERROR: unable to download video data: HTTP Error 404: Not Found"));
        assert!(!retryable("ERROR: [youtube] x: Video unavailable. Unable to download webpage: timed out"));
        assert!(!retryable("ERROR: Postprocessing: Conversion failed!"));
    }

    #[test]
    fn revive_requeues_unfinished_only() {
        let job = |id: &str, status: &str| Job { id: id.into(), status: status.into(), percent: Some(50.0), ..Default::default() };
        let list = revive(vec![job("a", "progress"), job("b", "done"), job("c", "queued"), job("d", "processing")]);
        let st: Vec<_> = list.iter().map(|j| (j.id.as_str(), j.status.as_str(), j.waiting, j.attempt)).collect();
        assert_eq!(st, [("a", "queued", true, 1), ("b", "done", false, 0), ("c", "queued", true, 1), ("d", "queued", true, 1)]);
        assert_eq!(list[0].percent, None);
        assert_eq!(list[1].percent, Some(50.0));
    }

    #[test]
    fn settle_moves_into_root_keeping_other_files() {
        let base = std::env::temp_dir().join(format!("dlh-settle-{}", std::process::id()));
        let root = base.join("dl");
        let work = root.join(".dlh-work-x");
        std::fs::create_dir_all(work.join("TikTok")).unwrap();
        std::fs::create_dir_all(root.join("TikTok")).unwrap();
        std::fs::write(root.join("TikTok").join("a [1].mp3"), b"mp3").unwrap();
        std::fs::write(root.join("TikTok").join("a [1].m4a"), b"old").unwrap();
        let src = work.join("TikTok").join("a [1].m4a");
        std::fs::write(&src, b"new").unwrap();
        let out = settle(&work, &root, &src.to_string_lossy()).unwrap();
        assert_eq!(std::path::Path::new(&out), root.join("TikTok").join("a [1].m4a"));
        assert_eq!(std::fs::read(&out).unwrap(), b"new");
        assert_eq!(std::fs::read(root.join("TikTok").join("a [1].mp3")).unwrap(), b"mp3");
        assert!(!src.exists());
        assert!(settle(&work, &root, &base.join("elsewhere.mp3").to_string_lossy()).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }
}
