//! Site cookies sent by the browser extension.
//!
//! Several Chinese sites (Douyin web, Bilibili HD, Xiaohongshu, Ixigua…) only
//! serve video to a browser that has visited them. The extension sends that
//! site's cookies with a link; they are kept per site in Netscape format and
//! passed to yt-dlp with `--cookies`. They never leave this computer.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tauri::{AppHandle, Manager};

#[derive(Debug, Clone, Deserialize)]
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
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::site_of;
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
