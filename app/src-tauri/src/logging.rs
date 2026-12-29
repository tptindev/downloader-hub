//! Small best-effort file logger and the diagnostics export command.
use std::fmt::Display;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Manager};

const MAX_LOG_BYTES: u64 = 1024 * 1024;
static LOG_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);

pub fn init(app: &AppHandle) {
    if let Ok(dir) = app.path().app_local_data_dir() {
        let dir = dir.join("logs");
        if fs::create_dir_all(&dir).is_ok() {
            if let Ok(mut target) = LOG_DIR.lock() {
                *target = Some(dir);
            }
        }
    }
}

pub fn info(msg: impl Display) {
    log("INFO", msg);
}
pub fn warn(msg: impl Display) {
    log("WARN", msg);
}
// Public for downloader and other callers added by the lead.
#[allow(dead_code)]
pub fn error(msg: impl Display) {
    log("ERROR", msg);
}

fn log(level: &str, msg: impl Display) {
    if let Ok(guard) = LOG_DIR.lock() {
        if let Some(dir) = guard.as_ref() {
            let line = format!(
                "{} {level} {}\n",
                timestamp(now(), false),
                redact(&msg.to_string()).replace(['\r', '\n'], " ")
            );
            let _ = append(dir, line.as_bytes());
        }
    }
}

fn append(dir: &Path, bytes: &[u8]) -> io::Result<()> {
    let path = dir.join("app.log");
    let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    if size > 0 && size.saturating_add(bytes.len() as u64) > MAX_LOG_BYTES {
        let oldest = dir.join("app.4.log");
        if oldest.exists() {
            fs::remove_file(oldest)?;
        }
        for n in (1..4).rev() {
            let src = dir.join(format!("app.{n}.log"));
            if src.exists() {
                fs::rename(src, dir.join(format!("app.{}.log", n + 1)))?;
            }
        }
        fs::rename(&path, dir.join("app.1.log"))?;
    }
    // Bound even a single unusually large message; truncate only on a UTF-8 boundary.
    let truncated = bytes.len() > MAX_LOG_BYTES as usize;
    let mut end = if truncated {
        MAX_LOG_BYTES as usize - 1
    } else {
        bytes.len()
    };
    while end < bytes.len() && bytes[end] & 0xc0 == 0x80 {
        end -= 1;
    }
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    file.write_all(&bytes[..end])?;
    if truncated {
        file.write_all(b"\n")?;
    }
    file.flush()
}

