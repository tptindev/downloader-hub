# Downloader Hub: từ 0.3.0-beta lên 1.0 bán được

Soát ngày 2026-12-29 trên `main` (f0a1378). Code hiện tại gọn và sạch (~5.000 dòng), bảo mật cầu nối làm tốt.
Cái thiếu để bán không nằm ở tính năng mà ở **phân phối, cập nhật, thu tiền và độ bền**.

## A. Chặn bán (phải xong trước khi lấy tiền)

| # | Vấn đề hiện tại | Hậu quả với người mua | Hướng làm |
|---|---|---|---|
| A1 | Chưa có cách thu tiền / license | Không bán được | Free + Pro (key kích hoạt, kiểm offline có hạn). Cần chốt mô hình và cổng thanh toán (xem C) |
| A2 | Repo **private** → trang Releases không ai ngoài bạn tải được | Người mua không tải được bộ cài | Kênh phát hành công khai: repo public chỉ chứa release, hoặc Cloudflare R2 + trang tải |
| A3 | App **không tự cập nhật** | Ai cài bản cũ thì kẹt mãi, lỗi không sửa tới tay | `tauri-plugin-updater` (bản cập nhật có chữ ký), kiểm khi mở app |
| A4 | Bộ cài **không ký số** → SmartScreen "Windows protected your PC" | Mất phần lớn người mua ở bước cài | Azure Trusted Signing (~10 USD/tháng) hoặc chứng chỉ OV/EV. Cần bạn đăng ký |
| A5 | Extension phải bật Developer mode + Load unpacked | Không phải sản phẩm bán được; Chrome còn cảnh báo mỗi lần mở | Bản store không YouTube (Chrome/Edge Store) + YouTube xử lý trong app (dán link / theo dõi clipboard). Cần chốt |
| A6 | Công cụ tải từ `latest`, không kiểm SHA-256; ffmpeg là bản `master` | Một bản yt-dlp/ffmpeg lỗi là app hỏng đồng loạt trên mọi máy | Ghim phiên bản + checksum, có mirror dự phòng, rollback yt-dlp khi bản mới lỗi |
| A7 | README ghi giấy phép MIT | Mâu thuẫn với bán bản quyền | EULA thương mại, Privacy Policy, giấy phép bên thứ ba (yt-dlp, ffmpeg GPL, Deno) |

## B. Ổn định và tốc độ (cái "x100" thật sự)

| # | Hiện tại | Làm gì | Lợi ích |
|---|---|---|---|
| B1 | Mọi lượt tải chạy cùng lúc, không giới hạn | Hàng đợi, số lượt song song (mặc định 3), ưu tiên, tạm dừng / tiếp tục | Dán 50 link không treo máy, không bị site chặn |
| B2 | Tắt app là mất việc đang tải; Lịch sử nằm trong localStorage | Lưu hàng đợi + lịch sử phía Rust, mở lại thì tải tiếp (yt-dlp có `--continue`) | Không mất việc khi tắt máy / app lỗi |
| B3 | Lỗi mạng giữa chừng → báo lỗi luôn | Tự thử lại có giãn cách; lỗi extractor → tự cập nhật yt-dlp rồi thử lại 1 lần | Phần lớn lỗi "hôm nay không tải được" tự khỏi |
| B4 | yt-dlp bản onefile tự giải nén mỗi lần chạy (~1-2 s trước khi làm gì) | Dùng bản `yt-dlp_win.zip` (onedir) | Lấy thông tin link nhanh hơn rõ rệt |
| B5 | Lấy thông tin link mỗi lần một lần | Cache kết quả probe vài phút, probe trước ngay khi dán | Bấm Tải là chạy ngay |
| B6 | `--concurrent-fragments 4` cố định | Tự chỉnh theo site; tuỳ chọn aria2c; giới hạn tốc độ | Nhanh hơn trên HLS/DASH, không nghẽn mạng nhà |
| B7 | Ghi settings.json thẳng | Ghi tạm rồi đổi tên (atomic) | Không mất cài đặt khi mất điện |
| B8 | Không có log | Log xoay vòng + nút "Xuất chẩn đoán" | Hỗ trợ khách hàng được |
| B9 | Thông báo lỗi là dòng ERROR thô của yt-dlp | Bảng lỗi thường gặp → câu dễ hiểu vi/en + cách xử lý | Giảm hỏi đáp |
| B10 | Test chỉ có vài unit test | Test hồi quy cho format_args, parse tiến độ, settle, cầu nối; CI chạy test + clippy mỗi push | Không vỡ khi sửa |

## C. Tính năng bán được (đề xuất bản Pro)

- Tải hàng loạt: dán nhiều link, cả kênh / playlist có ô chọn từng video
- Phụ đề (tải, nhúng, chọn ngôn ngữ), tải ảnh bìa
- Theo dõi clipboard: chép link là app hỏi tải
- Cắt đoạn (từ phút x tới y), đổi định dạng sau tải
- Mẫu đặt tên tệp, thư mục theo kênh / ngày
- Hẹn giờ tải, theo dõi kênh tự tải video mới
- Giao diện tối / sáng, hướng dẫn lần đầu

Free giữ: tải đơn lẻ tới 1080p, MP3. Pro: 4K, hàng loạt, playlist/kênh, phụ đề, cắt, theo dõi kênh.

## D. Rủi ro cần biết trước khi bán

- **Cổng thanh toán:** nhiều cổng quốc tế (Stripe, Paddle, Lemon Squeezy) có điều khoản hạn chế phần mềm tải nội dung
  từ nền tảng khác; phải đọc điều khoản cổng định dùng trước khi tích hợp. Bán trong nước (chuyển khoản / VietQR qua
  SePay, PayOS) ít vướng hơn.
- **Store:** Chrome Web Store từ chối extension tải YouTube; tài khoản có thể bị khoá nếu nộp sai.
- **Pháp lý:** quảng cáo "tải YouTube" khi bán có rủi ro với điều khoản YouTube; nên định vị là "lưu video của bạn /
  nội dung được phép", có điều khoản sử dụng rõ.
- **ffmpeg GPL:** app tải ffmpeg lúc chạy chứ không đóng gói, nên giữ cách này; nếu đóng gói phải tuân GPL.

## E. Chia việc Claude / Codex

- Claude: license + thanh toán, updater + kênh phát hành, extension store, UI mới (sau mockup), bảo mật, phát hành.
- Codex (song song, mỗi việc một worktree): B1-B2 phần Rust, B4, B6, B7, B8, B9, B10, A6.

## F. Thứ tự

1. Đợt 1 (không cần chốt gì): A6, B1, B2, B3, B4, B5, B7, B8, B9, B10 → bản 0.4.0-beta.
2. Đợt 2 (sau khi chốt C/D): A1, A2, A3, A5, A7 + mockup màn License, Hàng đợi, Tải hàng loạt.
3. Đợt 3: tính năng Pro, A4 (khi có chứng chỉ) → 1.0.0.
