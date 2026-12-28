# Downloader Hub

Download videos and audio from **TikTok (no watermark)**, **YouTube** and 1000+ other sites, in any quality from 360p to 4K or audio only (MP3/M4A).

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
