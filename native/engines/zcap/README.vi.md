# zcap

[English](./README.md) | **Tiếng Việt**

Công cụ chụp màn hình native cho Linux của Zalo. `zcap` là một binary Rust duy nhất dùng GPUI. Công cụ này hiện thực giao thức yêu cầu chụp màn hình của Zalo, chụp màn hình, vẽ lớp phủ chọn vùng, chỉnh sửa và chú thích ảnh, rồi ghi kết quả vào clipboard hoặc ra file.

Không có bước nào được giao cho chương trình bên ngoài: không dùng tiện ích chụp màn hình, không dùng `xclip`/`wl-copy`, không dùng đường chụp qua XWayland và không cần runtime Qt.

## Tổng quan

| Hạng mục                              | Giá trị                                                   |
| ------------------------------------- | --------------------------------------------------------- |
| Binary                                | `zcap`                                                    |
| Ngôn ngữ / UI                         | Rust, GPUI (`gpui-ce`)                                    |
| Điểm vào từ Zalo                      | `zcap zalo2017 <log-dir>`                                 |
| IPC                                   | JSON theo dòng trên stdin, JSON có khung trên stdout      |
| Chụp trên X11                         | XRandR qua `x11rb`                                        |
| Chụp trên Wayland                     | `wl_output` + `org.freedesktop.portal.Screenshot`         |
| Clipboard                             | `arboard` (data-control trên Wayland, selection trên X11) |
| Clipboard / chuyển file trong Flatpak | `org.freedesktop.portal.FileTransfer`                     |
| Backend OCR                           | `zocr-host`, nạp từ `../ocr/zocr-host` cạnh helper        |
| Định dạng đầu ra                      | PNG                                                       |

## Vai trò trong zalo-for-linux

Ứng dụng Zalo đã giải nén cần một helper chụp màn hình macOS. Trên Linux, `scripts/patches/patch-zcap-linux.js` sửa đoạn tìm helper để ứng dụng chạy `zcap`. Renderer không bị sửa: `zcap` chỉ phản ứng với các lệnh mà Zalo vốn đã gửi.

Bản patch chọn giữa hai đường dẫn:

1. Khi phát triển: `<thư mục main.js>/../native/zcap/zcap`
2. Khi đóng gói: `<thư mục binary Zalo>/app/native/zcap/zcap`

Đường dẫn phát triển được dùng khi nó tồn tại; nếu không, đường dẫn đóng gói được trả về. `scripts/build-native.js zcap` biên dịch binary và bước patch sao chép nó vào `app/native/zcap/zcap` trong `prepare-app`. Icon và font của helper được `scripts/extract-zcap-assets.js` trích từ helper macOS của chính Zalo vào `app/native/zcap/assets/`; các file này không được commit.

## Các chế độ dòng lệnh

| Chế độ                       | Hành vi                                                                                                                                              |
| ---------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------- |
| `zcap zalo2017 <log-dir>`    | Chế độ helper. Phục vụ giao thức của Zalo trên stdin/stdout và ghi log vào `<log-dir>/scrshot.log`.                                                  |
| `zcap --selftest`            | Nạp icon và font chú thích, kiểm tra khung phản hồi và phép cắt ảnh chú thích, rồi in `zcap selftest OK`.                                            |
| `zcap --ocr <image>`         | Chạy OCR trên một ảnh qua `zocr-host` và in văn bản nhận dạng được.                                                                                  |
| `zcap --filetransfer <key>`  | Phân giải token FileTransfer của portal và in danh sách đường dẫn được cấp quyền dưới dạng mảng JSON.                                                |
| `zcap --overlay <dir>`       | Lớp phủ độc lập để kiểm thử thủ công. Đọc `<dir>/meta.json` (`monitor`, `options`) và `<dir>/base.png`, ghi phản hồi giao thức ra stdout.            |
| `zcap --save-portal <image>` | Chế độ nội bộ của thao tác Lưu: mở hộp thoại lưu của desktop trong một tiến trình tách rời, sao chép ảnh tạm tới đường dẫn được chọn và gửi kết quả. |
| `zcap --help`, `zcap -h`     | In hướng dẫn dùng helper và selftest.                                                                                                                |

`zalo2017` là tag giao thức cố định Zalo luôn truyền làm đối số đầu tiên; nó không phải bộ chọn chế độ hay biến. `zcap` so khớp đúng chuỗi này và dùng đối số kế tiếp làm `<log-dir>`.

Ở chế độ `--overlay`, biến `ZCAP_PARENT_PID` làm lớp phủ thoát khi tiến trình đó biến mất. Lớp phủ cũng chuyển văn bản được sao chép từ bảng OCR thành `zcap:textClipboard` để tiến trình cha có thể giữ nó trên clipboard.

