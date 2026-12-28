# Downloader Hub (Tauri v2 + extension Chrome/Edge)

App Windows tải video/âm thanh (yt-dlp + ffmpeg + Deno) và extension MV3 gửi link sang app.
Cấu trúc và cách chạy: `README.md`. Identifier `top.lotinus.downloaderhub` không đổi (đổi là thành app khác:
mất cài đặt, mất deep link `downloaderhub://`).

- `app/src-tauri/src/`: Rust (`lib.rs` lệnh Tauri + tray, `downloader.rs` chạy yt-dlp, `bridge.rs` máy chủ
  127.0.0.1:47219, `tools.rs` tải công cụ, `settings.rs`).
- `app/ui/`: giao diện HTML/JS thuần (không bundler), chữ hai thứ tiếng trong `i18n.js`: thêm chữ thì thêm cả `vi` và `en`.
- `extension/`: MV3, không build step.

## Bảo mật cầu nối: không nới

`bridge.rs` chỉ nghe 127.0.0.1, kiểm `Host`, chỉ nhận origin `chrome-extension://`. Không thêm origin `http(s)://`,
không nghe `0.0.0.0`, không bỏ kiểm `Host`. Thêm endpoint mới thì giữ đủ ba lớp đó và ghi vào README.

## Version: chỉ tăng lúc phát hành

Version nằm ở 4 tệp (`tauri.conf.json`, `Cargo.toml`, `app/package.json`, `extension/manifest.json`) và phải khớp nhau.
Không sửa tay, chỉ dùng `tools/bump_version.py` (chạy không tham số để in version và kiểm khớp).

Trong lúc phát triển KHÔNG tăng version, không gắn tag: commit bình thường, version giữ số của bản phát hành gần nhất.
Khi báo cáo xong việc, không cần nói về version (trừ lượt phát hành). Tag `v<version>` luôn trỏ đúng commit đã phát hành.

## Phát hành: dùng pipeline, không hỏi lại từng bước

Khi người dùng nói "đóng gói / release / phát hành", làm trọn:

0. Quyết định version. Xem `python tools/release.py --notes` (commit kể từ bản trước):
   - Không có thay đổi tới tay người dùng (chỉ tools, docs, CLAUDE.md, CI): không phát hành, nói lý do.
   - Có thì chọn mức theo thay đổi lớn nhất: `patch` sửa lỗi / chỉnh nhỏ, `minor` thêm tính năng,
     `major` thay đổi lớn không tương thích (cài đặt cũ, giao thức cầu nối với extension cũ).
   - Cây git sạch rồi `python tools/bump_version.py <patch|minor|major> --tag`: sửa 4 tệp + lock, commit
     "Version x.y.z", gắn tag `vx.y.z`.
1. Chưa có `docs/release-notes/v<version>.md` thì soạn và commit trước: mục `## Có gì mới` (tiếng Việt) và
   `## What's new` (tiếng Anh), mỗi ý một dòng `- `, chỉ thay đổi người dùng thấy được (không nói build, thư viện,
   tools). CI dán tệp này làm nội dung release.
2. `python tools/release.py`: kiểm tra, `cargo test`, `npm run build`, rồi push `main` và tag. Chạy nền, đọc tới "== Xong".
3. `gh run watch` tới khi CI xong; lỗi thì đọc log (`gh run view --log-failed`), sửa, phát hành lại bằng version mới
   (không gắn lại tag cũ, không force-push).
4. Báo cáo: link draft release (`gh release view v<version> --web` chỉ để lấy link), danh sách tệp đính kèm,
   nội dung release note. Draft chỉ thành công khai khi người dùng bảo "publish" (`gh release edit v<version> --draft=false`).
5. Extension: Chrome Web Store không nhận bản tải YouTube nên chỉ phát hành zip trong release. Không tự nộp lên store nào.
6. Trello: đổi nhãn version (xem "Nhãn version" ở mục Trello); bản chính thức thì tạo / cập nhật thẻ "Release <version>"
   ở "Chờ release", sang "Đã release" khi đã công khai.