/// Remove cookie lines and sensitive URL query values before anything reaches disk.
pub fn redact(text: &str) -> String {
    text.lines()
        .map(|line| {
            let lower = line.to_ascii_lowercase();
            // Cookie headers (including Set-Cookie), cookie dumps and cookie log lines
            // are discarded completely. Query parameter names are handled below.
            let cookie_line = lower.match_indices("cookie").any(|(i, _)| {
                let before = lower[..i].chars().next_back();
                let suffix = &lower[i + 6..];
                let after = suffix.strip_prefix('s').unwrap_or(suffix).chars().next();
                !matches!(before, Some('?' | '&'))
                    && !before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '/')
                    && !after.is_some_and(|c| c.is_ascii_alphanumeric())
            });
            if cookie_line {
                return "<redacted cookie line>".to_string();
            }
            let mut out = String::new();
            let mut rest = line;
            while let Some(start) = rest.find(['?', '&']) {
                out.push_str(&rest[..=start]);
                rest = &rest[start + 1..];
                let key_end = rest
                    .find(['=', '&', '#', ' ', '\t', '"', '\''])
                    .unwrap_or(rest.len());
                if rest.as_bytes().get(key_end) != Some(&b'=') {
                    continue;
                }
                let key = url::form_urlencoded::parse(format!("{}=", &rest[..key_end]).as_bytes())
                    .next()
                    .map(|(k, _)| k.to_ascii_lowercase())
                    .unwrap_or_default();
                if [
                    "token",
                    "sig",
                    "signature",
                    "key",
                    "auth",
                    "session",
                    "cookie",
                ]
                .contains(&key.as_str())
                {
                    out.push_str(&rest[..=key_end]);
                    out.push_str("<redacted>");
                    rest = &rest[key_end + 1..];
                    let end = rest
                        .find(['&', '#', ' ', '\t', '"', '\'', '<', '>'])
                        .unwrap_or(rest.len());
                    rest = &rest[end..];
                }
            }
            out.push_str(rest);
            out
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn timestamp(seconds: u64, compact: bool) -> String {
    // Gregorian civil date from days since the Unix epoch (400-year eras).
    let days = (seconds / 86400) as i64 + 719468;
    let era = days / 146097;
    let doe = days - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    year += i64::from(month <= 2);
    let h = seconds / 3600 % 24;
    let m = seconds / 60 % 60;
    let s = seconds % 60;
    if compact {
        format!("{year:04}{month:02}{day:02}-{h:02}{m:02}{s:02}")
    } else {
        format!("{year:04}-{month:02}-{day:02}T{h:02}:{m:02}:{s:02}Z")
    }
}

fn windows_version() -> String {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("cmd")
            .args(["/c", "ver"])
            .creation_flags(crate::tools::CREATE_NO_WINDOW)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_else(|| "unknown".into())
    }
    #[cfg(not(windows))]
    "unavailable (not Windows)".into()
}

// Keep the rest of the download path intact, hiding only the profile name.
fn redact_user(path: &str, home: Option<&str>) -> String {
    if let Some(home) = home {
        let home = home.trim_end_matches(['\\', '/']);
        let normalized = path.replace('\\', "/");
        let normalized_home = home.replace('\\', "/");
        if !normalized_home.is_empty()
            && normalized
                .get(..normalized_home.len())
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(&normalized_home))
            && (normalized.len() == normalized_home.len()
                || normalized.as_bytes().get(normalized_home.len()) == Some(&b'/'))
        {
            if let Some(start) = home.rfind(['\\', '/']) {
                return format!("{}<user>{}", &home[..=start], &path[home.len()..]);
            }
        }
    }
    path.to_string()
}

/// Replaces the profile folder wherever it appears in free text (tool paths
/// in info.txt), also in its JSON-escaped form.
fn hide_home(text: &str, home: Option<&str>) -> String {
    let Some(home) = home.map(|h| h.trim_end_matches(['\\', '/'])).filter(|h| !h.is_empty()) else {
        return text.to_string();
    };
    let hidden = redact_user(home, Some(home));
    // Windows paths ignore case and take either slash; match all spellings.
    let forms = [home.to_string(), home.replace('\\', "\\\\"), home.replace('\\', "/")];
    let mut out = text.to_string();
    for (form, with) in forms.iter().zip([hidden.clone(), hidden.replace('\\', "\\\\"), hidden.replace('\\', "/")]) {
        out = replace_ignore_case(&out, form, &with);
    }
    out
}

/// ASCII case-insensitive replace (profile paths are compared that way).
fn replace_ignore_case(text: &str, from: &str, to: &str) -> String {
    if from.is_empty() {
        return text.to_string();
    }
    let (lower, needle) = (text.to_ascii_lowercase(), from.to_ascii_lowercase());
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (i, _) in lower.match_indices(&needle) {
        out.push_str(&text[last..i]);
        out.push_str(to);
        last = i + from.len();
    }
    out.push_str(&text[last..]);
    out
}

