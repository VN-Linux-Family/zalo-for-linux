# Đóng góp cho Zalo for Linux

[English](./CONTRIBUTING.md) | **Tiếng Việt**

Cảm ơn bạn đã dành thời gian đóng góp. Zalo for Linux là bản port có nguồn gốc từ bản macOS chính thức rồi đóng gói lại kèm các bản vá (patch) cho Linux.

## Trước khi bắt đầu

Đọc các tài liệu mô tả cách dự án hoạt động:

- [docs/dev/architecture.vi.md](./docs/dev/architecture.vi.md) — build pipeline và cách các patch được áp dụng
- [docs/dev/development.vi.md](./docs/dev/development.vi.md) — build từ mã nguồn, các script, biến môi trường, cách thêm patch
- [docs/dev/patch-guide.vi.md](./docs/dev/patch-guide.vi.md) — hướng dẫn viết, kiểm thử và duy trì các bản vá JavaScript
- [docs/dev/ci-workflow.vi.md](./docs/dev/ci-workflow.vi.md) — quy trình CI/CD, cơ chế thăm dò Zalo mới và bot phát hành
- [docs/user/features.vi.md](./docs/user/features.vi.md) — những tính năng bổ sung so với client chính thức
- [docs/user/known-issues.vi.md](./docs/user/known-issues.vi.md) — các giới hạn hiện tại và bảng tra cứu cách khắc phục

