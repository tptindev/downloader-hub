//! Local HTTP bridge for the browser extension.
//!
//! Listens on 127.0.0.1 only. Requests coming from a browser always carry an
//! `Origin` header, and only extension origins are accepted, so ordinary web
//! pages cannot trigger downloads. The `Host` header is checked to block DNS
//! rebinding.
//!
//! Requests without `Origin` come from local programs (the `--mcp` server,
//! curl); browsers always send one on cross-origin requests.

use crate::{cookies, downloader, library, AppState};
use serde::{Deserialize, Serialize};
use std::io::Read;
use tauri::{AppHandle, Emitter, Manager};
use tiny_http::{Header, Method, Response, Server};

pub const PORT: u16 = 47219;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExternalRequest {
    pub url: String,
    /// A quality key, or "ask" to open the app and let the user pick.
    #[serde(default = "ask")]
    pub quality: String,
    #[serde(default)]
    pub title: Option<String>,
}

fn ask() -> String {
    "ask".into()
}

fn allowed_origin(origin: &str) -> bool {
    ["chrome-extension://", "extension://", "moz-extension://"]
        .iter()
        .any(|p| origin.starts_with(p))
}

fn host_allowed(host: &str) -> bool {
    [format!("127.0.0.1:{PORT}"), format!("localhost:{PORT}")].iter().any(|h| h == host)
}

fn request_allowed(host: Option<&str>, origin: Option<&str>) -> bool {
    host.is_some_and(host_allowed) && origin.is_none_or(allowed_origin)
}

fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name.as_bytes(), value.as_bytes()).unwrap()
}

fn json<T: Serialize>(status: u16, body: &T, origin: Option<&str>) -> Response<std::io::Cursor<Vec<u8>>> {
    let mut r = Response::from_string(serde_json::to_string(body).unwrap_or_default())
        .with_status_code(status)
        .with_header(header("Content-Type", "application/json"));
    if let Some(o) = origin {
        r = r
            .with_header(header("Access-Control-Allow-Origin", o))
            .with_header(header("Access-Control-Allow-Methods", "GET, POST, OPTIONS"))
            .with_header(header("Access-Control-Allow-Headers", "Content-Type"))
            .with_header(header("Vary", "Origin"));
    }
    r
}

/// Queues a link for the UI and wakes it.
pub fn submit(app: &AppHandle, req: ExternalRequest) {
    let show = req.quality == "ask";
    app.state::<AppState>().external.lock().unwrap().push(req);
    let _ = app.emit("external", ());
    if show {
        crate::show_main(app);
    }
}

#[derive(Debug, Deserialize)]
struct DownloadBody {
    url: String,
    #[serde(default = "ask")]
    quality: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    playlist: bool,
    /// Cookies of the page's site, sent by the extension (stay on this PC).
    #[serde(default)]
    cookies: Vec<cookies::BrowserCookie>,
    #[serde(default)]
    source: Option<String>,
}

fn is_http(u: &str) -> bool {
    u.starts_with("http://") || u.starts_with("https://")
}

fn read_body(req: &mut tiny_http::Request, limit: u64) -> String {
    let mut body = String::new();
    let _ = req.as_reader().take(limit).read_to_string(&mut body);
    body
}

type Resp = Response<std::io::Cursor<Vec<u8>>>;

fn err(status: u16, msg: impl Into<String>, o: Option<&str>) -> Resp {
    json(status, &serde_json::json!({"ok": false, "error": msg.into()}), o)
}

/// Is `path` a media file inside the download folder? Only those may be opened.
fn inside_downloads(app: &AppHandle, path: &str) -> Option<std::path::PathBuf> {
    let dir = app.state::<AppState>().settings.lock().unwrap().download_dir.clone();
    inside_downloads_at(std::path::Path::new(&dir), std::path::Path::new(path))
}

fn inside_downloads_at(root: &std::path::Path, path: &std::path::Path) -> Option<std::path::PathBuf> {
    let root = std::fs::canonicalize(root).ok()?;
    let p = std::fs::canonicalize(path).ok()?;
    let media = p.extension().and_then(|e| e.to_str()).and_then(library::kind_of).is_some();
    (p.starts_with(&root) && p.is_file() && media).then_some(p)
}

