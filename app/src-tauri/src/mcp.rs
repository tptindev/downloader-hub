//! `downloader-hub.exe --mcp`: a Model Context Protocol server over stdio,
//! for Claude (Code / Desktop), Codex and other MCP clients.
//!
//! It does no downloading itself: it talks to the running app through the
//! local bridge (127.0.0.1, no Origin header), starting the app minimized when
//! it is not running. So downloads show up in the app window like any other.

use serde_json::{json, Value};
use std::io::{BufRead, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

const PORT: u16 = crate::bridge::PORT;
const PROTOCOL: &str = "2025-06-18";

// ------------------------------------------------------------------ bridge client

fn http(method: &str, path: &str, body: Option<&Value>, timeout: Duration) -> Result<Value, String> {
    let mut s = TcpStream::connect_timeout(&([127, 0, 0, 1], PORT).into(), Duration::from_secs(2))
        .map_err(|e| format!("Downloader Hub is not reachable: {e}"))?;
    s.set_read_timeout(Some(timeout)).ok();
    let body = body.map(|b| b.to_string()).unwrap_or_default();
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{PORT}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    s.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&raw);
    let (head, rest) = text.split_once("\r\n\r\n").ok_or("bad response from app")?;
    // tiny_http may answer chunked; strip chunk framing when present.
    let payload = if head.to_ascii_lowercase().contains("transfer-encoding: chunked") {
        dechunk(rest)
    } else {
        rest.to_string()
    };
    serde_json::from_str(&payload).map_err(|e| format!("bad JSON from app: {e}"))
}

fn dechunk(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some((size, tail)) = rest.split_once("\r\n") {
        let n = usize::from_str_radix(size.trim(), 16).unwrap_or(0);
        if n == 0 || tail.len() < n {
            break;
        }
        out.push_str(&tail[..n]);
        rest = tail[n..].trim_start_matches("\r\n");
    }
    out
}

fn api(method: &str, path: &str, body: Option<Value>) -> Result<Value, String> {
    let v = http(method, path, body.as_ref(), Duration::from_secs(120))?;
    if v.get("ok").and_then(Value::as_bool) == Some(false) {
        return Err(v.get("error").and_then(Value::as_str).unwrap_or("request failed").to_string());
    }
    Ok(v)
}

/// Makes sure the app is running, starting it minimized if needed.
fn ensure_app() -> Result<(), String> {
    if http("GET", "/ping", None, Duration::from_secs(3)).is_ok() {
        return Ok(());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    // The app outlives this server: it must not inherit our stdio pipes, or
    // the MCP client never sees them close.
    #[cfg(windows)]
    no_inherit_stdio();
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--minimized")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    cmd.spawn().map_err(|e| format!("Cannot start Downloader Hub: {e}"))?;
    let until = Instant::now() + Duration::from_secs(25);
    while Instant::now() < until {
        std::thread::sleep(Duration::from_millis(400));
        if http("GET", "/ping", None, Duration::from_secs(2)).is_ok() {
            return Ok(());
        }
    }
    Err("Downloader Hub did not start in time.".into())
}

#[cfg(windows)]
fn no_inherit_stdio() {
    type Handle = *mut core::ffi::c_void;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetStdHandle(n: u32) -> Handle;
        fn SetHandleInformation(h: Handle, mask: u32, flags: u32) -> i32;
    }
    const HANDLE_FLAG_INHERIT: u32 = 1;
    // STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE
    for n in [-10i32 as u32, -11i32 as u32, -12i32 as u32] {
        unsafe {
            let h = GetStdHandle(n);
            if !h.is_null() && h as isize != -1 {
                SetHandleInformation(h, HANDLE_FLAG_INHERIT, 0);
            }
        }
    }
}

// ------------------------------------------------------------------ formatting

fn fmt_bytes(n: f64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n;
    let mut i = 0;
    while v >= 1024.0 && i < units.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{v:.0} {}", units[i]) } else { format!("{v:.1} {}", units[i]) }
}

fn fmt_job(j: &Value) -> String {
    let s = |k: &str| j.get(k).and_then(Value::as_str).unwrap_or("");
    let mut out = format!(
        "job {} [{}] {} ({})",
        s("id"),
        s("status"),
        j.get("title").and_then(Value::as_str).unwrap_or(s("url")),
        s("quality")
    );
    if s("status") == "progress" {
        if let Some(p) = j.get("percent").and_then(Value::as_f64) {
            out.push_str(&format!(" {p:.1}%"));
        }
        if let Some(sp) = j.get("speed").and_then(Value::as_f64) {
            out.push_str(&format!(" at {}/s", fmt_bytes(sp)));
        }
        if let Some(e) = j.get("eta").and_then(Value::as_f64) {
            out.push_str(&format!(", {e:.0}s left"));
        }
    }
    let files: Vec<&str> = j.get("files").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    match files.len() {
        0 => {}
        1 => out.push_str(&format!("\n  file: {}", files[0])),
        n => out.push_str(&format!("\n  {n} files, last: {}", files[n - 1])),
    }
    if !s("error").is_empty() {
        out.push_str(&format!("\n  error: {}", s("error")));
        if !s("error_code").is_empty() {
            out.push_str(&format!(" (code: {})", s("error_code")));
        }
    }
    out.push_str(&format!("\n  url: {}", s("url")));
    out
}

