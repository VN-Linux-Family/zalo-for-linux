# Giao diện cuộc gọi Zalo (egui)

Tiếng Việt | [English](README.md)

Thư mục này là module giao diện Rust của chương trình `zcall`, không phải một
binary riêng. Khi có cuộc gọi, engine chạy lại chính binary `zcall` với tham số
`--ui`; nhờ vậy cửa sổ có không gian địa chỉ riêng và toàn bộ RAM của nó được
trả lại khi cuộc gọi kết thúc.

## Cấu trúc khi chạy

- `eframe`/`egui` dùng `glow` (OpenGL), chỉ bật X11 và Wayland; không dùng
  wgpu/Vulkan và không dùng font mặc định. Cửa sổ dùng trang trí phía server
  (SSD); giao diện không tự vẽ thanh tiêu đề kiểu CSD.
- Font được nạp từ `assets/fonts` cạnh binary; chỉ mở Regular và Semibold.
  Toàn bộ ảnh nút lấy từ thư mục `assets/icon*` (PNG/SVG) do Zalo phát hành;
  giao diện không tự vẽ biểu tượng nút.
- Một runtime Tokio current-thread duy nhất quản lý IPC. Thông điệp điều khiển
  là JSON theo dòng qua Unix socket riêng do `src/ui/native.rs` quản lý.
- Khung hình được transport phía engine giải mã một lần thành RGBA trong
  `/dev/shm/zcall-ui-frame-*.rgba`; egui đọc file shared memory và cập nhật
  texture bằng `TextureHandle::set_partial`.
- Ảnh đại diện được tải từ URL trong state của engine, thu nhỏ còn 160 px và
  được cache. Một bản mờ 24×24 được dùng làm nền cho từng người, nên phông nền
  thay đổi theo ảnh đại diện của người gọi/người tham gia.
- Không dùng JavaScript/WebView, không mở TCP listener của plugin cũ và không
  dùng biến môi trường `ZCALL_UI_*` cho luồng giao diện này.

## Các nút tùy chỉnh từ module JS cũ

Mọi nút của giao diện JS cũ đều có nút egui tương ứng và ánh xạ lệnh:

| Nút cũ                                   | Lệnh                                                  |
| ---------------------------------------- | ----------------------------------------------------- |
| `#screen`                                | bắt đầu chia sẻ màn hình / chọn cửa sổ / dừng chia sẻ |
| `#cam`, `#camCaret`                      | bật tắt camera, menu chọn camera                      |
| `#end`                                   | kết thúc cuộc gọi                                     |
| `#mute`, `#micCaret`                     | tắt/bật micro, menu micro và loa                      |
| `#full`                                  | bật/tắt toàn màn hình                                 |
| `#invite`                                | mời thành viên                                        |
| `#layout`                                | đổi bố cục lưới/hội nghị                              |
| `#settings`                              | hộp thoại cài đặt thiết bị                            |
| `#compactBtn`                            | thu gọn/phóng to cửa sổ                               |
| `#reject`, `#accept`, `#noCam`, `#close` | từ chối / trả lời / trả lời không mở camera / đóng    |

Các nút bổ sung theo đặc tả (loa và menu loa, ẩn khung hình của tôi, cửa sổ thu
nhỏ, các mục menu, bảng chọn nguồn chia sẻ, hộp thoại thông báo) được bố trí
theo `spec/zcall-darwin-ui-spec.md`.

## Số đo trên máy phát triển

- Khởi động nguội đến khi socket được chấp nhận: khoảng 50 ms (trung vị).
- PSS của popup cuộc gọi đến: khoảng 34–36 MB trên máy dùng OpenGL phần mềm
  (gồm font atlas, ảnh nút PNG/SVG gốc, âm báo và cửa sổ 344×291).
- PSS cuộc gọi video 1:1: khoảng 36 MB.
- PSS cuộc gọi nhóm 3 người: khoảng 36 MB.
- Các số PSS này gồm phần của trình raster OpenGL phần mềm (`llvmpipe`) trên
  máy kiểm thử headless; driver GL phần cứng sẽ bỏ được phần đó.
- Tiến trình UI tự thoát sau thời hạn đóng cuộc gọi/popup, trả lại các trang
  riêng cho hệ điều hành.