fn handle(app: &AppHandle, req: &mut tiny_http::Request, origin: Option<&str>) -> Resp {
    let o = origin;
    let enabled = app.state::<AppState>().settings.lock().unwrap().bridge_enabled;
    let method = req.method().clone();
    let full = url::Url::parse(&format!("http://127.0.0.1{}", req.url())).ok();
    let path = full.as_ref().map(|u| u.path().to_string()).unwrap_or_default();
    let query = |k: &str| {
        full.as_ref()
            .and_then(|u| u.query_pairs().find(|(n, _)| n == k).map(|(_, v)| v.into_owned()))
    };
    // The extension switch only gates browser requests; local tools (MCP) have no Origin.
    if origin.is_some() && !enabled && method == Method::Post {
        return err(423, "Browser extension is turned off in the app settings.", o);
    }
    match (&method, path.as_str()) {
        (&Method::Options, _) => json(204, &(), o),
        (&Method::Get, "/ping") => json(
            200,
            &serde_json::json!({
                "ok": true,
                "app": "Downloader Hub",
                "version": env!("CARGO_PKG_VERSION"),
                "enabled": enabled,
                "api": 2,
            }),
            o,
        ),
        (&Method::Post, "/download") => {
            let Ok(b) = serde_json::from_str::<DownloadBody>(&read_body(req, 1024 * 1024)) else {
                return err(400, "invalid body", o);
            };
            if !is_http(&b.url) {
                return err(400, "invalid url", o);
            }
            if !b.cookies.is_empty() {
                if let Err(e) = cookies::save(app, &b.cookies) {
                    eprintln!("cookies: {e}");
                }
            }
            if b.quality == "ask" {
                submit(app, ExternalRequest { url: b.url, quality: b.quality, title: b.title });
                return json(200, &serde_json::json!({"ok": true, "asked": true}), o);
            }
            let source = b.source.unwrap_or_else(|| if origin.is_some() { "extension".into() } else { "local".into() });
            let id = downloader::start(
                app,
                downloader::StartRequest { id: None, url: b.url, quality: b.quality, playlist: b.playlist, title: b.title, source: Some(source) },
            );
            json(200, &serde_json::json!({"ok": true, "job_id": id}), o)
        }
        (&Method::Post, "/cookies") => {
            #[derive(Deserialize)]
            struct B {
                cookies: Vec<cookies::BrowserCookie>,
            }
            match serde_json::from_str::<B>(&read_body(req, 1024 * 1024)) {
                Ok(b) => match cookies::save(app, &b.cookies) {
                    Ok(sites) => json(200, &serde_json::json!({"ok": true, "sites": sites}), o),
                    Err(e) => err(500, e, o),
                },
                Err(_) => err(400, "invalid body", o),
            }
        }
        (&Method::Post, "/probe") => {
            #[derive(Deserialize)]
            struct B {
                url: String,
            }
            match serde_json::from_str::<B>(&read_body(req, 64 * 1024)) {
                Ok(b) if is_http(&b.url) => {
                    match tauri::async_runtime::block_on(downloader::probe(app, b.url.trim())) {
                        Ok(info) => json(200, &serde_json::json!({"ok": true, "info": info}), o),
                        Err(e) => err(422, e, o),
                    }
                }
                _ => err(400, "invalid url", o),
            }
        }
        (&Method::Get, "/jobs") => json(200, &serde_json::json!({"ok": true, "jobs": downloader::list_jobs(app)}), o),
        (&Method::Get, p) if p.starts_with("/jobs/") => match downloader::get_job(app, &p[6..]) {
            Some(j) => json(200, &serde_json::json!({"ok": true, "job": j}), o),
            None => err(404, "no such job", o),
        },
        (&Method::Post, "/cancel") => {
            #[derive(Deserialize)]
            struct B {
                id: String,
            }
            match serde_json::from_str::<B>(&read_body(req, 4096)) {
                Ok(b) => match downloader::cancel(app, &b.id) {
                    Ok(was) => json(200, &serde_json::json!({"ok": true, "cancelled": was}), o),
                    Err(e) => err(500, e, o),
                },
                Err(_) => err(400, "invalid body", o),
            }
        }
        (&Method::Get, "/library") => {
            let dir = app.state::<AppState>().settings.lock().unwrap().download_dir.clone();
            let limit = query("limit").and_then(|l| l.parse().ok()).unwrap_or(50usize).min(1000);
            let files = library::list(&dir, query("q").as_deref(), query("kind").as_deref(), limit);
            json(200, &serde_json::json!({"ok": true, "dir": dir, "files": files}), o)
        }
        (&Method::Post, "/open") => {
            #[derive(Deserialize)]
            struct B {
                path: String,
                #[serde(default)]
                reveal: bool,
            }
            let Ok(b) = serde_json::from_str::<B>(&read_body(req, 8192)) else {
                return err(400, "invalid body", o);
            };
            let Some(p) = inside_downloads(app, &b.path) else {
                return err(403, "only media files inside the download folder can be opened", o);
            };
            use tauri_plugin_opener::OpenerExt;
            let r = if b.reveal {
                app.opener().reveal_item_in_dir(&p)
            } else {
                app.opener().open_path(p.to_string_lossy(), None::<&str>)
            };
            match r {
                Ok(()) => json(200, &serde_json::json!({"ok": true}), o),
                Err(e) => err(500, e.to_string(), o),
            }
        }
        _ => err(404, "not found", o),
    }
}