// ------------------------------------------------------------------ tools

const QUALITIES: &[&str] = &["best", "2160", "1440", "1080", "720", "480", "360", "audio-mp3", "audio-m4a", "default"];

fn tools() -> Value {
    json!([
        {
            "name": "get_media_info",
            "description": "Look up a video/audio link (YouTube, TikTok, Douyin, Bilibili, Kuaishou, Instagram, X, Facebook, SoundCloud and 1000+ sites) without downloading: title, uploader, duration and the available qualities with approximate sizes.",
            "inputSchema": {"type": "object", "properties": {"url": {"type": "string", "description": "Page link of the video, post or playlist."}}, "required": ["url"]},
            "annotations": {"readOnlyHint": true, "openWorldHint": true}
        },
        {
            "name": "download_media",
            "description": "Download a video or its audio with Downloader Hub into the user's download folder (no watermark on TikTok/Douyin). By default waits until it finishes and returns the saved file path.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "url": {"type": "string"},
                    "quality": {"type": "string", "enum": QUALITIES, "description": "best = highest video; a number caps the short side (1080 = 1080p); audio-mp3 / audio-m4a = audio only; default = the user's setting.", "default": "default"},
                    "playlist": {"type": "boolean", "description": "Download the whole playlist when the link is one.", "default": false},
                    "wait": {"type": "boolean", "description": "Wait for the download to finish (up to timeout_seconds).", "default": true},
                    "timeout_seconds": {"type": "integer", "default": 900, "minimum": 5, "maximum": 7200}
                },
                "required": ["url"]
            },
            "annotations": {"readOnlyHint": false, "destructiveHint": false, "openWorldHint": true}
        },
        {
            "name": "get_download_status",
            "description": "Progress of one download (job_id) or of the recent downloads.",
            "inputSchema": {"type": "object", "properties": {"job_id": {"type": "string"}, "limit": {"type": "integer", "default": 10}}},
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "cancel_download",
            "description": "Stop a running download.",
            "inputSchema": {"type": "object", "properties": {"job_id": {"type": "string"}}, "required": ["job_id"]},
            "annotations": {"readOnlyHint": false, "destructiveHint": false}
        },
        {
            "name": "list_downloaded_files",
            "description": "List media files in the Downloader Hub download folder, newest first.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {"type": "string", "description": "Filter by part of the file or site folder name."},
                    "kind": {"type": "string", "enum": ["all", "video", "audio", "image"], "default": "all"},
                    "limit": {"type": "integer", "default": 20, "minimum": 1, "maximum": 500}
                }
            },
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "open_file",
            "description": "Open a downloaded file with the default player, or show it in Explorer. Only files inside the download folder.",
            "inputSchema": {"type": "object", "properties": {"path": {"type": "string"}, "reveal": {"type": "boolean", "default": false, "description": "Show in Explorer instead of playing."}}, "required": ["path"]},
            "annotations": {"readOnlyHint": false, "destructiveHint": false}
        },
        {
            "name": "list_supported_sites",
            "description": "Which sites Downloader Hub handles and any limits (cookies, login).",
            "inputSchema": {"type": "object", "properties": {}},
            "annotations": {"readOnlyHint": true}
        }
    ])
}

const SITES: &str = "Downloader Hub uses yt-dlp, so it handles 1000+ sites. Well tested:\n\
- YouTube (up to 4K/8K, playlists, Shorts), TikTok (no watermark), Instagram, Facebook, X/Twitter, Reddit, Vimeo, Dailymotion, SoundCloud.\n\
- China: Douyin 抖音 (no watermark, up to 1080p, no login), Kuaishou 快手, Bilibili 哔哩哔哩 (480p without login; open bilibili.com while logged in with the browser extension installed for 1080p+), Weibo, AcFun, Xigua/Ixigua, Xiaohongshu 小红书, Youku, iQiyi, Tencent Video (v.qq.com), Mango TV, Huya, Douyu, Zhihu.\n\
Notes: sites that need a login or fresh cookies (Xiaohongshu, Ixigua, paid/members-only videos) work after the user opens the site in Chrome/Edge with the Downloader Hub extension, which hands that site's cookies to the app. DRM-protected streams (Netflix, paid iQiyi/Youku/Tencent episodes) cannot be downloaded.";

