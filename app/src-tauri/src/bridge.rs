//! Local HTTP bridge for the browser extension.
//!
//! Listens on 127.0.0.1 only. Requests coming from a browser always carry an
//! `Origin` header, and only extension origins are accepted, so ordinary web
//! pages cannot trigger downloads. The `Host` header is checked to block DNS
//! rebinding.

use crate::AppState;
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

pub fn start(app: AppHandle) {
    std::thread::spawn(move || {
        let server = match Server::http(("127.0.0.1", PORT)) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("bridge: cannot listen on {PORT}: {e}");
                return;
            }
        };
        let hosts = [format!("127.0.0.1:{PORT}"), format!("localhost:{PORT}")];
        for mut req in server.incoming_requests() {
            fn get(req: &tiny_http::Request, name: &'static str) -> Option<String> {
                req.headers()
                    .iter()
                    .find(|h| h.field.equiv(name))
                    .map(|h| h.value.as_str().to_string())
            }
            let host_ok = get(&req, "Host").is_some_and(|h| hosts.contains(&h));
            let origin = get(&req, "Origin");
            let origin_ok = origin.as_deref().is_none_or(allowed_origin);
            if !host_ok || !origin_ok {
                let _ = req.respond(json(403, &serde_json::json!({"ok": false, "error": "forbidden"}), None));
                continue;
            }
            let o = origin.as_deref();
            let enabled = app.state::<AppState>().settings.lock().unwrap().bridge_enabled;
            let method = req.method().clone();
            let path = req.url().to_string();
            let resp = match (&method, path.as_str()) {
                (&Method::Options, _) => json(204, &(), o),
                (&Method::Get, "/ping") => json(
                    200,
                    &serde_json::json!({
                        "ok": true,
                        "app": "Downloader Hub",
                        "version": env!("CARGO_PKG_VERSION"),
                        "enabled": enabled,
                    }),
                    o,
                ),
                (&Method::Post, "/download") if !enabled => json(
                    423,
                    &serde_json::json!({"ok": false, "error": "Browser extension is turned off in the app settings."}),
                    o,
                ),
                (&Method::Post, "/download") => {
                    let mut body = String::new();
                    let _ = req.as_reader().take(64 * 1024).read_to_string(&mut body);
                    match serde_json::from_str::<ExternalRequest>(&body) {
                        Ok(r) if r.url.starts_with("http://") || r.url.starts_with("https://") => {
                            submit(&app, r);
                            json(200, &serde_json::json!({"ok": true}), o)
                        }
                        _ => json(400, &serde_json::json!({"ok": false, "error": "invalid url"}), o),
                    }
                }
                _ => json(404, &serde_json::json!({"ok": false, "error": "not found"}), o),
            };
            let _ = req.respond(resp);
        }
    });
}
