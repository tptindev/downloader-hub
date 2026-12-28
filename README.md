# Downloader Hub

Download videos and audio from **TikTok and Douyin (no watermark)**, **YouTube**, **Bilibili**, **Kuaishou** and 1000+ other sites, in any quality from 360p to 4K or audio only (MP3/M4A). Claude and Codex can use it too, through MCP.

| Part | Folder | What it is |
|---|---|---|
| Desktop app (Windows) | [`app/`](app) | Tauri v2 app driving [yt-dlp](https://github.com/yt-dlp/yt-dlp) + ffmpeg. Tray icon, starts with Windows (can be turned off), Vietnamese/English UI. |
| Browser extension (Chrome & Edge) | [`extension/`](extension) | Manifest V3. A floating **Download** button on video pages, a right-click menu and a popup that send the link to the app. |

Planned next: Android app, then a web version (which also covers iPhone through a Shortcut).

## Install

1. Download `Downloader Hub_x.y.z_x64-setup.exe` from [Releases](../../releases) and run it.
   On first launch the app downloads yt-dlp, ffmpeg and Deno (about 150 MB) into `%LOCALAPPDATA%\top.lotinus.downloaderhub\bin`.
   Windows may show a SmartScreen warning because the installer isn't code-signed yet: click **More info → Run anyway**.
2. Extension: download `downloader-hub-extension.zip`, unzip it, open `chrome://extensions` or `edge://extensions`, turn on **Developer mode**, click **Load unpacked** and pick the folder.

## How it works

```
Browser extension ──POST 127.0.0.1:47219──▶ Desktop app ──▶ yt-dlp (+ Deno for YouTube) ──▶ ffmpeg merge/convert ──▶ Downloads\Downloader Hub\<Site>\
        │  app not running?
        └──── downloaderhub://add?url=… ──▶ Windows starts the app
```

- **Quality:** `-S res:<N>,vcodec:h264,ext:mp4:m4a` picks the best stream at or below the chosen resolution, preferring H.264/MP4 when it exists at that resolution. "Prefer compatible format" in Settings puts H.264 first even if that means a lower resolution.
- **TikTok without watermark:** formats TikTok marks as watermarked are skipped (`[format_note!*=?watermarked]`).
- **Bridge security:** the local server listens on 127.0.0.1 only, checks the `Host` header (blocks DNS rebinding) and accepts browser requests only from `chrome-extension://` origins, so web pages can't trigger downloads. It can be switched off in Settings.
- **Staying working:** yt-dlp updates itself once a day (Settings → Download engine).
- **Chinese sites:** a yt-dlp plugin pack ships inside the app ([`app/src-tauri/plugins/`](app/src-tauri/plugins), written to `%LOCALAPPDATA%\top.lotinus.downloaderhub\plugins` and passed with `--plugin-dirs`): Douyin through its public share page (no watermark, up to 1080p, no login), Kuaishou (missing from yt-dlp), and a Bilibili fallback to the player API when bilibili.com answers 412. Sites that only serve video to a browser that visited them (Douyin web, Xiaohongshu, Ixigua, Bilibili HD with a login) get that site's cookies from the extension: it reads cookies only for those sites (list in `extension/background.js`), sends them to the app on 127.0.0.1, and the app keeps them in `%LOCALAPPDATA%\top.lotinus.downloaderhub\cookies\<site>.txt` for `--cookies`. Settings shows and deletes them. **TikTok shop videos** (with a cart) carry no video link in TikTok's web data, so yt-dlp finds only the audio. On a TikTok tab the extension remembers the MP4 links the page's player loaded (`mime_type=video_mp4`, TikTok hosts only) and sends them with the tiktok.com visitor cookies they check (`tt_chain_token`, `ttwid`, `msToken`; never login cookies) in `/download`'s `media`. The app keeps them per video id for an hour in `%LOCALAPPDATA%\top.lotinus.downloaderhub\hints\tiktok.json` (deleted with the cookies in Settings) and passes the file to yt-dlp in `DLH_TIKTOK_HINTS`; the plugin's TikTok override adds the link whose length matches the video, only when TikTok gave no video format. Without it the app says the video is a shop video instead of passing off the audio as the video.

## Use from Claude and Codex (MCP)

`downloader-hub.exe --mcp` runs an MCP server on stdio. It talks to the running app through the bridge (starting it minimized if needed), so downloads appear in the app like any other. Settings → *Use from Claude and Codex* shows ready-to-paste setup with the real path:

```powershell
claude mcp add downloader-hub --scope user -- "C:\Users\<you>\AppData\Local\Downloader Hub\downloader-hub.exe" --mcp
```

```toml
# ~/.codex/config.toml
[mcp_servers.downloader-hub]
command = "C:\\Users\\<you>\\AppData\\Local\\Downloader Hub\\downloader-hub.exe"
args = ["--mcp"]
```

Tools: `get_media_info`, `download_media` (waits and returns the file path), `get_download_status`, `cancel_download`, `list_downloaded_files`, `open_file`, `list_supported_sites`.

## Bridge API (127.0.0.1:47219)

Every endpoint keeps the same three rules: 127.0.0.1 only, `Host` must be `127.0.0.1:47219` or `localhost:47219`, and a request with an `Origin` is accepted only from an extension origin. Requests without `Origin` come from local programs (the MCP server, curl). All changes are `POST`. "Allow browser extension" off rejects `POST`s that carry an `Origin`.

| Method | Path | Body / query | Answer |
|---|---|---|---|
| GET | `/ping` | | `{ok, app, version, enabled, api}` |
| POST | `/download` | `{url, quality, title?, playlist?, cookies?, source?, media?}`; `quality: "ask"` opens the app to choose. `media: {urls, cookies}` (TikTok only): MP4 links the tab's player loaded and the tiktok.com cookies they need, see below | `{ok, job_id}` or `{ok, asked: true}` |
| POST | `/cookies` | `{cookies: [chrome.cookies.Cookie]}` | `{ok, sites}` |
| POST | `/probe` | `{url}` | `{ok, info}` (title, qualities, sizes) |
| GET | `/jobs`, `/jobs/<id>` | | `{ok, jobs}` / `{ok, job}` |
| POST | `/cancel` | `{id}` | `{ok, cancelled}` |
| GET | `/library` | `?q=&kind=video\|audio\|image&limit=` | `{ok, dir, files}` |
| POST | `/open` | `{path, reveal?}`, only files inside the download folder | `{ok}` |

## Develop

Requirements: Rust (MSVC toolchain), Node 20+, WebView2 (built into Windows 11).

```powershell
cd app
npm install
npm run dev      # run with hot rebuild
npm run build    # installers in app/src-tauri/target/release/bundle/
```

Load `extension/` unpacked in Chrome/Edge to test the extension against the running app.

Debug builds don't touch the Windows startup entry (so `tauri dev` doesn't register a dev binary). Set `DLH_TEST_AUTOSTART=1` to test it in debug.

## Release

`python tools/bump_version.py minor --tag`, write `docs/release-notes/v<version>.md`, then `python tools/release.py`: it checks, test-builds, and pushes the tag. GitHub Actions builds the NSIS and MSI installers plus the extension zip into a draft release with those notes. Details: [`docs/release.md`](docs/release.md).

## Notes

- The Chrome Web Store doesn't allow extensions that download from YouTube, so the extension is distributed as a zip (Load unpacked). Edge Add-ons may accept a TikTok-only build.
- Only download content you own or have permission to save, and respect each site's terms.

## License

MIT