pub fn start(app: AppHandle) {
    std::thread::spawn(move || {
        let server = match Server::http(("127.0.0.1", PORT)) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("bridge: cannot listen on {PORT}: {e}");
                return;
            }
        };
        for mut req in server.incoming_requests() {
            fn get(req: &tiny_http::Request, name: &'static str) -> Option<String> {
                req.headers()
                    .iter()
                    .find(|h| h.field.equiv(name))
                    .map(|h| h.value.as_str().to_string())
            }
            let host = get(&req, "Host");
            let origin = get(&req, "Origin");
            if !request_allowed(host.as_deref(), origin.as_deref()) {
                crate::logging::warn(format!("bridge 403 method={} path={} origin={}", req.method(), req.url().split('?').next().unwrap_or(""), origin.as_deref().unwrap_or("<none>")));
                let _ = req.respond(err(403, "forbidden", None));
                continue;
            }
            // Probing takes seconds: answer each request on its own thread.
            let app = app.clone();
            std::thread::spawn(move || {
                let resp = handle(&app, &mut req, origin.as_deref());
                if resp.status_code().0 >= 400 {
                    crate::logging::warn(format!("bridge {} method={} path={} origin={}", resp.status_code().0, req.method(), req.url().split('?').next().unwrap_or(""), origin.as_deref().unwrap_or("<none>")));
                }
                let _ = req.respond(resp);
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::TempDir;

    #[test]
    fn browser_origins() {
        assert!(request_allowed(Some("127.0.0.1:47219"), Some("chrome-extension://abc")));
        for origin in ["http://evil.example", "https://localhost", "null", ""] {
            assert!(!request_allowed(Some("127.0.0.1:47219"), Some(origin)), "{origin}");
        }
    }

    #[test]
    fn hosts_require_loopback_and_bridge_port() {
        for host in ["127.0.0.1:47219", "localhost:47219"] {
            assert!(host_allowed(host), "{host}");
            assert!(request_allowed(Some(host), Some("chrome-extension://abc")));
            assert!(request_allowed(Some(host), None));
        }
        for host in ["evil.com", "127.0.0.1:80", "localhost", "", "127.0.0.1:47219.evil.com"] {
            assert!(!host_allowed(host), "{host}");
            assert!(!request_allowed(Some(host), Some("chrome-extension://abc")));
        }
        assert!(!request_allowed(None, Some("chrome-extension://abc")));
        assert!(!request_allowed(None, None));
    }

    #[test]
    fn download_urls_require_http() {
        for url in ["http://example.com/video", "https://example.com/video"] {
            assert!(is_http(url));
        }
        for url in ["file:///video.mp4", "javascript:alert(1)", "ftp://example.com/video", ""] {
            assert!(!is_http(url), "{url}");
        }
    }

    #[test]
    fn open_requires_existing_media_within_downloads() {
        let temp = TempDir::new();
        let root = temp.0.join("downloads");
        std::fs::create_dir_all(root.join("nested")).unwrap();
        let inside = root.join("nested/video.MP4");
        let outside = temp.0.join("outside.mp4");
        let text = root.join("notes.txt");
        for p in [&inside, &outside, &text] {
            std::fs::write(p, b"test").unwrap();
        }
        assert_eq!(inside_downloads_at(&root, &inside), Some(std::fs::canonicalize(&inside).unwrap()));
        for p in [outside, root.join("../outside.mp4"), text, root.clone(), root.join("missing.mp4")] {
            assert!(inside_downloads_at(&root, &p).is_none(), "{}", p.display());
        }
        let sibling = temp.0.join("downloads-other");
        std::fs::create_dir(&sibling).unwrap();
        let sibling_file = sibling.join("video.mp4");
        std::fs::write(&sibling_file, b"test").unwrap();
        assert!(inside_downloads_at(&root, &sibling_file).is_none());
    }

    #[test]
    fn open_rejects_symlink_escaping_downloads() {
        let temp = TempDir::new();
        let root = temp.0.join("downloads");
        std::fs::create_dir(&root).unwrap();
        let outside = temp.0.join("outside.mp4");
        std::fs::write(&outside, b"test").unwrap();
        let link = root.join("link.mp4");
        #[cfg(windows)]
        let result = std::os::windows::fs::symlink_file(&outside, &link);
        #[cfg(unix)]
        let result = std::os::unix::fs::symlink(&outside, &link);
        match result {
            Ok(()) => assert!(inside_downloads_at(&root, &link).is_none()),
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                eprintln!("symlink test skipped: {e}");
            }
            Err(e) => panic!("cannot create test symlink: {e}"),
        }
    }
}
