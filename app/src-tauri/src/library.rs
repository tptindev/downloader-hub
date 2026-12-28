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
            if depth < 4 {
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

#[cfg(test)]
mod tests {
    use super::is_stream_part;
    #[test]
    fn parts() {
        assert!(is_stream_part("Big Buck Bunny [aqz] 1080p.f299.mp4"));
        assert!(is_stream_part("x.f140.m4a"));
        assert!(!is_stream_part("Me at the zoo [jNQXAC9IVRw].mp3"));
        assert!(!is_stream_part("song.flac"));
    }
}