## Giao thức truyền thông

Yêu cầu là một đối tượng JSON trên mỗi dòng:

```json
{ "cmd": "zalo:capture", "data": { "language": "_vn", "enableAccept": 1 } }
```

`data` có thể là đối tượng, chuỗi chứa JSON hoặc giá trị thường. Dòng không phải JSON được ghi log và bỏ qua. Lệnh không xác định được ghi log và bỏ qua.

Phản hồi là dòng có khung. Phong bì ngoài mang `id` tăng dần; trường `data` của nó là một **chuỗi** chứa một đối tượng JSON `{cmd, data}` khác:

```text
@cap_resp@{"id":1,"data":"{\"cmd\":\"cap:running\",\"data\":null}"}@end_cap_resp@
```

Các khung liên tiếp cách nhau ít nhất 8 ms vì Electron chỉ đọc khung đầu tiên trong mỗi chunk stdout. Một khung đơn được ghi ngay. Writer được chia sẻ giữa thread đọc stdin và thread UI, nên các khung không xen kẽ nhau.

### Lệnh nhận vào

| Lệnh                                             | Dữ liệu                                                                   | Tác dụng                                                                                |
| ------------------------------------------------ | ------------------------------------------------------------------------- | --------------------------------------------------------------------------------------- |
| `zalo:capture`                                   | `language`, `enableAccept`, `enableSend2Me`, `viMyCloud`, `enMyCloud`     | Chụp desktop và mở lớp phủ. Bị bỏ qua khi đang có một lần chụp khác mở.                 |
| `zalo:editPhoto`                                 | `localImg` / `filePath` / `path`, cùng các trường tùy chọn                | Mở lớp phủ trên ảnh có sẵn thay vì chụp mới.                                            |
| `zalo:captureMultiStart`                         | `region` hoặc `x`/`y`/`w`/`h`, `idReq` / `id` / `sessionId`, các tùy chọn | Bắt đầu chụp cuộn và yêu cầu trang đầu tiên.                                            |
| `zalo:captureMultiDoneAPage`                     | `isLastPage`                                                              | Chụp trang cuộn tiếp theo; ghép ảnh và mở lớp phủ ở trang cuối.                         |
| `zalo:getDataClipboard`                          | `idReq` / `requestId` / `id`                                              | Đọc đường dẫn từ clipboard và trả lời bằng `cap:getClipboard`; helper sau đó thoát.     |
| `zalo:convertBitmap`                             | id yêu cầu                                                                | Xác nhận bằng `cap:convertBitmap`; helper thoát sau một khoảng chờ ngắn.                |
| `zalo:changeDataClipboard`                       | `text`, `urls` / `paths` / `files`                                        | Ghi văn bản và/hoặc danh sách file vào clipboard. Helper thoát sau một khoảng chờ ngắn. |
| `zalo:recvAck`                                   | —                                                                         | Mốc hoạt động dùng trong lúc chờ thoát; tự nó không kéo dài khoảng chờ.                 |
| `zalo:ocrAvailability`                           | `enabled`, `canShareOCRContent` / `can_share_ocr_content`                 | Cập nhật khả dụng OCR cho lần chụp sau.                                                 |
| `cap:quitAction`, `zalo:quit`, `zalo:quitAction` | —                                                                         | Trả lời `cap:quitAction` và kết thúc.                                                   |

Tùy chọn chụp:

- `language` là `_vn` hoặc `_en`; giá trị chứa `en` chọn tiếng Anh, còn lại chọn tiếng Việt.
- `enableAccept` thêm thao tác **Xong**. Thao tác này vắng mặt với ảnh chụp từ cửa sổ chính.
- `enableSend2Me` thêm **Gửi vào My Cloud**. Nhãn lấy từ `viMyCloud`/`enMyCloud`, nếu trống thì dùng bản dịch có sẵn.
- `enableAccept`/`enableSend2Me` thiếu thì mặc định bật, khớp với ảnh chụp từ cửa sổ hội thoại của Zalo.

### Lệnh gửi ra

