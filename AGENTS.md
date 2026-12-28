# AGENTS.md (cho Codex)

Dự án này có Claude Code làm lead. Codex làm việc được giao qua `codex exec`, theo brief của Claude.

## Đọc trước

- Luật dự án nằm trong `CLAUDE.md`: đọc và làm theo y như với Claude.
- App: Downloader Hub, Tauri v2 (Rust trong `app/src-tauri/src/`, UI HTML/JS trong `app/ui/`) và extension MV3 trong `extension/`.

## Luật riêng cho Codex

- Chỉ làm đúng phạm vi brief: chỉ sửa các tệp / vùng brief nêu. Thấy việc khác cần làm thì ghi vào báo cáo cuối.
- Không `git commit`, `git push`, không đổi nhánh, không gắn tag.
- Không sửa version ở bất kỳ tệp nào, không chạy `tools/bump_version.py`, `tools/release.py`.
- Không nới bảo mật cầu nối trong `bridge.rs` (origin, Host, địa chỉ nghe).
- Không viết code giao diện cho màn mới hay đổi bố cục lớn nếu brief không nói mockup đã chốt.
- Không thêm crate / gói npm mới khi brief không cho phép.
- Chạy được test liên quan thì chạy (`cargo test` trong `app/src-tauri`) và nêu kết quả thật (cả khi fail).

## Báo cáo cuối (tin nhắn cuối cùng)

Viết ngắn, tiếng Việt:
1. Đã sửa tệp nào, mỗi tệp một dòng nói thay đổi gì.
2. Đã chạy test / lệnh kiểm tra nào, kết quả.
3. Chỗ chưa chắc, chưa làm, hoặc việc ngoài phạm vi đáng làm tiếp.
