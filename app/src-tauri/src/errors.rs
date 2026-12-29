//! Sorts yt-dlp's error output into a few codes the UI can explain in plain
//! words (vi/en, `err.<code>` in `i18n.js`) with what to do next. The raw
//! message is kept alongside for "Details".

/// Error codes, most specific first: the first match wins.
const RULES: &[(&str, &[&str])] = &[
    ("tiktok_shop", &["tiktok shop video:"]),
    ("no_tools", &["yt-dlp is not installed", "cannot start yt-dlp"]),
    ("no_ffmpeg", &["ffmpeg not found", "ffprobe and ffmpeg not found", "ffmpeg is not installed", "ffprobe not found"]),
    ("disk_full", &["no space left", "errno 28", "winerror 112", "not enough space"]),
    (
        "write_failed",
        &["permission denied", "errno 13", "winerror 5]", "unable to open for writing", "cannot create download folder", "cannot move the file", "cannot create folder"],
    ),
    ("bot", &["not a bot", "confirm you\u{2019}re not a bot"]),
    ("age", &["confirm your age", "age-restricted", "age restricted", "inappropriate for some users"]),
    ("geo", &["not available in your country", "available in your country", "geo restrict", "geo-restrict", "not available in your region", "blocked it in your country"]),
    ("private", &["private video", "this video is private", "this account is private", "video is private"]),
    (
        "login",
        &["login required", "log in to", "sign in to view", "requires authentication", "use --cookies", "--cookies-from-browser", "members-only", "join this channel", "registered users"],
    ),
    (
        "unavailable",
        &["video unavailable", "this video is unavailable", "has been removed", "this video is not available", "no longer available", "does not exist", "http error 404", "http error 410", "video has been deleted"],
    ),
    ("unsupported", &["unsupported url", "is not a valid url", "no video could be found", "no media found"]),
    ("rate_limited", &["http error 429", "too many requests", "rate-limit", "rate limit"]),
    ("forbidden", &["http error 403", "403: forbidden"]),
    (
        "network",
        &[
            "timed out",
            "timeout",
            "getaddrinfo failed",
            "temporary failure in name resolution",
            "network is unreachable",
            "connection reset",
            "connection aborted",
            "connection refused",
            "remote end closed",
            "winerror 10054",
            "winerror 10060",
            "incompleteread",
            "http error 5",
            "ssl:",
            "unable to download webpage",
        ],
    ),
    ("no_format", &["requested format is not available", "no video formats found"]),
    (
        "extractor",
        &["unable to extract", "please report this issue", "nsig extraction failed", "signature extraction failed", "unable to parse", "failed to parse json"],
    ),
    ("nothing", &["nothing was downloaded"]),
];

/// The code for an error message / yt-dlp stderr. "unknown" if none fits.
pub fn classify(text: &str) -> &'static str {
    let t = text.to_lowercase();
    RULES
        .iter()
        .find(|(_, keys)| keys.iter().any(|k| t.contains(k)))
        .map_or("unknown", |(code, _)| code)
}

/// Codes a newer yt-dlp often fixes (the site changed).
pub fn fixable_by_update(code: &str) -> bool {
    code == "extractor"
}

#[cfg(test)]
mod tests {
    use super::classify;

    #[test]
    fn codes() {
        let cases = [
            ("ERROR: [youtube] abc: Sign in to confirm you\u{2019}re not a bot. Use --cookies-from-browser", "bot"),
            ("ERROR: [youtube] abc: Sign in to confirm your age. This video may be inappropriate for some users.", "age"),
            ("ERROR: [youtube] abc: Private video. Sign in if you've been granted access to this video", "private"),
            ("ERROR: [youtube] abc: Video unavailable. This video has been removed by the uploader", "unavailable"),
            ("ERROR: [youtube] aaaaaaaaaaa: This video is unavailable", "unavailable"),
            ("ERROR: Unsupported URL: https://example.com/page", "unsupported"),
            ("ERROR: [Instagram] x: Requested content is not available, rate-limit reached or login required. Use --cookies", "login"),
            ("ERROR: The uploader has not made this video available in your country", "geo"),
            ("ERROR: unable to download video data: HTTP Error 403: Forbidden", "forbidden"),
            ("ERROR: unable to download video data: HTTP Error 429: Too Many Requests", "rate_limited"),
            ("ERROR: [Errno 28] No space left on device", "disk_full"),
            ("ERROR: unable to open for writing: [Errno 13] Permission denied: 'C:\\x.part'", "write_failed"),
            ("ERROR: Postprocessing: ffprobe and ffmpeg not found. Please install or provide the path", "no_ffmpeg"),
            ("ERROR: [tiktok] 123: Unable to extract universal data for rehydration; please report this issue on https://github.com/yt-dlp/yt-dlp/issues", "extractor"),
            ("ERROR: [generic] Unable to download webpage: <urlopen error [Errno 11001] getaddrinfo failed>", "network"),
            ("ERROR: unable to download video data: HTTP Error 503: Service Unavailable", "network"),
            ("yt-dlp is not installed yet. Open Settings → Tools and run setup.", "no_tools"),
            ("Nothing was downloaded (already downloaded or no matching format).", "nothing"),
            ("TikTok shop video: TikTok gave only the audio this time.", "tiktok_shop"),
            ("ERROR: something new and strange", "unknown"),
        ];
        for (text, code) in cases {
            assert_eq!(classify(text), code, "{text}");
        }
    }
}
