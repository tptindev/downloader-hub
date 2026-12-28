//! Site cookies sent by the browser extension.
//!
//! Several Chinese sites (Douyin web, Bilibili HD, Xiaohongshu, Ixigua…) only
//! serve video to a browser that has visited them. The extension sends that
//! site's cookies with a link; they are kept per site in Netscape format and
//! passed to yt-dlp with `--cookies`. They never leave this computer.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tauri::{AppHandle, Manager};

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct BrowserCookie {
    pub domain: String,
    pub name: String,
    pub value: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub secure: Option<bool>,
    #[serde(default, rename = "httpOnly")]
    pub http_only: Option<bool>,
    #[serde(default, rename = "hostOnly")]
    pub host_only: Option<bool>,
    #[serde(default, rename = "expirationDate")]
    pub expiration_date: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SiteCookies {
    pub site: String,
    pub count: usize,
    pub updated: u64,
}

/// Domains that share one login, mapped to the file they are stored under.
const ALIASES: &[(&str, &str)] = &[
    ("iesdouyin.com", "douyin.com"),
    ("douyinvod.com", "douyin.com"),
    ("b23.tv", "bilibili.com"),
    ("xhslink.com", "xiaohongshu.com"),
    ("rednote.com", "xiaohongshu.com"),
    ("chenzhongtech.com", "kuaishou.com"),
    ("gifshow.com", "kuaishou.com"),
    ("youtu.be", "youtube.com"),
];

/// Registrable domain, good enough for the sites we care about
/// (`www.v.qq.com` → `qq.com`, `x.sina.com.cn` → `sina.com.cn`).
pub fn site_of(host: &str) -> String {
    let host = host.trim_start_matches('.').to_ascii_lowercase();
    let parts: Vec<&str> = host.split('.').filter(|p| !p.is_empty()).collect();
    let two_level = ["com.cn", "net.cn", "org.cn", "gov.cn", "com.hk", "com.tw", "co.jp", "co.uk", "com.vn"];
    let n = parts.len();
    let site = if n >= 3 && two_level.contains(&format!("{}.{}", parts[n - 2], parts[n - 1]).as_str()) {
        parts[n - 3..].join(".")
    } else if n >= 2 {
        parts[n - 2..].join(".")
    } else {
        host.clone()
    };
    ALIASES
        .iter()
        .find(|(from, _)| *from == site)
        .map(|(_, to)| to.to_string())
        .unwrap_or(site)
}

fn dir(app: &AppHandle) -> PathBuf {
    app.path()
        .app_local_data_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("cookies")
}

fn safe_name(site: &str) -> String {
    site.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' }).collect()
}

/// Stores cookies, one file per site. Returns the sites written.
pub fn save(app: &AppHandle, cookies: &[BrowserCookie]) -> Result<Vec<String>, String> {
    use std::collections::BTreeMap;
    let mut by_site: BTreeMap<String, Vec<&BrowserCookie>> = BTreeMap::new();
    for c in cookies {
        if c.name.is_empty() || c.domain.is_empty() {
            continue;
        }
        by_site.entry(site_of(&c.domain)).or_default().push(c);
    }
    let d = dir(app);
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    for (site, list) in &by_site {
        let mut out = String::from("# Netscape HTTP Cookie File\n# Sent by the Downloader Hub browser extension\n");
        for c in list {
            // Values with tabs/newlines would break the format.
            if c.value.contains(['\t', '\n', '\r']) {
                continue;
            }
            let host_only = c.host_only.unwrap_or(!c.domain.starts_with('.'));
            let domain = if host_only {
                c.domain.trim_start_matches('.').to_string()
            } else if c.domain.starts_with('.') {
                c.domain.clone()
            } else {
                format!(".{}", c.domain)
            };
            let prefix = if c.http_only.unwrap_or(false) { "#HttpOnly_" } else { "" };
            out.push_str(&format!(
                "{prefix}{domain}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                if host_only { "FALSE" } else { "TRUE" },
                c.path.as_deref().unwrap_or("/"),
                if c.secure.unwrap_or(false) { "TRUE" } else { "FALSE" },
                c.expiration_date.map(|e| e as i64).unwrap_or(0),
                c.name,
                c.value
            ));
        }
        std::fs::write(d.join(format!("{}.txt", safe_name(site))), out).map_err(|e| e.to_string())?;
    }
    Ok(by_site.into_keys().collect())
}

/// Cookie file for the site of `url`, if the extension has sent one.
pub fn file_for_url(app: &AppHandle, url: &str) -> Option<PathBuf> {
    let host = url::Url::parse(url).ok()?.host_str()?.to_string();
    let p = dir(app).join(format!("{}.txt", safe_name(&site_of(&host))));
    p.is_file().then_some(p)
}

// ------------------------------------------------------------ TikTok shop media
//
// TikTok shop videos (with a cart) have no video link in their web data, so
// yt-dlp finds only the audio. The extension sends the MP4 links its player
// loaded, with tiktok.com cookies (those links answer 403 without them). They
// are kept per video id for an hour in `hints/tiktok.json`; the dlh plugin
// reads that file (path in DLH_TIKTOK_HINTS) and adds the link whose length
// matches the video, only when TikTok gave no video format.

const HINT_TTL: u64 = 3600;
/// Visitor cookies the played links check (`tk=tt_chain_token`); login cookies are never kept.
const MEDIA_COOKIES: &[&str] = &["tt_chain_token", "ttwid", "msToken"];
const MAX_HINTS: usize = 30;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct MediaHint {
    urls: Vec<String>,
    cookies: Vec<BrowserCookie>,
    at: u64,
}

/// TikTok video id of a page link (`/@user/video/123`, `/video/123`, `/v/123`).
pub fn tiktok_id(url: &str) -> Option<String> {
    let u = url::Url::parse(url).ok()?;
    let host = u.host_str()?.to_ascii_lowercase();
    if host != "tiktok.com" && !host.ends_with(".tiktok.com") {
        return None;
    }
    let mut segs = u.path_segments()?;
    while let Some(s) = segs.next() {
        if s == "video" || s == "v" {
            let id = segs.next()?;
            return (!id.is_empty() && id.len() < 32 && id.bytes().all(|b| b.is_ascii_digit())).then(|| id.to_string());
        }
    }
    None
}

/// Only TikTok's own media hosts, over https.
fn media_url_ok(s: &str) -> bool {
    let Ok(u) = url::Url::parse(s) else { return false };
    let host = u.host_str().unwrap_or("").to_ascii_lowercase();
    u.scheme() == "https"
        && u.port().is_none()
        && u.username().is_empty()
        && u.password().is_none()
        && s.len() <= 4096
        && ["tiktok.com", "tiktokcdn.com", "tiktokcdn-us.com", "tiktokv.com"]
            .iter()
            .any(|d| host.ends_with(&format!(".{d}")))
}

fn hints_path(app: &AppHandle) -> PathBuf {
    app.path()
        .app_local_data_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("hints")
        .join("tiktok.json")
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn load_hints(path: &std::path::Path) -> std::collections::BTreeMap<String, MediaHint> {
    let mut m: std::collections::BTreeMap<String, MediaHint> = std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let t = now();
    m.retain(|_, h| t.saturating_sub(h.at) < HINT_TTL);
    m
}

/// Keeps the played MP4 links of the TikTok video at `page_url`.
/// Returns false when the link is not a TikTok video or no link is usable.
pub fn save_tiktok_media(app: &AppHandle, page_url: &str, urls: &[String], cookies: &[BrowserCookie]) -> Result<bool, String> {
    let Some(id) = tiktok_id(page_url) else { return Ok(false) };
    let urls: Vec<String> = urls.iter().filter(|u| media_url_ok(u)).take(12).cloned().collect();
    if urls.is_empty() {
        return Ok(false);
    }
    let cookies: Vec<BrowserCookie> = cookies
        .iter()
        .filter(|c| site_of(&c.domain) == "tiktok.com" && MEDIA_COOKIES.contains(&c.name.as_str()))
        .cloned()
        .collect();
    let path = hints_path(app);
    let mut m = load_hints(&path);
    m.insert(id, MediaHint { urls, cookies, at: now() });
    while m.len() > MAX_HINTS {
        let oldest = m.iter().min_by_key(|(_, h)| h.at).map(|(k, _)| k.clone());
        match oldest {
            Some(k) => m.remove(&k),
            None => break,
        };
    }
    std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::write(&path, serde_json::to_string(&m).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    Ok(true)
}

/// The hints file, if it holds a fresh entry (passed to yt-dlp for the plugin).
/// Expired entries, and their cookies, are dropped from disk here.
pub fn tiktok_hints_file(app: &AppHandle) -> Option<PathBuf> {
    let path = hints_path(app);
    let text = std::fs::read_to_string(&path).ok()?;
    let fresh = load_hints(&path);
    if fresh.is_empty() {
        let _ = std::fs::remove_file(&path);
        return None;
    }
    if let Ok(t) = serde_json::to_string(&fresh) {
        if t != text {
            let _ = std::fs::write(&path, t);
        }
    }
    Some(path)
}

pub fn list(app: &AppHandle) -> Vec<SiteCookies> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir(app)) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("txt") {
                continue;
            }
            let count = std::fs::read_to_string(&p)
                .map(|t| t.lines().filter(|l| !l.is_empty() && (!l.starts_with('#') || l.starts_with("#HttpOnly_"))).count())
                .unwrap_or(0);
            let updated = e
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            out.push(SiteCookies {
                site: p.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
                count,
                updated,
            });
        }
    }
    out.sort_by(|a, b| a.site.cmp(&b.site));
    out
}