| Lệnh                       | Dữ liệu                                        | Ý nghĩa                                                           |
| -------------------------- | ---------------------------------------------- | ----------------------------------------------------------------- |
| `cap:initSuccess`          | `{}`                                           | Helper đã sẵn sàng. Gửi lúc khởi động.                            |
| `cap:ocrRequest`           | `{"idReq":"ocr-0"}`                            | Phép dò OCR gửi lúc khởi động.                                    |
| `cap:running`              | `null`                                         | Một lần chụp hoặc phiên cuộn đã bắt đầu.                          |
| `cap:captureAPage`         | `{"idReq": …}`                                 | Yêu cầu trang cuộn tiếp theo.                                     |
| `cap:captureMultiDone`     | `{"idReq", "w", "h"}`                          | Các trang cuộn đã được ghép và lớp phủ đã mở.                     |
| `cap:cancelScrs`           | `null` hoặc `{"reason": …}`                    | Hủy hoặc lỗi chụp/phiên cuộn. Lỗi chụp kèm lý do.                 |
| `cap:noPermission`         | `null`                                         | Chụp thất bại do lỗi quyền hoặc bị từ chối.                       |
| `cap:acceptScrs`           | `"w=<rộng>#h=<cao>"`                           | **Xong**.                                                         |
| `cap:copyScrs`             | `"w=<rộng>#h=<cao>"`                           | **Sao chép**. Theo sau là `zalo:changeDataClipboard`.             |
| `cap:saveScrs`             | đường dẫn đã chọn                              | Hộp thoại lưu đã xong và file đã được ghi.                        |
| `cap:send2meScrs`          | `"w=<rộng>#h=<cao>"`                           | **Gửi vào My Cloud**.                                             |
| `cap:forwardScrs`          | đường dẫn tạm                                  | **Chuyển tiếp**. Ảnh đã được ghi ra PNG tạm.                      |
| `cap:forwardTextScrs`      | `{"text": …}`                                  | **Chia sẻ** từ bảng OCR.                                          |
| `cap:getClipboard`         | chuỗi JSON `{idReq, requestId, urls, content}` | Đường dẫn từ clipboard; `content` nối chúng bằng ký tự gạch đứng. |
| `cap:convertBitmap`        | chuỗi JSON `{idReq, isSuccess}`                | Xác nhận chuyển đổi bitmap.                                       |
| `cap:logActionOcr`         | `{"action":"ocr","length": …}`                 | OCR đã tạo ra văn bản.                                            |
| `cap:osEvent`              | `"0"`, `"1"`, `"4"` hoặc `"5"`                 | Khóa/mở khóa phiên hoặc ngủ/thức.                                 |
| `cap:quitAction`           | `null`                                         | Phản hồi yêu cầu thoát.                                           |
| `zalo:changeDataClipboard` | `{}`                                           | Gửi sau `cap:copyScrs` để renderer làm mới trạng thái clipboard.  |

## Vòng đời helper

Khi khởi động, helper ghi `cap:initSuccess` và `cap:ocrRequest`, rồi chờ trên stdin. GPUI, wgpu, driver GPU, font và icon **chưa** được nạp, nên một helper đang chờ yêu cầu clipboard vẫn nhỏ.

Lệnh `zalo:capture` hoặc `zalo:editPhoto` đầu tiên khởi động vòng lặp sự kiện GPUI. Việc nạp tài nguyên (icon, font, client OCR, theme desktop) chạy trên một thread phụ trong lúc GPUI khởi tạo nền tảng. Tài nguyên được dùng lại trong suốt vòng đời helper đó, nên lần chụp bắt đầu ngay sau lần trước dùng lại ngữ cảnh đã ấm.

Hành vi thoát phụ thuộc thao tác cuối:

- Yêu cầu chỉ liên quan clipboard không khởi động GPUI. `zalo:getDataClipboard` thoát ngay khi phản hồi được ghi.
- `zalo:convertBitmap` và `zalo:changeDataClipboard` thoát sau 100 ms nếu không có yêu cầu mới, để renderer kịp đọc clipboard.
- **Thoát** và **Chuyển tiếp** thoát ngay sau phản hồi.
- **Sao chép**, **Gửi vào My Cloud** và **Xong** đưa ảnh lên clipboard rồi thoát sau 100 ms ân hạn clipboard.
- **Lưu** chạy tiến trình con `--save-portal` tách rời, đóng lớp phủ và giữ helper sống tới khi hộp thoại đóng và tiến trình con phản hồi.
- Stdin đóng, lệnh thoát hoặc đóng UI đều kết thúc tiến trình. Electron khởi động helper mới cho lần chụp sau, nên bộ nhớ GPU và texture không được giữ lại giữa các lần chụp.
- Chụp, sửa ảnh hoặc mở lớp phủ thất bại cũng kết thúc helper ngay; không để lại helper rảnh sau khi tác vụ xong.

Bộ theo dõi sự kiện OS khởi động cùng UI, không khởi động cùng helper đang chờ.

## Chụp màn hình

### X11

