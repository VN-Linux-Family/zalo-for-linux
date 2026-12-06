# Tổng quan tính năng ✨

[English](./features.md) | **Tiếng Việt**

Tài liệu này tổng hợp các tính năng nổi bật được bổ sung trong **Zalo for Linux** mà bản Zalo chính thức không có.

---

### 🌐 1. Chế độ Ngoại tuyến (Offline Mode)

Đọc danh bạ, danh sách nhóm và tin nhắn đã được lưu cục bộ trên máy khi mất kết nối mạng.

- **Cách hoạt động**: Mở Zalo online một lần và bật tùy chọn "Ghi nhớ đăng nhập". Khi mất mạng, Zalo tự động khởi động ở chế độ ngoại tuyến có biểu tượng chỉ báo.
- **Tự động kết nối lại**: Zalo tự động xác thực ở chế độ nền và tải lại khi mạng được khôi phục.
- **Lưu ý**: Các tệp đính kèm hoặc tin nhắn gửi trong lúc mất mạng sẽ chỉ tải được khi có mạng trở lại. Đăng xuất tài khoản sẽ xóa bộ nhớ đệm offline.

---

### 🙈 2. Khởi động Ẩn dưới Khay hệ thống (Tray)

Tự động thu nhỏ Zalo xuống khay hệ thống khi bật máy hoặc khi gọi từ dòng lệnh.

- **Cách kích hoạt**:
    - **Trong ứng dụng**: Vào **Cài đặt → Chung** và bật **"Khởi động Zalo khi bật máy"**.
    - **Dòng lệnh (CLI)**: Thêm cờ `--hidden` hoặc `--start-hidden`:
        ```bash
        /path/to/zalo --hidden
        ```
- **Cách mở cửa sổ**: Nhấp vào icon ở khay hệ thống, bấm vào thông báo đến, hoặc khởi chạy lại Zalo.
- **Cơ chế an toàn**: Nếu môi trường desktop không hỗ trợ khay hệ thống, cờ này tự động bị bỏ qua để đảm bảo cửa sổ luôn mở được.

---

### ⚙️ 3. Cài đặt Âm thanh Nâng cao

Tùy chỉnh nhạc chuông cuộc gọi đến và âm chờ cuộc gọi đi trực tiếp trong giao diện.

- **Cách truy cập**: **Cài đặt → Cài đặt nâng cao**.
- **Các âm thanh tùy biến**:
    - **Nhạc chuông (Ringtone)**: File âm thanh khi có cuộc gọi đến.
    - **Âm chờ (Ringback)**: File âm thanh phát trong lúc chờ người nhận bắt máy.
- **Thao tác**: Nhập đường dẫn hoặc **Chọn tệp** → **Nghe thử**; tự lưu. **Mặc định** để khôi phục âm thanh gốc.
- **Định dạng**: MP3, WAV, OGG, M4A, AAC, FLAC, OPUS, WEBM.

---

### 📸 4. Công cụ chụp màn hình native & thời gian chờ

Ảnh chụp màn hình do helper native `zcap` tích hợp sẵn xử lý. Điều chỉnh thời gian chờ để tránh chụp nhầm khung hình khi Zalo đang ẩn/hiện hoặc desktop còn hiệu ứng chuyển cảnh.

- **Engine native**: Việc chụp, overlay chọn vùng, chú thích, clipboard và điều phối OCR đều chạy qua [`zcap`](../../native/engines/zcap/README.vi.md) (OCR dùng `zocr-host`); không cần công cụ chụp màn hình bên ngoài.
- **Cách truy cập**: Mở **Cài đặt → Cài đặt nâng cao → Chụp màn hình**.
- **Hai chế độ**: **Chụp kèm với cửa sổ Zalo** (0 ms) và **Chụp KHÔNG kèm cửa sổ Zalo** (0 ms).
- **Thao tác**: Nhập 0–10.000 ms → tự lưu. Bấm **Mặc định** ở từng dòng để đặt lại riêng dòng đó.

---

### 🧩 5. Trình quản lý Userscripts tích hợp

Chạy các đoạn mã JavaScript mở rộng chuẩn Tampermonkey trực tiếp bên trong giao diện Zalo.

