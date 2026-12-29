//! Media files in the download folder, for the player and the MCP server.

use serde::Serialize;
use std::path::Path;

#[derive(Debug, Clone, Serialize)]
pub struct MediaFile {
    pub path: String,
    pub name: String,
    /// Sub-folder inside the download folder (usually the site, e.g. "TikTok").
    pub folder: String,
    pub kind: String,
    pub ext: String,
    pub size: u64,
    pub modified: u64,
}

const VIDEO: &[&str] = &["mp4", "mkv", "webm", "mov", "m4v", "avi", "flv", "ts"];
const AUDIO: &[&str] = &["mp3", "m4a", "aac", "opus", "ogg", "flac", "wav", "weba"];
const IMAGE: &[&str] = &["jpg", "jpeg", "png", "webp", "gif"];

pub fn kind_of(ext: &str) -> Option<&'static str> {
    let e = ext.to_ascii_lowercase();
    if VIDEO.contains(&e.as_str()) {
        Some("video")
    } else if AUDIO.contains(&e.as_str()) {
        Some("audio")
    } else if IMAGE.contains(&e.as_str()) {
        Some("image")
    } else {
        None
    }
}

fn walk(root: &Path, dir: &Path, depth: u32, out: &mut Vec<MediaFile>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(meta) = e.metadata() else { continue };
        if meta.is_dir() {
            let unfinished = p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(crate::downloader::WORK_PREFIX));
            if depth < 4 && !unfinished {
                walk(root, &p, depth + 1, out);
            }
            continue;
        }
        let ext = p.extension().and_then(|x| x.to_str()).unwrap_or("").to_string();
        let Some(kind) = kind_of(&ext) else { continue };
        // Skip yt-dlp's partial or intermediate files.
        let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if name.ends_with(".part") || name.contains(".part-Frag") || name.contains(".temp.") || is_stream_part(&name) {
            continue;
        }
        let folder = p
            .parent()
            .and_then(|par| par.strip_prefix(root).ok())
            .map(|r| r.to_string_lossy().into_owned())
            .unwrap_or_default();
        out.push(MediaFile {
            path: p.to_string_lossy().into_owned(),
            name,
            folder,
            kind: kind.to_string(),
            ext: ext.to_ascii_lowercase(),
            size: meta.len(),
            modified: meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0),
        });
    }
}