`x11rb` liệt kê màn hình qua XRandR. Một lần chụp thường lấy toàn bộ desktop ảo để một lớp phủ có thể trải trên mọi màn hình. Khi chụp vùng (dùng cho cuộn), hình chữ nhật yêu cầu được giao với từng màn hình, mỗi màn hình được chụp ở mật độ điểm ảnh gốc và các phần cắt được đặt đúng độ lệch tương đối.

### Wayland

Helper chỉ nói Wayland thuần. Output cùng vị trí logic, mode hiện tại, transform và tỉ lệ nguyên đến từ `wl_output`; điểm ảnh đến từ yêu cầu `org.freedesktop.portal.Screenshot` không tương tác. File trả về được giải mã, cắt theo output hoặc vùng yêu cầu rồi xóa. Không dùng XRandR, XWayland hay giao diện chụp riêng của compositor, và không chạy binary chụp màn hình nào.

Một surface toàn màn hình trên Wayland thuộc về một output, nên một lớp phủ phủ một màn hình. Không có khung desktop ảo như X11; vùng được cắt từ ảnh portal theo tỉ lệ logic sang native đã yêu cầu.

### Chụp cuộn

`zalo:captureMultiStart` ghi nhận vùng, tỉ lệ màn hình và tùy chọn chụp, rồi yêu cầu trang 1. Với mỗi `zalo:captureMultiDoneAPage`, cùng vùng đó được chụp lại. Các dòng trùng với trang trước được phát hiện và loại bỏ, sau đó các trang được nối dọc.

Giới hạn: 200 trang và 60.000 px chiều cao sau ghép. Vượt giới hạn hoặc lỗi khi chụp một trang sẽ trả `cap:cancelScrs` và hủy phiên. Ở trang cuối, ảnh đã ghép mở trong lớp phủ thường và `cap:captureMultiDone` báo kích thước.

### Ảnh để chỉnh sửa

`zalo:editPhoto` nạp `localImg`/`filePath`/`path` bằng crate `image` và mở trong cùng lớp phủ. Hình học màn hình đang hoạt động được dùng để tính tỉ lệ hiển thị; nếu không xác định được, một giá trị dự phòng 1×1 được dùng.

## Giao diện lớp phủ

Lớp phủ theo bố cục helper trên Windows:

- Desktop bị làm mờ, hình chữ nhật chọn vùng viền nét đứt và tám tay nắm đổi kích thước.
- Thanh công cụ dọc 45×45, canh đáy theo vùng chọn, đặt bên phải (hoặc bên trái khi không đủ chỗ).
- Thanh thao tác cao 45 px dưới vùng chọn, canh phải; tự lật lên trên khi sẽ ra khỏi màn hình.
- Popover trắng cho menu hình và bảng màu/cỡ bút.
- Kính lúp gần con trỏ với vùng phóng to và tọa độ điểm ảnh gốc.
- Thẻ gợi ý ở giữa khi lớp phủ còn trống, tooltip tối, toast tạm thời và bảng kết quả OCR 360×260.

### Thanh công cụ

| Nút      | Hành vi                                                                    |
| -------- | -------------------------------------------------------------------------- |
| Văn bản  | Công cụ chú thích văn bản; nhấp để đặt con trỏ và mở IME.                  |
| Vẽ       | Công cụ vẽ tự do.                                                          |
| Hình     | Giữ hình gần nhất (chữ nhật, ellipse, mũi tên hoặc đường) và mở menu hình. |
| Làm mờ   | Công cụ mosaic; kéo trên một vùng để làm điểm ảnh hóa.                     |
| Màu      | Ô màu hiện tại và cỡ bút; mở bảng chọn.                                    |
| Hoàn tác | Hoàn tác chú thích cuối; mờ đi khi lịch sử trống.                          |
| OCR      | Chỉ xuất hiện khi OCR được bật và đã tìm thấy `zocr-host`.                 |

Bảng màu có bốn màu (đỏ, xanh lá, xanh dương, đen) và thanh trượt cỡ bút dùng chung cho các công cụ vẽ. Cỡ chữ theo cỡ bút (14, 20 hoặc 28 px).

### Thanh thao tác

Các nút được tạo theo cờ của từng lần chụp:

`Thoát` → `Chuyển tiếp` → `Gửi vào My Cloud` (khi `enableSend2Me`) → `Lưu` → `Sao chép` → `Xong` (khi `enableAccept`).

### Chọn và chỉnh sửa