Bản thử: `python tools/bump_version.py 0.3.0-beta --tag` (manifest extension chỉ ghi `0.3.0`), release note
`v0.3.0-beta.md`. Lên chính thức: `python tools/bump_version.py patch --tag` (bỏ hậu tố `-beta`).
Chi tiết: `docs/release.md`.

## Task: quản lý trên Trello

Board [Downloader Hub](https://trello.com/b/KG596DJ0) (workspace Lotinus Studio): 📌 Tham khảo → Backlog → Tuần này →
Hôm nay → Đang làm → Review (Bản thử) → Xong → Chờ release → Đã release. Quy trình đầy đủ ở thẻ
[#1](https://trello.com/c/pw6oWQyS); đổi quy trình thì sửa cả thẻ đó và mục này. Hiện Tín vừa làm vừa kiểm tra.

- **"Log / thêm task":** chỉ tạo thẻ, chưa code. Tìm thẻ trùng trước. Thẻ có mô tả, acceptance criteria, điểm cần chốt,
  ghi chú code, điểm `[n]` ở cuối tên. Vào "Hôm nay" / "Tuần này" nếu người dùng nói hôm nay / tuần này, còn lại vào Backlog.
- **ID thẻ:** tên thẻ bắt đầu bằng `#<số>`, là số Trello tự cấp trong link thẻ (`trello.com/c/<mã>/47-...` → `#47`),
  không tự nghĩ số. Tạo thẻ xong thì đọc `url` lấy số rồi sửa tên. Người dùng nói "#47" / "thẻ 47" là thẻ đó;
  nhắc tới thẻ trong báo cáo, commit thì kèm ID.
- **Nhãn:** một nhãn loại (Thêm / Sửa / Update / Xóa) và một mức ưu tiên (Phải làm / Ưu tiên cao / Ưu tiên thấp / Tùy).
  `Gấp` chỉ khi bản đang phát hành hỏng. Claude đề xuất mức ưu tiên, người dùng quyết.
- **Cột "Hôm nay":** chỉ kéo thẻ vào hay ra khi người dùng bảo; bắt đầu làm thì kéo tiếp sang "Đang làm".
- **"Làm thẻ X":** đọc thẻ và bình luận, xem "Đang làm" có thẻ nào đụng cùng tệp không, rồi kéo sang "Đang làm" trước
  khi sửa code. Còn điểm cần chốt thì hỏi trước. Màn mới vẫn theo mục "UI mới: chốt mockup".
- **Được giao việc chưa có thẻ:** tự tạo thẻ rồi làm. Việc nhỏ vài lệnh thì không cần thẻ.
- **Làm xong:** `tester` đạt thì commit riêng các tệp của thẻ, tiêu đề commit bắt đầu bằng `#<số>`, kèm link thẻ trong
  thân commit, không push, không cần hỏi lại. Bình luận vào thẻ: mã commit, đã thử gì, chưa thử gì, cách thử (bản dev:
  `npm run dev`, hay bộ cài của bản nào); gắn nhãn version, rồi kéo sang "Review (Bản thử)".
- **Nhãn version:** mỗi thẻ ở Review có đúng một nhãn.
  - Kéo sang Review thì gắn nhãn hồng `Chờ bản sau v<version hiện tại>` (trước bản đầu tiên: `Chưa phát hành`). Commit của
    thẻ đã nằm trong tag thì gắn nhãn `v<version>` (kiểm bằng `git tag --contains <commit>`, không đoán theo ngày).
  - Phát hành xong: thẻ mang nhãn hồng có commit nằm trong tag mới thì đổi tên nhãn hồng đó thành `v<version mới>`, màu
    `green_dark`; tạo nhãn hồng mới `Chờ bản sau v<version mới>`, thẻ chưa nằm trong tag chuyển sang nhãn này.
  - Thẻ thử có lỗi, sửa bằng commit sau tag: đổi lại sang nhãn hồng. Thẻ sang "Xong" thì giữ nguyên nhãn.
- **Cột "Xong" do người kiểm tra kéo:** Claude không tự kéo, trừ khi được bảo.
- **Hai cột release:** mỗi bản công khai một thẻ "Release <version>" theo mẫu ở #1; thẻ việc ở lại "Xong".
  "Chờ release": đang chuẩn bị, CI đang dựng hoặc còn draft. "Đã release": chỉ kéo khi release đã công khai và tải được
  bộ cài từ trang Releases; ghi ngày ra. Bản `-beta` không tính là đã release.
- **Lỗi ngoài phạm vi thẻ:** đề xuất thẻ Backlog trong báo cáo, không sửa lẫn vào thẻ đang làm.

## UI mới: chốt mockup trước khi làm

Màn mới hay đổi bố cục đáng kể (cửa sổ app, popup extension, nút nổi trên trang video): dừng lại, đưa prompt
ChatGPT tạo mockup (`mockup_<màn>.png`, theo dạng prompt trong CLAUDE.md chung), kèm câu hỏi về hành vi chưa rõ.
Chỉ viết code giao diện sau khi người dùng gửi mockup và nói đã chốt. Sửa lỗi nhỏ, chỉnh chữ, khoảng cách: không cần.

- Phong cách hiện có ở `app/ui/style.css` và `extension/popup.css`: dùng lại biến màu / lớp có sẵn, không tự đặt màu mới trong từng màn.
- Cần icon / ảnh chưa có: code có phương án dự phòng khi thiếu ảnh, rồi đưa prompt ChatGPT trong báo cáo
  (mỗi tệp một khối code, tiêu đề là đường dẫn tệp gốc và cỡ cuối). Icon app dựng từ `assets/icon.svg` bằng `npx tauri icon`.

## Thử nghiệm: giao agent `tester` trước

Làm xong tính năng hay sửa lỗi thì giao agent `tester` (`.claude/agents/tester.md`): `cargo test`, `cargo clippy`,
chạy app bản debug, gọi cầu nối bằng curl, tải thử link thật, nạp extension trong trình duyệt của phiên. Lỗi tester
tìm ra thì sửa rồi cho thử lại. Chỉ nhờ người dùng những gì cần người thật (đăng nhập trang, cảm giác dùng, thẩm mỹ,
cảnh báo SmartScreen), và nói rõ đã thử những gì.

## Dọn sau khi thử: tự làm, không hỏi

Thử đạt rồi thì xoá những gì chính lượt đó tạo, trước báo cáo cuối:
- Tệp tải thử trong `%USERPROFILE%\Downloads\Downloader Hub\` do lượt này tải (ghi lại tên lúc tải), ảnh chụp,
  log, script trong scratchpad.
- Tắt tiến trình lượt này mở (`downloader-hub.exe` bản debug, `npm run dev`) theo đúng PID.
- Không bao giờ xoá: `%LOCALAPPDATA%\top.lotinus.downloaderhub\` (công cụ đã tải, cài đặt người dùng), tệp người
  dùng tự tải, `app/src-tauri/target/` (chỉ `cargo clean` khi người dùng bảo), mọi tệp git đang theo dõi. Không `git clean`.
- Báo cáo cuối có một dòng: đã dọn gì, còn giữ gì và vì sao.

## Phối hợp với Codex: Claude là lead

Như ở abc: việc đủ lớn thì tách phần rõ ràng, khoanh vùng được (test Rust, script `tools/`, sửa lỗi đã khoanh vùng,
soát diff) cho Codex làm song song. Luật cho Codex trong `AGENTS.md`.

- Mỗi việc một worktree và nhánh: `git worktree add ..\downloader-hub-codex-<việc> -b codex/<việc>`; brief (viết
  không dấu) trong scratchpad, ghi tệp được / không được sửa và thế nào là xong.
- Chạy nền: `Get-Content brief.txt -Raw | & C:\Users\tptin\scoop\apps\nvm\current\nodejs\nodejs\codex.ps1 exec -s workspace-write -C <worktree> -o report.txt - *> log.txt`
- Codex không commit; Claude đọc diff, chạy lại test, cho `tester` thử nếu chạm tới app, commit trên nhánh Codex,
  gộp vào `main`, xoá worktree và nhánh. Báo cáo nói rõ phần nào Codex làm.
- Claude giữ: thiết kế, UI theo mockup, bảo mật cầu nối, phát hành, mọi quyết định cần hỏi người dùng.