/// `video.f299.mp4` – an unmerged stream yt-dlp leaves while working.
fn is_stream_part(name: &str) -> bool {
    let stem = name.rsplit_once('.').map(|(s, _)| s).unwrap_or(name);
    stem.rsplit_once('.')
        .is_some_and(|(_, tail)| tail.len() > 1 && tail.starts_with('f') && tail[1..].chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        && stem.rsplit_once('.').is_some_and(|(_, t)| t[1..].chars().any(|c| c.is_ascii_digit()))
}

/// Media files under `root`, newest first, optionally filtered.
pub fn list(root: &str, query: Option<&str>, kind: Option<&str>, limit: usize) -> Vec<MediaFile> {
    let root = Path::new(root);
    let mut out = Vec::new();
    walk(root, root, 0, &mut out);
    let q = query.map(|q| q.to_lowercase()).filter(|q| !q.is_empty());
    out.retain(|f| {
        kind.is_none_or(|k| k == "all" || f.kind == k)
            && q.as_ref().is_none_or(|q| f.name.to_lowercase().contains(q) || f.folder.to_lowercase().contains(q))
    });
    out.sort_by_key(|f| std::cmp::Reverse(f.modified));
    out.truncate(limit);
    out
}


// ------------------------------------------------------------------ thumbnails & metadata

#[derive(Debug, Clone, Serialize, serde::Deserialize, Default)]
pub struct MediaMeta {
    /// JPEG thumbnail in the app cache (served through the asset protocol).
    pub thumb: Option<String>,
    pub duration: Option<f64>,
    pub vcodec: Option<String>,
    pub acodec: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

fn fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn no_window(cmd: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(crate::tools::CREATE_NO_WINDOW);
    }
    let _ = cmd;
}

/// Name of a file's cached metadata (`<key>.json`) and thumbnail (`<key>.jpg`).
fn cache_key(path: &Path, md: &std::fs::Metadata) -> String {
    let mtime = md
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{:016x}", fnv(&format!("{}|{}|{}", path.to_string_lossy(), md.len(), mtime)))
}

#[derive(Debug, Clone, Serialize)]
pub struct Deleted {
    pub path: String,
    pub ok: bool,
    pub error: Option<String>,
}

/// Deletes files for good (not to the Recycle Bin), with their cached
/// metadata and thumbnail. Only regular media files inside `root`; anything
/// else is refused. One result per path, in order.
pub fn delete(root: &Path, paths: &[String], cache_dir: &Path) -> Vec<Deleted> {
    let root = std::fs::canonicalize(root).ok();
    paths
        .iter()
        .map(|p| {
            let result = (|| -> Result<(), String> {
                let root = root.as_ref().ok_or("the download folder is missing")?;
                let real = std::fs::canonicalize(p).map_err(|e| e.to_string())?;
                if !real.starts_with(root) || real == *root {
                    return Err("outside the download folder".into());
                }
                let md = std::fs::symlink_metadata(&real).map_err(|e| e.to_string())?;
                let ext = real.extension().and_then(|e| e.to_str()).unwrap_or("");
                if !md.is_file() || kind_of(ext).is_none() {
                    return Err("not a media file".into());
                }
                let key = cache_key(&real, &md);
                std::fs::remove_file(&real).map_err(|e| e.to_string())?;
                let _ = std::fs::remove_file(cache_dir.join(format!("{key}.json")));
                let _ = std::fs::remove_file(cache_dir.join(format!("{key}.jpg")));
                Ok(())
            })();
            Deleted { path: p.clone(), ok: result.is_ok(), error: result.err() }
        })
        .collect()
}

/// Duration, codecs and a thumbnail for a media file, cached by path, size
/// and modification time under `cache_dir`.
pub fn meta(path: &Path, ffmpeg: Option<&Path>, cache_dir: &Path) -> Result<MediaMeta, String> {
    let md = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !md.is_file() {
        return Err("not a file".into());
    }
    let key = cache_key(path, &md);
    let json_path = cache_dir.join(format!("{key}.json"));
    if let Some(m) = std::fs::read_to_string(&json_path).ok().and_then(|t| serde_json::from_str::<MediaMeta>(&t).ok()) {
        return Ok(m);
    }
    std::fs::create_dir_all(cache_dir).map_err(|e| e.to_string())?;
    let ffmpeg = ffmpeg.ok_or("ffmpeg is not installed")?;
    let ffprobe = ffmpeg.with_file_name(if cfg!(windows) { "ffprobe.exe" } else { "ffprobe" });

    let mut m = MediaMeta::default();
    let mut probed = false;
    if ffprobe.exists() {
        let mut cmd = std::process::Command::new(&ffprobe);
        cmd.args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams"]).arg(path);
        no_window(&mut cmd);
        if let Some(out) = cmd.output().ok().filter(|o| o.status.success()) {
            probed = true;
            let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
            m.duration = v["format"]["duration"].as_str().and_then(|d| d.parse().ok());
            for s in v["streams"].as_array().into_iter().flatten() {
                let codec = s["codec_name"].as_str().map(str::to_string);
                match s["codec_type"].as_str() {
                    // Embedded cover art is a "video" stream too; skip it.
                    Some("video") if s["disposition"]["attached_pic"].as_i64() != Some(1) && m.vcodec.is_none() => {
                        m.vcodec = codec;
                        m.width = s["width"].as_u64().map(|x| x as u32);
                        m.height = s["height"].as_u64().map(|x| x as u32);
                    }
                    Some("audio") if m.acodec.is_none() => m.acodec = codec,
                    _ => {}
                }
            }
        }
    }

    // Thumbnail: a frame a little way in, or the embedded cover for audio.
    let thumb = cache_dir.join(format!("{key}.jpg"));
    let at = m.duration.map(|d| (d * 0.1).min(5.0)).unwrap_or(1.0);
    let mut cmd = std::process::Command::new(ffmpeg);
    cmd.args(["-v", "error", "-y"]);
    if m.vcodec.is_some() {
        cmd.args(["-ss", &format!("{at:.2}")]);
    }
    cmd.arg("-i")
        .arg(path)
        .args(["-map", "0:v:0", "-frames:v", "1", "-vf", "scale=320:-2", "-q:v", "4"])
        .arg(&thumb);
    no_window(&mut cmd);
    if cmd.output().map(|o| o.status.success()).unwrap_or(false) && thumb.exists() {
        m.thumb = Some(thumb.to_string_lossy().into_owned());
    }
    // A failed probe (file still locked, say) is not cached, so it is tried again later.
    if probed {
        let _ = std::fs::write(&json_path, serde_json::to_string(&m).unwrap_or_default());
    }
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::{delete, is_stream_part, kind_of, list};
    use crate::tests::TempDir;

    #[test]
    fn media_extensions_are_case_insensitive() {
        for (extensions, kind) in [
            (&["mp4", "mkv", "webm", "mov", "m4v", "avi", "flv", "ts"][..], "video"),
            (&["mp3", "m4a", "aac", "opus", "ogg", "flac", "wav", "weba"][..], "audio"),
            (&["jpg", "jpeg", "png", "webp", "gif"][..], "image"),
        ] {
            for ext in extensions {
                assert_eq!(kind_of(ext), Some(kind));
                assert_eq!(kind_of(&ext.to_ascii_uppercase()), Some(kind));
            }
        }
        for ext in ["", "txt", "exe", "part", ".mp4"] {
            assert_eq!(kind_of(ext), None);
        }
    }

    #[test]
    fn library_filters_name_folder_kind_and_skips_work_files() {
        let temp = TempDir::new();
        for name in ["Travel/Beach.MP4", "Travel/Theme.mp3", "Other/Beach.jpg", ".dlh-work-one/hidden.mp4", "Travel/.dlh-work-two/hidden.mp3", "Travel/a.temp.mp4", "Travel/a.f299.mp4", "Travel/a.mp4.part", "notes.txt"] {
            let p = temp.0.join(name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"test").unwrap();
        }
        let root = temp.0.to_str().unwrap();
        let names = |query, kind| {
            let mut names: Vec<_> = list(root, query, kind, 100).into_iter().map(|f| f.name).collect();
            names.sort();
            names
        };
        assert_eq!(names(None, None), ["Beach.MP4", "Beach.jpg", "Theme.mp3"]);
        assert_eq!(names(Some("bEaCh"), Some("all")), ["Beach.MP4", "Beach.jpg"]);
        assert_eq!(names(Some("tRaVeL"), None), ["Beach.MP4", "Theme.mp3"]);
        assert_eq!(names(Some("travel"), Some("audio")), ["Theme.mp3"]);
        assert_eq!(names(None, Some("video")), ["Beach.MP4"]);
        assert_eq!(names(None, Some("image")), ["Beach.jpg"]);
        assert!(names(Some("missing"), None).is_empty());
        assert!(names(Some("travel"), Some("image")).is_empty());
        assert_eq!(names(Some(""), None).len(), 3);
        assert_eq!(list(root, None, None, 1).len(), 1);
        assert!(list(root, None, None, 0).is_empty());
    }


    #[test]
    fn delete_only_inside_root() {
        let temp = TempDir::new();
        let base = &temp.0;
        let root = base.join("dl");
        let cache = base.join("thumbs");
        std::fs::create_dir_all(root.join("TikTok")).unwrap();
        std::fs::create_dir_all(&cache).unwrap();
        let inside = root.join("TikTok").join("a.mp4");
        let outside = base.join("b.mp4");
        let text = root.join("notes.txt");
        let media_dir = root.join("album.mp4");
        std::fs::create_dir(&media_dir).unwrap();
        for f in [&inside, &outside, &text] {
            std::fs::write(f, b"x").unwrap();
        }
        let s = |p: &std::path::Path| p.to_string_lossy().into_owned();
        let r = delete(&root, &[s(&inside), s(&outside), s(&text), s(&root.join("TikTok")), s(&root.join("gone.mp4")), s(&media_dir), s(&root)], &cache);
        assert_eq!(r.iter().map(|d| d.ok).collect::<Vec<_>>(), [true, false, false, false, false, false, false]);
        assert!(media_dir.is_dir());
        assert!(!inside.exists());
        assert!(outside.exists() && text.exists() && root.join("TikTok").is_dir());
    }

    #[test]
    fn parts() {
        assert!(is_stream_part("Big Buck Bunny [aqz] 1080p.f299.mp4"));
        assert!(is_stream_part("x.f140.m4a"));
        assert!(!is_stream_part("Me at the zoo [jNQXAC9IVRw].mp3"));
        assert!(!is_stream_part("song.flac"));
    }
}