- Nhấp và kéo để tạo vùng chọn; kéo bên trong để di chuyển; kéo tay nắm để đổi kích thước.
- Lăn chuột phóng to từ 1× đến 8× quanh con trỏ; `Ctrl++`/`Ctrl+-` phóng to quanh tâm. Giữ nút giữa và kéo để di chuyển khung nhìn khi đã phóng to.
- Phím mũi tên di chuyển vùng chọn 1 px; giữ `Shift` thì 10 px.
- Với công cụ Văn bản, nhấp vào một chú thích văn bản có sẵn để mở lại để chỉnh sửa. Các công cụ khác luôn tạo chú thích mới.
- Văn bản được nhập qua `zwp_text_input_v3` trên Wayland và XIM trên X11 (`EntityInputHandler`), nên preedit, cửa sổ ứng viên và bộ gõ tiếng Việt của fcitx5 và ibus hoạt động khi compositor/XIM server cấp input context. Cửa sổ ứng viên bám theo con trỏ.
- Nhấp phải bỏ chú thích hoặc văn bản đang sửa; nếu không thì hủy lần chụp. Nhấp đúp ngoài vùng chrome chấp nhận vùng chọn khi **Xong** được bật.
- `Esc` gỡ trạng thái theo thứ tự: đóng menu hoặc bảng màu, đóng bảng OCR, bỏ chú thích đang vẽ, hủy lần chụp.
- `Enter` chỉ chấp nhận khi thao tác **Xong** có mặt. Enter ở numpad không phân biệt được qua GPUI và hành xử như Return.

### Phím tắt

| Phím tắt                 | Thao tác                                      |
| ------------------------ | --------------------------------------------- |
| `Esc`                    | Hủy / gỡ trạng thái hiện tại                  |
| `Enter`                  | Xong (chỉ khi được bật)                       |
| `Ctrl+C`                 | Sao chép                                      |
| `Ctrl+S`                 | Lưu                                           |
| `Ctrl+Z`                 | Hoàn tác                                      |
| `Ctrl+Shift+Z`, `Ctrl+Y` | Làm lại                                       |
| `Ctrl++`, `Ctrl+=`       | Phóng to                                      |
| `Ctrl+-`                 | Thu nhỏ                                       |
| `Alt+T`                  | Công cụ văn bản                               |
| `Alt+D`                  | Công cụ vẽ                                    |
| `Alt+R`                  | Hình chữ nhật                                 |
| `Alt+C`                  | Ellipse                                       |
| `Alt+A`                  | Mũi tên                                       |
| `Alt+B`                  | Mosaic                                        |
| `Backspace`, `Delete`    | Xóa chú thích cuối                            |
| Phím mũi tên             | Di chuyển vùng chọn (1 px, 10 px với `Shift`) |

### Tích hợp cửa sổ

- Wayland: cửa sổ `xdg_toplevel` toàn màn hình bình thường. Compositor quản lý nó như cửa sổ thường nên focus và input method hoạt động; chế độ toàn màn hình phủ lên panel/bar (niri vẽ cửa sổ toàn màn hình đứng yên phía trên top/bar layer; GNOME, KDE, sway và Hyprland phủ panel của chúng khi toàn màn hình).
- X11: cửa sổ toàn màn hình do WM quản lý, đánh dấu `_NET_WM_STATE_FULLSCREEN`, `_NET_WM_STATE_ABOVE`, `_NET_WM_STATE_SKIP_TASKBAR` và `_NET_WM_STATE_SKIP_PAGER`. Window manager giữ focus nên XIM bật được fcitx5/ibus; helper vẫn tự nâng và lấy focus để dự phòng. `WM_NORMAL_HINTS` ghim cửa sổ theo kích thước desktop, và một luồng canh gác đặt lại toàn màn hình mỗi khi WM hoặc ứng dụng khác gỡ nó, nên lớp phủ không thể bị thu về cửa sổ dạng tile.
- Phần chrome dùng theme tối duy nhất đi kèm; thiết lập sáng/tối của desktop không được xem xét.

## Chú thích và xuất ảnh

Các loại chú thích là hình chữ nhật, ellipse, mũi tên, đường, vẽ tự do, mosaic và văn bản. Mỗi chú thích lưu công cụ, điểm đầu/cuối, các điểm vẽ tự do, màu, độ dày nét, văn bản và cỡ chữ. Hoàn tác và làm lại giữ ảnh chụp đầy đủ của danh sách chú thích.

Lớp phủ vẽ bản xem trước vector. Bước xuất không chụp lại lớp phủ: `render_crop` cắt ảnh gốc ở mật độ điểm ảnh native rồi vẽ chú thích trên CPU bằng `imageproc` và `ab_glyph`. Khối mosaic bị giới hạn trong 2–32 px. PNG xuất ra chỉ chứa vùng đã chọn và các chú thích nằm trong đó; chrome, lớp làm mờ, gợi ý và kính lúp không bao giờ được đưa vào.

## Clipboard

Một thread clipboard riêng sở hữu `arboard` trong suốt vòng đời tiến trình:

- Wayland: giao thức data-control của compositor.
- X11: selection X11, do tiến trình này sở hữu.

Đối tượng được tạo ở lần dùng đầu, nên helper chỉ chụp ảnh không mở kết nối clipboard. Các thao tác được hỗ trợ: ảnh, văn bản và danh sách file.

Sau khi đưa ảnh lên clipboard, helper chờ tối đa 300 ms để renderer không thể đọc clipboard trước khi điểm ảnh có mặt. `zalo:getDataClipboard` đọc đường dẫn theo thứ tự:

1. Trong Flatpak (hoặc `ZCAP_FLATPAK=1`), đọc token clipboard `application/vnd.portal.filetransfer` trước và phân giải qua document portal.
2. Nếu không, đọc danh sách file.
3. Nếu không, phân tích các đường dẫn `file://` từ văn bản thường, giải mã percent trên từng dòng và chỉ giữ file tồn tại.
4. Nếu không, ghi ảnh trên clipboard ra PNG tạm dưới `zscr/` và trả đường dẫn đó.

Lần đọc hết hạn sau 500 ms và trả danh sách rỗng.

## Lưu, Chuyển tiếp, Gửi vào My Cloud

**Lưu** ghi vùng chọn ra PNG tạm và chạy tiến trình `zcap --save-portal <temp>` tách rời. Tiến trình này mở hộp thoại chọn file của desktop (`org.freedesktop.portal.FileChooser`) với bộ lọc PNG và tên mặc định `screenshot_<epoch giây>.png` trong thư mục Pictures của XDG, sao chép ảnh tạm tới đường dẫn được chọn rồi gửi `cap:saveScrs`, hoặc `cap:cancelScrs` khi hủy hay lỗi. File tạm luôn bị xóa.

**Chuyển tiếp** ghi vùng chọn ra `zscr/zscr_<epoch>_<n>.png` trong thư mục tạm của hệ thống và báo đường dẫn đó bằng `cap:forwardScrs`.

**Gửi vào My Cloud** đưa ảnh lên clipboard và báo kích thước bằng `cap:send2meScrs`.

## OCR

`zocr-host` được nạp từ một đường dẫn duy nhất: `<thư mục binary>/../ocr/zocr-host` (với helper đã triển khai: `app/native/ocr/zocr-host`).

Một yêu cầu ghi vùng chọn đã cắt ra PNG tạm, chạy `zocr-host` với thư mục đó làm thư mục làm việc và một `ZOCR_AUTH_TOKEN` mới, ghi độ dài token và token, rồi gửi một khung nhận dạng file chứa đường dẫn PNG và định dạng. Phản hồi là khung JSON có các giá trị `result.lines[].text` được nối bằng xuống dòng. Host bị kill và file tạm bị xóa sau đó; yêu cầu hết hạn sau 30 giây.

Trong lớp phủ, khả dụng OCR đến từ thông điệp `zalo:ocrAvailability` mới nhất; helper gửi một phép dò lúc khởi động. Bảng kết quả có **Sao chép** và, khi `canShareOCRContent` đúng, **Chia sẻ**. Chia sẻ gửi văn bản bằng `cap:forwardTextScrs`. Nhận dạng thành công được báo bằng `cap:logActionOcr`.

## Chuyển file trong Flatpak

Trong sandbox Flatpak, đường dẫn host trên clipboard không đọc được. Helper đọc token FileTransfer của document portal từ clipboard và phân giải qua `org.freedesktop.portal.FileTransfer.RetrieveFiles`, nên renderer nhận được đường dẫn đọc được trong sandbox.

Cùng phép tra cứu được mở cho kiểm tra thủ công:

```sh
zcap --filetransfer <portal-key>
```

Lệnh in ra mảng JSON các đường dẫn được cấp quyền.

## Sự kiện OS

Sau khi UI khởi động, một bộ theo dõi hỏi logind mỗi giây và chuyển các thay đổi trạng thái qua giao thức:

| Mã  | Ý nghĩa                                             |
| --- | --------------------------------------------------- |
| `0` | Phiên bị khóa (`LockedHint` chuyển sang đúng)       |
| `1` | Phiên được mở khóa                                  |
| `4` | Chuẩn bị ngủ (`PreparingForSleep` chuyển sang đúng) |
| `5` | Thức dậy sau ngủ                                    |

Chỉ các lần chuyển trạng thái được gửi. Nếu logind hoặc proxy manager/session không có, sự kiện OS bị tắt và một cảnh báo được ghi log.

## Tài nguyên, font và theme

Tài nguyên nằm trong một thư mục duy nhất: `<thư mục binary>/assets`.

