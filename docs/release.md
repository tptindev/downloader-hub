# Phát hành Downloader Hub

Bộ cài Windows (NSIS, MSI) và zip extension do GitHub Actions dựng (`.github/workflows/release.yml`) khi push tag `v*`,
đưa vào một **draft release**. Máy mình chỉ kiểm tra, dựng thử và push.

## 1. Tăng version (một lệnh)

```powershell
python tools/bump_version.py minor --tag
```

Sửa cùng lúc `app/src-tauri/tauri.conf.json`, `app/src-tauri/Cargo.toml` (+ `Cargo.lock`), `app/package.json`
(+ `package-lock.json`), `extension/manifest.json`; commit "Version x.y.z", gắn tag `vx.y.z` (chưa push).
Chạy không tham số để in version hiện tại và kiểm 4 tệp khớp nhau.
Bản phát hành đầu tiên giữ số đang có: `python tools/bump_version.py 0.1.0 --tag` chỉ gắn tag, không commit.

## 2. Release note

`docs/release-notes/v<version>.md`, CI dán vào nội dung release:

```markdown
## Có gì mới

- Tải được bài đăng nhiều ảnh trên TikTok

## What's new

- Download TikTok photo posts
```

Chỉ nói thay đổi người dùng thấy được. Chưa có tệp thì `tools/release.py` tạo bản nháp (kèm danh sách commit trong
chú thích) và dừng; xem commit bằng `python tools/release.py --notes`.

## 3. Phát hành

```powershell
python tools/release.py
```

1. Kiểm tra: 4 tệp version khớp; cây git sạch, ở `main`; có tag `v<version>`, sau tag chỉ đổi `tools/`, `docs/`,
   `CLAUDE.md`, `AGENTS.md`, `.claude/`, `.github/`, `README.md`; release note đã viết xong; có remote `origin`.
2. Dựng thử: `cargo test`, `npm run build`.
3. Push `main` và tag → CI kiểm lại version khớp tag, dựng, tạo draft release.

Tuỳ chọn: `--check` chỉ kiểm tra; `--skip-build` bỏ dựng thử; `--notes` in commit kể từ bản chính thức trước.

Sau đó: `gh run watch`, xem draft bằng `gh release view v<version>`, công khai bằng
`gh release edit v<version> --draft=false` (chỉ khi người dùng bảo).

CI lỗi: sửa rồi phát hành bằng version mới. Không gắn lại tag cũ, không force-push.

## Bản thử

`python tools/bump_version.py 0.3.0-beta --tag`, release note `v0.3.0-beta.md`. Manifest extension và bản MSI
(`bundle.windows.wix.version`) chỉ nhận số nên ghi
`0.3.0`. Lên chính thức: `python tools/bump_version.py patch --tag` → `0.3.0`.