- **Cách truy cập**: **Cài đặt → Cài đặt nâng cao → Quản lý Userscripts**.
- **Tính năng hỗ trợ**:
    - Tìm kiếm, **Tạo mới** hoặc **Nhập tệp** JavaScript (`.js`, `.user.js`).
    - Mở script để sửa tên, mã nguồn, trạng thái **Kích hoạt**; script mới mặc định bật. Giới hạn: tên 160 ký tự, mã nguồn 2 MB.
    - **Lưu** để áp dụng thay đổi; **Hủy** để bỏ nội dung chưa lưu. **Xóa** → xác nhận trên hộp thoại Zalo để gỡ script.
    - Metadata: `@name`, `@description`, `@version`, `@match`, `@include`, `@exclude`, `@exclude-match`. GM API: `GM_info`, `GM_addStyle`, `GM_getValue`, `GM_setValue`, `GM_deleteValue`, `GM_listValues`, `unsafeWindow`.
- **Hiệu lực**: Script chạy theo cấu hình mới từ lần tải trang Zalo tiếp theo.
- **Lưu ý**: Script có quyền truy cập giao diện và tin nhắn. Chỉ dùng nguồn đáng tin cậy.

---

### 🌙 6. Tích hợp Giao diện ZaDark

Bổ sung Dark Mode, bảo vệ quyền riêng tư và tùy biến giao diện được phát triển bởi [ZaDark](https://github.com/quaric/zadark).

- **Dark Mode tối ưu**: Giao diện tối hoàn chỉnh, tương thích với phong cách desktop Linux hiện đại.
- **Bảo vệ riêng tư**: Chống nhìn trộm tin nhắn (làm mờ nội dung) và ẩn trạng thái "đang soạn tin" / "đã xem".
- **Cá nhân hóa**: Đổi hình nền hội thoại tùy ý, chỉnh font chữ, dịch nhanh tin nhắn và bộ 80+ emoji độc quyền.
- **Tích hợp nguyên bản**: Được tự động biên dịch và tích hợp trực tiếp vào AppImage trong chu trình build.

---

### 🗂️ 7. Giữ tin nhắn đã thu hồi

Giữ lại nội dung tin nhắn mà người khác thu hồi, để bạn xem lại sau. Tính năng này tắt sẵn.

- **Cách bật**: **Cài đặt → Cài đặt nâng cao → Tính năng nâng cao** → bật **Giữ tin nhắn đã thu hồi**. Có hiệu lực ngay, không cần khởi động lại.
- **Cách xem**: Khi có tin bị thu hồi, nút **Thu hồi** hiện phía trên ô soạn tin. Hộp danh sách có hai mục: **Cuộc trò chuyện này** và **Tất cả**. Ảnh và video hiện dạng ảnh nhỏ, bấm vào để xem ảnh lớn hoặc phát video. Nút xoá đi theo mục đang xem: **Xoá tin cuộc này** hoặc **Xoá hết**.
- **Giới hạn**:
    - Chỉ giữ được tin bị thu hồi lúc Zalo đang mở trên máy.
    - Giữ tin chữ, link, ảnh và video. Với ảnh và video, chỉ giữ đường link tới máy chủ Zalo; nếu Zalo xoá tệp trên máy chủ thì không xem lại được.
    - Lưu trên máy này, tối đa 500 tin. Tắt tính năng sẽ xoá toàn bộ tin đã giữ.

---

## Chế độ nhà phát triển

Chế độ nhà phát triển quyết định việc có thể mở Chrome DevTools cho các cửa sổ Zalo hay không. Tính năng này mặc định tắt.

- **Cách bật**: **Cài đặt → Cài đặt nâng cao → Chế độ nhà phát triển** → bật công tắc.
- **Mở DevTools**: Nhấn `Ctrl` + `Shift` + `I` trong cửa sổ Zalo, hoặc nhấp chuột phải vào biểu tượng khay hệ thống và chọn **Bật/tắt DevTools**.
- **Ghi đè bằng biến môi trường**: Đặt `ZALO_DEV_MODE=1` để bật cưỡng bức Chế độ nhà phát triển mà không thay đổi cấu hình đã lưu.