fn arg_str<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str).filter(|s| !s.trim().is_empty())
}

fn call(name: &str, a: &Value) -> Result<String, String> {
    if name == "list_supported_sites" {
        return Ok(SITES.into());
    }
    ensure_app()?;
    match name {
        "get_media_info" => {
            let url = arg_str(a, "url").ok_or("url is required")?;
            let v = api("POST", "/probe", Some(json!({"url": url})))?;
            let i = &v["info"];
            let s = |k: &str| i.get(k).and_then(Value::as_str).unwrap_or("");
            let mut out = format!("{}\nsite: {}\n", s("title"), s("site"));
            if !s("uploader").is_empty() {
                out.push_str(&format!("uploader: {}\n", s("uploader")));
            }
            if let Some(d) = i.get("duration").and_then(Value::as_f64) {
                out.push_str(&format!("duration: {}:{:02}\n", (d as u64) / 60, (d as u64) % 60));
            }
            if s("kind") == "playlist" {
                out.push_str(&format!("playlist with {} entries (use playlist: true to get all)\n", i["entries"]));
            }
            let res: Vec<u64> = i.get("resolutions").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_u64).collect()).unwrap_or_default();
            if !res.is_empty() {
                out.push_str("video qualities: ");
                let list: Vec<String> = res
                    .iter()
                    .map(|r| match i["sizes"].get(r.to_string()).and_then(Value::as_f64) {
                        Some(sz) => format!("{r}p (~{})", fmt_bytes(sz)),
                        None => format!("{r}p"),
                    })
                    .collect();
                out.push_str(&list.join(", "));
                out.push('\n');
            }
            if i["has_audio"].as_bool() == Some(true) {
                out.push_str("audio: available (audio-mp3 / audio-m4a)");
                if let Some(sz) = i.get("audio_size").and_then(Value::as_f64) {
                    out.push_str(&format!(" ~{}", fmt_bytes(sz)));
                }
                out.push('\n');
            }
            out.push_str(&format!("url: {}", s("url")));
            Ok(out)
        }
        "download_media" => {
            let url = arg_str(a, "url").ok_or("url is required")?;
            let quality = arg_str(a, "quality").unwrap_or("default");
            if !QUALITIES.contains(&quality) {
                return Err(format!("quality must be one of {}", QUALITIES.join(", ")));
            }
            let playlist = a.get("playlist").and_then(Value::as_bool).unwrap_or(false);
            let v = api(
                "POST",
                "/download",
                Some(json!({"url": url, "quality": quality, "playlist": playlist, "source": "mcp"})),
            )?;
            let id = v["job_id"].as_str().ok_or("the app did not return a job id")?.to_string();
            if a.get("wait").and_then(Value::as_bool) == Some(false) {
                return Ok(format!("Started download job {id}. Check it with get_download_status."));
            }
            let timeout = a.get("timeout_seconds").and_then(Value::as_u64).unwrap_or(900).clamp(5, 7200);
            let until = Instant::now() + Duration::from_secs(timeout);
            loop {
                std::thread::sleep(Duration::from_millis(1000));
                let j = api("GET", &format!("/jobs/{}", urlencode(&id)), None)?["job"].clone();
                match j["status"].as_str().unwrap_or("") {
                    "done" => return Ok(format!("Downloaded.\n{}", fmt_job(&j))),
                    "error" => return Err(format!("Download failed.\n{}", fmt_job(&j))),
                    "cancelled" => return Err(format!("Download was cancelled.\n{}", fmt_job(&j))),
                    _ if Instant::now() > until => {
                        return Ok(format!("Still downloading after {timeout}s; it keeps going in the app.\n{}", fmt_job(&j)))
                    }
                    _ => {}
                }
            }
        }
        "get_download_status" => {
            if let Some(id) = arg_str(a, "job_id") {
                let j = api("GET", &format!("/jobs/{}", urlencode(id)), None)?;
                return Ok(fmt_job(&j["job"]));
            }
            let limit = a.get("limit").and_then(Value::as_u64).unwrap_or(10) as usize;
            let v = api("GET", "/jobs", None)?;
            let jobs = v["jobs"].as_array().cloned().unwrap_or_default();
            if jobs.is_empty() {
                return Ok("No downloads since the app started.".into());
            }
            Ok(jobs.iter().rev().take(limit).map(fmt_job).collect::<Vec<_>>().join("\n\n"))
        }
        "cancel_download" => {
            let id = arg_str(a, "job_id").ok_or("job_id is required")?;
            let v = api("POST", "/cancel", Some(json!({"id": id})))?;
            Ok(if v["cancelled"].as_bool() == Some(true) { format!("Cancelled {id}.") } else { format!("{id} was not running.") })
        }
        "list_downloaded_files" => {
            let limit = a.get("limit").and_then(Value::as_u64).unwrap_or(20).clamp(1, 500);
            let mut path = format!("/library?limit={limit}");
            if let Some(k) = arg_str(a, "kind") {
                path.push_str(&format!("&kind={}", urlencode(k)));
            }
            if let Some(q) = arg_str(a, "query") {
                path.push_str(&format!("&q={}", urlencode(q)));
            }
            let v = api("GET", &path, None)?;
            let files = v["files"].as_array().cloned().unwrap_or_default();
            let mut out = format!("Download folder: {}\n", v["dir"].as_str().unwrap_or(""));
            if files.is_empty() {
                out.push_str("No matching files.");
            }
            for f in files {
                out.push_str(&format!(
                    "- [{}] {} ({})\n",
                    f["kind"].as_str().unwrap_or(""),
                    f["path"].as_str().unwrap_or(""),
                    fmt_bytes(f["size"].as_f64().unwrap_or(0.0))
                ));
            }
            Ok(out.trim_end().to_string())
        }
        "open_file" => {
            let path = arg_str(a, "path").ok_or("path is required")?;
            let reveal = a.get("reveal").and_then(Value::as_bool).unwrap_or(false);
            api("POST", "/open", Some(json!({"path": path, "reveal": reveal})))?;
            Ok(if reveal { "Shown in Explorer." } else { "Opened." }.into())
        }
        _ => Err(format!("unknown tool {name}")),
    }
}