Icon được đọc từ `assets/icons` theo đúng tên file mà lớp phủ dùng: bộ icon của helper macOS `light-*-icon.svg`, `ocr.svg`, `zoom-in.svg`, `Close.svg` và `zalo.ico`.

Font được đọc từ `assets/fonts`: hai mặt Segoe UI Text cho giao diện lớp phủ; chú thích dùng `Segoe-UI-Variable-Static-Text.ttf` và lùi về font sans-serif của hệ thống. Bộ trích lúc build yêu cầu `fonts/Segoe-UI-Variable-Static-Small.ttf`, `icons/ocr.svg` và `msc_icons/crop-icon.svg`, và báo lỗi nếu helper của Zalo không còn cung cấp chúng.

## Ghi log

Khi Zalo khởi động helper kèm thư mục log, log là `<log-dir>/scrshot.log`. Nếu không, log là `$XDG_CONFIG_HOME/ZaloData/scrshot.log`, lùi về `~/.config/ZaloData/scrshot.log` rồi `/tmp/scrshot.log`.

Mỗi dòng được ghi ra stderr và nối vào file:

```text
#<epoch mili giây> | <mức> <thông điệp>
```

Khởi động ghi tham số; chụp, clipboard, OCR, lưu, giới hạn cuộn, lệnh không xác định và dòng giao thức bị bỏ qua được ghi khi xảy ra.

## Biến môi trường

| Biến                                                                    | Mục đích                                                                                 |
| ----------------------------------------------------------------------- | ---------------------------------------------------------------------------------------- |
| `ZCAP_GPU_PREF`                                                         | `default` bỏ qua bước re-exec OpenGL, nên Vulkan vẫn khả dụng.                           |
| `ZCAP_GPU_PREPARED`                                                     | Dấu nội bộ đặt khi re-exec OpenGL; ngăn lặp.                                             |
| `ZCAP_FLATPAK`                                                          | `1` buộc dùng đường clipboard/portal của Flatpak.                                        |
| `ZCAP_PARENT_PID`                                                       | `--overlay` thoát khi tiến trình này biến mất.                                           |
| `MALLOC_TRIM_THRESHOLD_`                                                | Đặt thành `65536` khi re-exec nếu chưa có, để bộ đệm tải lên được trả về kernel sớm hơn. |
| `VK_ICD_FILENAMES`, `VK_DRIVER_FILES`, `__EGL_VENDOR_LIBRARY_FILENAMES` | Được đặt nội bộ khi re-exec OpenGL; không phải thiết lập người dùng.                     |

## Chọn GPU

OpenGL là backend duy nhất được dùng. Trước khi GPUI tạo instance wgpu, helper re-exec chính nó với:

- `VK_ICD_FILENAMES` / `VK_DRIVER_FILES` trỏ tới một file không tồn tại, nên loader Vulkan không tìm thấy driver và wgpu không liệt kê adapter Vulkan nào,
- `__EGL_VENDOR_LIBRARY_FILENAMES` với Mesa đứng đầu, nên GPU tích hợp Intel/AMD được liệt kê trước GPU rời NVIDIA và thiết bị llvmpipe của Mesa vẫn có mặt. Danh sách có sẵn, ví dụ danh sách Flatpak cung cấp cho extension GL của host, được giữ lại và sắp xếp lại; nếu không có thì dùng `/usr/share/glvnd/egl_vendor.d`,
- `MALLOC_TRIM_THRESHOLD_=65536` khi chưa được đặt.

GPUI thử adapter theo thứ tự (rời, tích hợp, khác, rồi CPU). Nếu thiết bị GL phần cứng không tạo được surface hoặc device, nó chọn adapter phần mềm llvmpipe, nên lớp phủ vẫn render khi driver GL phần cứng lỗi. Hệ thống không có thư mục EGL vendor giữ đường tìm EGL mặc định.

Bước re-exec chỉ chạy cho chế độ helper và `--overlay`, và không chạy khi `ZCAP_GPU_PREPARED` đã được đặt. `ZCAP_GPU_PREF=default` bỏ qua hoàn toàn.

## Bố cục mã nguồn

