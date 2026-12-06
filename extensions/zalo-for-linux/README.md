# Zalo for Linux extension

Điều chỉnh một số trang công khai của Zalo trên Linux: đổi User-Agent phía trang sang Windows 11, thay link tải Windows bằng tài liệu cài đặt Zalo for Linux, và bổ sung Linux vào dòng giới thiệu nền tảng.

## Phạm vi

Content script chỉ chạy trên:

- `https://zalo.me/pc`
- `https://zalo.me/g/*`
- `https://zalo.me/alias/*`
- `https://zalo.me/phone/*`
- `https://zalo.me/creategroup`

Không chạy trên subdomain khác, không chặn hay chuyển hướng request.

## Hành vi

### User-Agent

Trên Linux, script đổi phần hệ điều hành trong UA sang Windows 11; tên và phiên bản browser giữ nguyên.

```text
Mozilla/5.0 (X11; Linux x86_64) ... Chrome/156.0.0.0 ...
-> Mozilla/5.0 (Windows NT 10.0; Win64; x64) ... Chrome/156.0.0.0 ...
```

Các thuộc tính liên quan cũng được đổi theo:

```js
navigator.userAgent;
navigator.platform = 'Win32';
navigator.oscpu = 'Windows NT 10.0; Win64; x64';
```

Windows 11 dùng `Windows NT 10.0` trong UA.

Thay đổi này chỉ áp dụng cho JavaScript phía trang. Content script không sửa header `User-Agent` của request; nếu server trả redirect trước khi có document thì script không chạy.

### Vì sao đổi UA trên các link Zalo

Các trang `/g`, `/alias`, `/phone`, `/creategroup` là những link Zalo for Linux hỗ trợ mở qua scheme `zalo://`. Khi trang thấy UA Windows, Zalo render nhánh dành cho desktop và sinh link mở app tương ứng; các link đó được chuyển cho Zalo for Linux qua handler `zalo://` của hệ điều hành.

| Trang web                       | Link app tương ứng             |
| ------------------------------- | ------------------------------ |
| `https://zalo.me/g/<token>`     | `zalo://zalo.me/g/<token>`     |
| `https://zalo.me/alias/<alias>` | `zalo://zalo.me/alias/<alias>` |
| `https://zalo.me/phone/<phone>` | `zalo://zalo.me/phone/<phone>` |
| `https://zalo.me/creategroup`   | `zalo://zalo.me/creategroup`   |

Extension không tự tạo hay chuyển hướng sang các link này. Nó chỉ đổi UA để Zalo tự sinh link; việc mở app do handler `zalo://` đã đăng ký trên hệ thống quyết định.

### Nút tải trên zalo.me/pc

Trang tự hiển thị nút Windows theo UA. Extension đổi `href` của nút đó:

```js
#windows.href = 'https://github.com/VN-Linux-Family/zalo-for-linux/blob/main/docs/user/README.vi.md#-b%E1%BA%AFt-%C4%91%E1%BA%A7u-nhanh'
```

`MutationObserver` giữ link nếu trang cập nhật lại `href`.

### Dòng giới thiệu nền tảng

Chỉ trên `zalo.me/pc`:

```text
Windows, Mac OS, Web
-> Windows, Linux (Unofficial), Mac OS, Web
```

Không chèn phần tử mới, không đổi layout, màu sắc hay kích thước.

## Cài đặt

Chrome / Edge / Brave:

1. Mở `chrome://extensions` (hoặc `edge://extensions`).
2. Bật **Developer mode**.
3. Chọn **Load unpacked** và trỏ tới thư mục `extensions/zalo-for-linux`.
4. Mở `https://zalo.me/pc`.

Firefox:

1. Mở `about:debugging#/runtime/this-firefox`.
2. Chọn **Load Temporary Add-on** và trỏ tới `manifest.json`.
3. Để cài lâu dài, ký qua AMO hoặc dùng `web-ext sign`.

## Quyền và dữ liệu

- Không yêu cầu quyền extension.
- Không có background script.
- Không đọc, lưu hay gửi dữ liệu trang.
- Chỉ thao tác DOM và các thuộc tính `navigator` trên các trang trong phạm vi.

## Ẩn danh

Quyền chạy trong cửa sổ ẩn danh do người dùng bật:

- Chrome/Edge: `chrome://extensions` → Details → **Allow in Incognito**.
- Firefox: `about:addons` → Details → **Run in Private Windows** → Allow.

Manifest khai báo `"incognito": "spanning"`; khai báo này không tự cấp quyền.

## Giới hạn

- Chỉ áp dụng cho các đường dẫn trong phạm vi.
- Việc thay heading phụ thuộc vào câu chữ hiện tại của trang; nếu Zalo đổi nội dung, heading giữ nguyên.
- Chưa kiểm thử runtime trên Firefox.