fn urlencode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

// ------------------------------------------------------------------ JSON-RPC loop

fn reply(out: &mut impl Write, id: &Value, result: Value) {
    let msg = json!({"jsonrpc": "2.0", "id": id, "result": result});
    let _ = writeln!(out, "{msg}");
    let _ = out.flush();
}

fn reply_err(out: &mut impl Write, id: &Value, code: i64, message: &str) {
    let msg = json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}});
    let _ = writeln!(out, "{msg}");
    let _ = out.flush();
}

fn handle(out: &mut impl Write, msg: &Value) {
    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    let Some(id) = id else { return }; // notification
    match method {
        "initialize" => {
            let version = params.get("protocolVersion").and_then(Value::as_str).unwrap_or(PROTOCOL);
            reply(out, &id, json!({
                "protocolVersion": version,
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "downloader-hub", "title": "Downloader Hub", "version": env!("CARGO_PKG_VERSION")},
                "instructions": "Downloads video/audio from YouTube, TikTok, Douyin, Bilibili, Kuaishou and 1000+ sites into the user's Downloader Hub folder. Use get_media_info to see qualities, download_media to save, list_downloaded_files to find saved files."
            }));
        }
        "ping" => reply(out, &id, json!({})),
        "tools/list" => reply(out, &id, json!({"tools": tools()})),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            let (text, is_error) = match call(name, &args) {
                Ok(t) => (t, false),
                Err(e) => (e, true),
            };
            reply(out, &id, json!({"content": [{"type": "text", "text": text}], "isError": is_error}));
        }
        "resources/list" => reply(out, &id, json!({"resources": []})),
        "prompts/list" => reply(out, &id, json!({"prompts": []})),
        _ => reply_err(out, &id, -32601, &format!("method not found: {method}")),
    }
}

pub fn run() {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        match serde_json::from_str::<Value>(line) {
            Ok(Value::Array(batch)) => batch.iter().for_each(|m| handle(&mut stdout, m)),
            Ok(m) => handle(&mut stdout, &m),
            Err(_) => reply_err(&mut stdout, &Value::Null, -32700, "parse error"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dechunks() {
        assert_eq!(dechunk("4\r\nWiki\r\n5\r\npedia\r\n0\r\n\r\n"), "Wikipedia");
    }
    #[test]
    fn lists_tools() {
        let mut buf = Vec::new();
        handle(&mut buf, &json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}));
        let v: Value = serde_json::from_slice(&buf).unwrap();
        assert_eq!(v["result"]["tools"].as_array().unwrap().len(), 7);
    }
    #[test]
    fn sites_without_app() {
        let mut buf = Vec::new();
        handle(&mut buf, &json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"list_supported_sites"}}));
        let v: Value = serde_json::from_slice(&buf).unwrap();
        assert_eq!(v["result"]["isError"], false);
    }
}