| Module              | Vai trò                                                                                                              |
| ------------------- | -------------------------------------------------------------------------------------------------------------------- |
| `main.rs`           | Các chế độ CLI, khởi động helper, vòng đời GPUI, tùy chọn cửa sổ lớp phủ, selftest.                                  |
| `protocol/`         | Phân tích yêu cầu, đóng khung phản hồi, trợ giúp trường dữ liệu, writer stdout có nhịp.                              |
| `session/`          | Vòng lặp stdin, điều phối lệnh, worker chụp, phiên cuộn.                                                             |
| `session/scroll.rs` | Giới hạn trang, phát hiện chồng lấn và ghép dọc.                                                                     |
| `capture/`          | Dò màn hình (XRandR/`wl_output`), chụp qua portal, chia tỉ lệ và cắt vùng.                                           |
| `gpu.rs`            | Re-exec OpenGL và danh sách EGL vendor.                                                                              |
| `ui/`               | Trạng thái lớp phủ, tích hợp cửa sổ, theme, icon, chuỗi, tooltip, kính lúp, thanh công cụ, thanh thao tác, phím tắt. |
| `ui/overlay.rs`     | Máy trạng thái tương tác, vẽ trực tiếp, sửa văn bản, xuất ảnh.                                                       |
| `annotate/`         | Mô hình chú thích, cắt ảnh, vẽ trên CPU và mosaic.                                                                   |
| `clipboard/`        | Thread clipboard, thao tác ảnh/văn bản/file, đường token Flatpak.                                                    |
| `save/`             | Phân giải thư mục Pictures XDG, hộp thoại lưu portal, đường dẫn tạm chuyển tiếp, ghi PNG.                            |
| `ocr/`              | Đường dẫn `zocr-host` và client có khung.                                                                            |
| `filetransfer/`     | Phân giải token FileTransfer của portal.                                                                             |
| `os_events/`        | Bộ theo dõi khóa/ngủ của logind.                                                                                     |
| `assets.rs`         | Đường dẫn tài nguyên đã triển khai.                                                                                  |
| `font/`             | Nạp font UI/chú thích đi kèm và lùi về font hệ thống.                                                                |
| `log/`              | Logger ghi mốc thời gian, mức và thông điệp ra file và stderr.                                                       |

## Dịch ngược phòng sạch

Mã nguồn gốc của helper không có sẵn. `zcap` là bản viết lại theo phương pháp phòng sạch, dựa trên luồng giao thức quan sát được, hành vi lớp phủ đã ghi lại và các tệp Zalo phát hành kèm ứng dụng desktop.

- Giao thức stdin/stdout và các trường lệnh được xác định từ thông điệp trao đổi với Zalo, không sao chép mã helper.
- Bố cục lớp phủ, phím tắt và hành vi xuất ảnh được dựng lại từ ảnh chụp và hành vi người dùng thấy được.
- Icon và font được trích từ helper macOS của Zalo lúc build; không commit và không dùng lại binary hay mã nguồn của helper.
- Quy trình phòng sạch của dự án tách phân tích khỏi triển khai: giai đoạn phân tích "bẩn" chỉ tạo tài liệu, binary và mã trích xuất bị xóa, rồi bản viết lại được làm mới.

Mục này mô tả phương pháp, không phải tuyên bố pháp lý.

## Biên dịch và triển khai

Từ gốc repository:

```sh
# Chỉ biên dịch helper qua bộ build native của dự án
node scripts/build-native.js zcap

# Hoặc biên dịch trực tiếp crate trong workspace
cargo build --release -p zcap
```

Bản build dự án `npm run main` biên dịch mọi target native và `prepare-app` chạy `patch-zcap-linux`, bước này cài binary vào `app/native/zcap/zcap` và sửa đoạn tìm helper của Zalo. Helper macOS của Zalo cũng được đọc lúc build để trích tài nguyên icon và font vào `app/native/zcap/assets/`.

## Kiểm tra

```sh
cargo test -p zcap
app/native/zcap/zcap --selftest
```

Unit test bao phủ đóng khung và phân tích giao thức, ánh xạ tùy chọn chụp, giải mã URI clipboard, giải mã URI lưu, chồng lấn và giới hạn cuộn, vẽ chú thích và bảng phím tắt. Selftest kiểm tra tài nguyên đã triển khai, các dấu khung phản hồi, phép cắt ảnh chú thích và giá trị mặc định của tùy chọn.

## Giới hạn và lưu ý hành vi

- Một lớp phủ phủ một màn hình trên Wayland; X11 có thể trải trên desktop ảo.
- Chụp trên Wayland phụ thuộc portal chụp màn hình của desktop và hộp thoại cấp quyền của nó; yêu cầu bị từ chối kết thúc bằng `cap:noPermission` hoặc `cap:cancelScrs`.
- Yêu cầu chụp khi lớp phủ đang mở bị bỏ qua.
- Chụp cuộn giới hạn 200 trang / 60.000 px.
- Enter ở numpad hành xử như Return vì GPUI không phân biệt được.
- OCR cần `zocr-host` tại `<thư mục binary>/../ocr/zocr-host`; nếu không, thao tác OCR không khả dụng.
- Icon và font không nhúng trong binary; triển khai chúng cạnh binary trong `<thư mục binary>/assets`.