pub fn clear(app: &AppHandle, site: Option<&str>) -> Result<(), String> {
    match site {
        Some(s) => {
            let p = dir(app).join(format!("{}.txt", safe_name(s)));
            if p.exists() {
                std::fs::remove_file(p).map_err(|e| e.to_string())?;
            }
        }
        None => {
            let d = dir(app);
            if d.exists() {
                std::fs::remove_dir_all(d).map_err(|e| e.to_string())?;
            }
        }
    }
    // The shop-video links carry tiktok.com cookies too.
    if site.is_none_or(|s| s == "tiktok.com") {
        let _ = std::fs::remove_file(hints_path(app));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{media_url_ok, site_of, tiktok_id};

    #[test]
    fn tiktok_ids() {
        assert_eq!(tiktok_id("https://www.tiktok.com/@a.b/video/7720611888652111124?_r=1").as_deref(), Some("7720611888652111124"));
        assert_eq!(tiktok_id("https://m.tiktok.com/v/123.html").as_deref(), None);
        assert_eq!(tiktok_id("https://www.tiktok.com/video/42").as_deref(), Some("42"));
        assert_eq!(tiktok_id("https://vt.tiktok.com/ZSt82Pgcs/"), None);
        assert_eq!(tiktok_id("https://evil.com/@a/video/1"), None);
        assert_eq!(tiktok_id("https://tiktok.com.evil.com/@a/video/1"), None);
    }

    #[test]
    fn media_hosts() {
        assert!(media_url_ok("https://v16-webapp-prime.tiktok.com/video/tos/x/?mime_type=video_mp4"));
        assert!(media_url_ok("https://v19.tiktokcdn-us.com/a"));
        assert!(!media_url_ok("http://v16-webapp-prime.tiktok.com/video/"));
        assert!(!media_url_ok("https://tiktok.com.evil.com/video/"));
        assert!(!media_url_ok("https://127.0.0.1/video/"));
        assert!(!media_url_ok("https://a@v16.tiktok.com/video/"));
        assert!(!media_url_ok("https://v16.tiktok.com:8443/video/"));
    }

    #[test]
    fn sites() {
        assert_eq!(site_of("www.douyin.com"), "douyin.com");
        assert_eq!(site_of(".iesdouyin.com"), "douyin.com");
        assert_eq!(site_of("v.qq.com"), "qq.com");
        assert_eq!(site_of("video.sina.com.cn"), "sina.com.cn");
        assert_eq!(site_of("b23.tv"), "bilibili.com");
        assert_eq!(site_of("www.rednote.com"), "xiaohongshu.com");
    }
}