Sau đó tìm trong [issue](https://github.com/VN-Linux-Family/zalo-for-linux/issues) và pull request hiện có trước khi bắt tay: có thể đã có người làm cùng việc.

Bản thân Zalo là phần mềm độc quyền. Không bao giờ commit binary của Zalo, nội dung `app.asar` đã giải nén, hay file `.node` dựng sẵn — các native addon luôn được build lại từ source và không có mã độc quyền nào trong repo ([native/addons/README.vi.md](./native/addons/README.vi.md)).

## Các cách đóng góp

- **Báo lỗi** — xem [Báo cáo lỗi](#báo-cáo-lỗi).
- **Đề xuất tính năng** — xem [Đề xuất tính năng](#đề-xuất-tính-năng).
- **Code** — patch JavaScript trong `scripts/patches/`, addon Rust trong `native/addons/` và `native/engines/zocr/`, engine gọi điện Rust trong `native/engines/zcall/`.
- **Tài liệu** — hỗ trợ song ngữ (tiếng Anh và tiếng Việt) cho toàn bộ tài liệu (xem [Tài liệu](#tài-liệu)).
- **Kiểm thử** — nhất là trên aarch64
- **Đóng gói** — AppImage là bản build chính thức; repo cũng có Nix flake (xem mục NixOS trong [README.vi.md](./docs/user/README.vi.md)).

## Thiết lập môi trường phát triển

Yêu cầu:

- Linux x86_64 hoặc aarch64
- Node.js 22 và npm (CI dùng `node-version: '22'`)
- `7z` để giải nén ứng dụng macOS
- C++ build tools cho các native addon
- Rust toolchain (stable)
- Để gọi điện: máy chủ PulseAudio/PipeWire-Pulse
- Python 3 cho helper chụp màn hình XDG Desktop Portal và các bài test screenshot

```bash
git clone https://github.com/VN-Linux-Family/zalo-for-linux.git
cd zalo-for-linux
git submodule update --init --recursive
npm ci --prefer-offline --no-audit
npm run main
```

Có thể chạy riêng từng bước:

```bash
npm run main:setup      # tải + giải nén vào app/ và temp/
npm run main:build      # đóng gói AppImage từ app/
npm run start           # chạy ứng dụng đã giải nén ở chế độ dev
```

Danh sách đầy đủ các script, biến môi trường (`ZALO_VERSION`, `ZADARK_VERSION`, `FORCE_DOWNLOAD`) và cách thêm patch: xem [DEVELOPMENT.vi.md](./docs/dev/development.vi.md).

## Phong cách code

Patch nằm mỗi file một cái trong `scripts/patches/patch-<name>.js` và export `{ main }`. Luôn kiểm tra pattern mong đợi có tồn tại trước khi thay — vì Zalo cập nhật là code sẽ bị sửa -> không tìm được pattern để patch — rồi đăng ký patch trong `scripts/prepare-app.js` (xem [patch-guide.vi.md](./docs/dev/patch-guide.vi.md)).

## Kiểm thử

```bash
npm ci --prefer-offline --no-audit   # chạy một lần
npm test                             # node --test 'tests/**/*.test.js'
```

Thêm test trong `tests/<area>-<topic>.test.js`.

Kiểm thử các crate Rust:

```bash
for c in native/engines/*/Cargo.toml; do cargo test --manifest-path "$c" --locked; done
for c in native/addons/*/Cargo.toml; do cargo test --manifest-path "$c" --locked; done
```

## Tài liệu

Tài liệu được tổ chức tập trung với hỗ trợ song ngữ đầy đủ (Tiếng Anh & Tiếng Việt):

- **Tài liệu kỹ thuật / Lập trình viên** (`docs/dev/`): Kiến trúc, phát triển, viết patch, CI workflow (`<tên>.md` và `<tên>.vi.md`).
- **Tài liệu người dùng** (`docs/user/` và `README` ở root): Hướng dẫn cài đặt, lỗi đã biết, tính năng (`<tên>.md` và `<tên>.vi.md`).
- **Tài liệu thành phần**: Các native addon trong `native/addons/` có tài liệu riêng (`native/addons/README.md` và `native/addons/README.vi.md`).

## Pull Request và Commit

Pull request gửi vào nhánh **`main`**.

- Tên nhánh: `feat/<slug>`, `fix/<slug>`, `docs/<slug>`, `chore/<slug>` — không mở PR từ nhánh `main` của fork cá nhân vào `main` của repo gốc.
- Một thay đổi logic trên mỗi pull request để tiện review.
- Luôn rebase trên `main` trước khi mở PR.
- `app.setName` trong `main.js` và StartupWMClass trong `package.json` **bắt buộc là `Zalo`**.
- Nếu phát triển tính năng mới, hãy kiểm thử trước và chụp ảnh màn hình (nhớ làm mờ thông tin cá nhân).
- Tiêu đề commit: tuân thủ Conventional Commits (ví dụ: `feat(call): ...`, `fix(ui): ...`).
- Mô tả PR: nêu rõ lý do thay đổi, `Closes #N` nếu sửa issue, nền tảng đã thử (x86_64 hay aarch64, X11 hay Wayland).
- Không được có code hay native addon đã dịch ngược nào vi phạm hướng dẫn của chúng mình; vui lòng xem [hướng dẫn dưới đây](#hướng-dẫn-re-và-rea-cho-native-addons) để biết thêm

Checklist trước khi mở PR:

- [ ] `npm test` pass, và các test Rust ở trên pass nếu bạn sửa crate.
- [ ] Không có file sinh ra khi build (`app/`, `temp/`, `dist/`, `node_modules/`).
- [ ] Không có binary hay file `.node` dựng sẵn.
- [ ] Không được có code hay nativelib đã dịch ngược nào vi phạm hướng dẫn (bắt buộc)
- [ ] Đã kiểm thử trên máy bạn và chụp ảnh màn hình (nếu sửa UI).
- [ ] Tài liệu đã được cập nhật tương ứng.

## Báo cáo lỗi

Kèm theo:

- Phiên bản và biến thể (Original hoặc ZaDark), cùng cách bạn cài (AppImage, am, Gear Lever, NixOS, AUR);
- Distro và phiên bản kernel;
- Desktop environment và display server (X11 hay Wayland);
- Các bước tái hiện, kết quả mong đợi và thực tế.

## Đề xuất tính năng

Kiểm tra [features.vi.md](./docs/user/features.vi.md), [known-issues.vi.md](./docs/user/known-issues.vi.md) và các issue hiện có trước. Mô tả use case và lý do tính năng thuộc phạm vi của bản port này chứ không phải bản thân Zalo.

## Sử dụng AI

Chúng mình hoan nghênh việc sử dụng các công cụ AI một cách có trách nhiệm (như Codex, Claude Code, v.v.) để hỗ trợ viết code, patch hoặc tài liệu. Tuy nhiên, vui lòng tuân thủ:

- **Rà soát lại mọi thứ:** Bạn chịu trách nhiệm hoàn toàn cho tất cả code và nội dung do mình gửi lên. Đảm bảo đã kiểm tra kỹ, kiểm thử và hiểu rõ bất kỳ kết quả nào do AI tạo ra.
- **Khai báo nếu sử dụng nhiều:** Nếu pull request hoặc một phần lớn của patch/tài liệu được tạo ra chủ yếu bởi AI, vui lòng đề cập ngắn gọn trong phần mô tả của pull request.
- **Không gửi code chưa qua kiểm chứng:** Không sao chép mù quáng code do AI tạo ra, đặc biệt là đối với các addon native (`native/addons/`, `native/engines/`) để tránh lỗi an toàn bộ nhớ.

## Hướng dẫn RE và REA cho native addons

Dự án này hoan nghênh các nỗ lực dịch ngược (RE) và Reverse Engineer Anything (REA) để giúp tích hợp lại các native addon hoặc khắc phục issue. Tuy nhiên, để bảo vệ dự án khỏi việc nhiễm mã độc quyền và các rủi ro pháp lý, các nguyên tắc nghiêm ngặt sau đây phải được tuân thủ:

- **Môi trường phòng sạch (clean room):**
    - Các hoạt động RE và REA phải tuân thủ nghiêm ngặt các tiêu chuẩn clean room. Nếu dùng chung một mô hình AI, bạn **bắt buộc** phải bắt đầu một phiên trò chuyện hoàn toàn mới và xóa phiên cũ đi (_khuyến khích sử dụng hai mô hình AI khác nhau để tránh tình trạng nhiễm chéo kiến thức_).
    - Bên trong thư mục làm việc của bạn, chỉ được phép tồn tại các tài liệu xuất phát từ phiên trò chuyện trước đó.
    - Khi giai đoạn "bẩn" (code hoặc phân tích thô chưa qua làm sạch sau dịch ngược) kết thúc, toàn bộ các tệp nhị phân và mã nguồn liên quan phải được xóa sạch hoàn toàn để ngăn các mô hình AI xử lý nội dung độc quyền.
- **Ghi nhận AI cho REA:** Nếu bất kỳ đoạn code hoặc bản vá nào được tạo ra thông qua REA, bạn phải nêu rõ rằng nó được tạo bởi AI (tham khảo phần [Sử dụng AI](#sử-dụng-ai) ở trên).
- **Các điều cấm:**
    - **TUYỆT ĐỐI CẤM:** Thực hiện REA trong cùng một phiên trò chuyện/phiên chung; sử dụng binary hoặc mã nguồn độc quyền hoặc thuộc "All Rights Reserved" cho mã nguồn sau giai đoạn bẩn; hoặc thực hiện RE bằng cách sao chép trực tiếp mã nguồn. (Nếu mã nguồn gốc mở nhưng bị hạn chế, vui lòng tạo patch `.js` thay thế — xem [phần này](./docs/dev/development.vi.md#thêm-một-bản-vá-mới-adding-a-new-patch)).
- **Thực thi:** Nếu các quy tắc này không được tuân thủ nghiêm ngặt, **Các bạn maintainer phía chúng mình có quyền đóng pull request của bạn ngay lập tức mà không cần thông báo trước.**

## Code từ các repo khác

Nếu bạn tích hợp mã nguồn từ một repo khác không sử dụng giấy phép BSD 3-Clause, vui lòng đính kèm thông tin giấy phép gốc và ghi rõ nguồn gốc xuất xứ:

- **Nếu là toàn bộ thư mục:** Thêm một file thông báo (vui lòng đặt tên là `LICENSE-<thư-mục>`) ở gốc của thư mục được mang sang:

    ```text
    This folder is licensed under the BSD 3-Clause LICENSE file at the project root.

    --------------------------------------------------------------------------------

    ORIGINAL CODE & PORTIONS NOTICE (<giấy-phép-gốc>)

    The original code inside this directory was derived from:
    <repo> (bạn có thể thêm "now deleted/hidden" nếu liên kết tới repo đã chết)

    Copyright (c) 2024-2026 <tên> <email (nếu có)>

    <văn-bản-giấy-phép-gốc>
    ```

- **Nếu là từng file riêng lẻ**: Thêm phần chú thích (comment header) ở ngay đầu file:

    ```text
    Original copyright
    This file is derived from: <repo-gốc>
    Copyright (c) 2026 <tên> <email>
    Licensed under the <giấy-phép-gốc> License.
    ---------------------------------------------------------------------------
    Integration copyright
    Copyright (c) 2026 doandat943 and Việt Nam Linux Family
    Licensed under the BSD 3-Clause License.
    ```

- **Kiểm thử & Tính tương thích**: Giống như các đoạn code hay patch có sự hỗ trợ của AI, bạn chịu hoàn toàn trách nhiệm kiểm thử code ngoài để đảm bảo chúng hoạt động trong hệ thống build của chúng mình mà không gây ra lỗi hồi quy hay rò rỉ bộ nhớ.
- **Ghi rõ nguồn**: Nêu rõ repo nguồn và xuất xứ chính xác trong phần mô tả pull request và lịch sử commit của bạn.

## Bảo mật

Không mở issue công khai cho lỗ hổng bảo mật. Dùng tab **Security** của repo và chọn "Report a vulnerability" (GitHub private advisory).

## Giấy phép

Bằng việc đóng góp, bạn đồng ý rằng phần đóng góp của bạn được cấp phép theo cùng giấy phép với dự án — xem [LICENSE](./LICENSE). Repo này không có CLA. Zalo là thương hiệu của VNG Corporation; dự án này không liên kết với VNG Corporation và cũng không được VNG Corporation bảo trợ.

## Quy tắc ứng xử

Dự án tuân theo [Contributor Covenant, phiên bản 2.0](https://www.contributor-covenant.org/version/2/0/code_of_conduct/).

Cảm ơn bạn đã đóng góp!