#[tauri::command]
pub async fn export_diagnostics(app: AppHandle, dest_dir: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let logs = app
            .path()
            .app_local_data_dir()
            .map_err(|e| e.to_string())?
            .join("logs");
        let settings = app
            .path()
            .app_config_dir()
            .map_err(|e| e.to_string())?
            .join("settings.json");
        let info = format!(
            "version: {}\nWindows: {}\ntools: {}\n",
            env!("CARGO_PKG_VERSION"),
            windows_version(),
            serde_json::to_string_pretty(&crate::tools::status(&app)).map_err(|e| e.to_string())?
        );
        export_to(
            Path::new(&dest_dir),
            &logs,
            &settings,
            &info,
            std::env::var("USERPROFILE").ok().as_deref(),
        )
        .map(|p| p.to_string_lossy().into_owned())
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

fn export_to(
    dest: &Path,
    logs: &Path,
    settings: &Path,
    info: &str,
    home: Option<&str>,
) -> Result<PathBuf, Box<dyn std::error::Error + Send + Sync>> {
    let path = dest.join(format!(
        "DownloaderHub-diagnostics-{}.zip",
        timestamp(now(), true)
    ));
    // Never overwrite an earlier export made in the same second.
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;
    let result = (|| {
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        let mut settings_note = "";
        let settings = match fs::read(settings) {
            Ok(bytes) => match serde_json::from_slice::<crate::settings::Settings>(&bytes) {
                Ok(settings) => settings,
                Err(_) => {
                    settings_note = "\nsettings.json: invalid JSON; exported defaults\n";
                    warn("Diagnostics: invalid settings JSON; exporting defaults");
                    crate::settings::Settings::default()
                }
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => crate::settings::Settings::default(),
            Err(e) => return Err(e.into()),
        };
        zip.start_file("info.txt", options)?;
        zip.write_all(redact(&hide_home(&format!("{info}{settings_note}"), home)).as_bytes())?;
        let mut value = serde_json::to_value(settings)?;
        if let Some(dir) = value.get_mut("download_dir") {
            if let Some(text) = dir.as_str() {
                *dir = serde_json::Value::String(redact_user(text, home));
            }
        }
        zip.start_file("settings.json", options)?;
        zip.write_all(&serde_json::to_vec_pretty(&value)?)?;
        // Keep file reads consistent with writes and rotation by this process.
        let _log_guard = LOG_DIR.lock().unwrap_or_else(|e| e.into_inner());
        match fs::read_dir(logs) {
            Ok(entries) => {
                for entry in entries {
                    let entry = entry?;
                    // Do not follow symlinks or descend into any directories.
                    if entry.file_type()?.is_file()
                        && entry.path().extension().is_some_and(|e| e == "log")
                    {
                        zip.start_file(
                            format!("logs/{}", entry.file_name().to_string_lossy()),
                            options,
                        )?;
                        // yt-dlp errors quote paths under the profile folder.
                        zip.write_all(redact(&hide_home(&fs::read_to_string(entry.path())?, home)).as_bytes())?;
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        zip.finish()?;
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
    })();
    if let Err(e) = result {
        let _ = fs::remove_file(&path);
        return Err(e);
    }
    Ok(path)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Read;
    use std::sync::atomic::{AtomicU64, Ordering};

    pub struct TempDir(pub PathBuf);
    impl TempDir {
        pub fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let dir = std::env::temp_dir().join(format!(
                "dlh-diag-{}-{}-{}",
                std::process::id(),
                now(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn redacts_secrets() {
        for key in [
            "token",
            "sig",
            "signature",
            "key",
            "auth",
            "session",
            "cookie",
            "TOKEN",
            "%74oken",
        ] {
            let result = redact(&format!("GET https://site/a?ok=1&{key}=secret&next=2"));
            assert!(!result.contains("secret"), "{result}");
            assert!(result.contains("ok=1") && result.contains("next=2"));
        }
        assert!(
            !redact("Cookie: a=secret; b=other\nSet-Cookie: c=secret\ncookie dump secret")
                .contains("secret")
        );
        assert_eq!(
            redact("safe café https://site/?q=hello"),
            "safe café https://site/?q=hello"
        );
        assert!(!redact("https://site/?token=one https://site/?auth=two").contains("one"));
        for line in ["cookies: session=secret", "{\"cookies\": [\"secret\"]}"] {
            assert!(!redact(line).contains("secret"));
        }
        assert_eq!(
            redact("bridge 400 method=POST path=/cookies origin=<none>"),
            "bridge 400 method=POST path=/cookies origin=<none>"
        );
    }

    #[test]
    fn utc_dates() {
        assert_eq!(timestamp(0, false), "1970-01-01T00:00:00Z");
        assert_eq!(timestamp(951782400, false), "2000-02-29T00:00:00Z");
        assert_eq!(timestamp(1798560000, true), "20261229-160000");
    }

    #[test]
    fn oversized_log_keeps_utf8_and_newline() {
        let dir = TempDir::new();
        let message = "\u{e9}".repeat(MAX_LOG_BYTES as usize);
        append(&dir.0, message.as_bytes()).unwrap();
        let text = fs::read_to_string(dir.0.join("app.log")).unwrap();
        assert!(text.ends_with('\n'));
        assert!(text.len() <= MAX_LOG_BYTES as usize);
    }

    #[test]
    fn rotates_five_files() {
        let dir = TempDir::new();
        for n in 0..7 {
            append(&dir.0, &vec![b'a' + n; MAX_LOG_BYTES as usize]).unwrap();
        }
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 5);
        assert_eq!(fs::read(dir.0.join("app.log")).unwrap()[0], b'g');
        assert_eq!(fs::read(dir.0.join("app.4.log")).unwrap()[0], b'c');
    }

    #[test]
    fn exports_corrupt_settings_as_defaults() {
        let dir = TempDir::new();
        let settings = dir.0.join("settings.json");
        fs::write(&settings, "{broken secret").unwrap();
        let path = export_to(
            &dir.0,
            &dir.0.join("missing-logs"),
            &settings,
            "version: test",
            std::env::var("USERPROFILE").ok().as_deref(),
        )
        .unwrap();
        let mut zip = zip::ZipArchive::new(fs::File::open(path).unwrap()).unwrap();
        let mut info = String::new();
        zip.by_name("info.txt")
            .unwrap()
            .read_to_string(&mut info)
            .unwrap();
        assert!(info.contains("invalid JSON; exported defaults"));
        let mut text = String::new();
        zip.by_name("settings.json")
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        assert!(!text.contains("secret"));
        assert!(serde_json::from_str::<crate::settings::Settings>(&text).is_ok());
        assert_eq!(fs::read_to_string(settings).unwrap(), "{broken secret");
    }

    #[test]
    fn exports_only_diagnostics_and_hides_profile_name() {
        let dir = TempDir::new();
        let logs = dir.0.join("logs");
        fs::create_dir(&logs).unwrap();
        fs::write(
            logs.join("app.log"),
            "https://site/?token=secret\nCookie: secret\nERROR: unable to open for writing: C:\\Users\\Alice\\Downloads\\x.part\nc:/users/alice/x",
        )
        .unwrap();
        fs::create_dir(dir.0.join("cookies")).unwrap();
        fs::write(dir.0.join("cookies/private.txt"), "secret").unwrap();
        let settings = dir.0.join("settings.json");
        fs::write(
            &settings,
            r#"{"download_dir":"C:\\Users\\Alice\\Downloads\\Hub","language":"vi"}"#,
        )
        .unwrap();
        let path = export_to(
            &dir.0,
            &logs,
            &settings,
            "version: test\ntools: {}",
            Some(r"C:\Users\Alice"),
        )
        .unwrap();
        let mut zip = zip::ZipArchive::new(fs::File::open(path).unwrap()).unwrap();
        assert_eq!(zip.len(), 3);
        for name in ["settings.json", "logs/app.log", "info.txt"] {
            let mut text = String::new();
            zip.by_name(name)
                .unwrap()
                .read_to_string(&mut text)
                .unwrap();
            assert!(!text.contains("secret"));
            assert!(!text.contains("Alice"));
        }
        assert_eq!(
            hide_home(r#"ytdlp: C:\Users\Alice\AppData\x.exe "C:\\Users\\Alice\\bin""#, Some(r"C:\Users\Alice")),
            r#"ytdlp: C:\Users\<user>\AppData\x.exe "C:\\Users\\<user>\\bin""#
        );
        assert_eq!(
            redact_user(r"D:\Media", Some(r"C:\Users\Alice")),
            r"D:\Media"
        );
        assert_eq!(
            redact_user(r"C:\Users\Alice2\Media", Some(r"C:\Users\Alice")),
            r"C:\Users\Alice2\Media"
        );
    }
}
