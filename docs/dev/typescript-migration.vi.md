# Hướng dẫn migrate sang TypeScript

[English](./typescript-migration.md) | **Tiếng Việt**

Tài liệu này giải thích cách repository được chuyển từ JavaScript CommonJS
thuần sang TypeScript, cách mã nguồn TypeScript đi tới runtime Electron, và
cách hoàn tất migration: biến mọi file `.ts` thành module có type thật trong
khi `typecheck`, `lint`, `format:check` và toàn bộ test vẫn xanh.

Checklist đi kèm là [`TS-TODO.md`](../../TS-TODO.md). Tài liệu này và
`TS-TODO.md` là tạm thời, sẽ bị xoá khi migration hoàn tất.

## Trạng thái hiện tại

Repository đang ở **giai đoạn skeleton**: mọi file nguồn đã là `.ts`, nhưng phần
lớn vẫn còn `// @ts-nocheck`.

| Chỉ số                          | Giá trị                              |
| :------------------------------ | :----------------------------------- |
| File nguồn TypeScript           | 178 file                             |
| File runtime emit               | 177 JS trong `build/`                |
| File còn `// @ts-nocheck`       | 75                                   |
| `// @ts-expect-error`           | 0                                    |
| `any` tường minh                | 0 (kết quả grep duy nhất là comment) |
| Test                            | 434 pass, 0 fail                     |
| `typecheck` / `lint` / `format` | đều pass (`strict: false`)           |
| Runtime đích                    | Electron 43, Node 22.18+             |

Đừng hiểu "typecheck pass" là "code đã có type": với `strict: false` và
`@ts-nocheck`, phần lớn file chỉ được kiểm tra cú pháp. Từ Wave 2 trở đi, nợ này
bị xoá dần theo từng file.

## Vì sao có cây `build/` mirror

Electron không chạy được TypeScript. Migration giữ TypeScript là nguồn duy nhất
và emit ra cây JavaScript 1:1:

```text
main.ts, plugins/**, scripts/**, native/**, extensions/**, benchmarks/**, tests/**
        │
        │  npm run ts:build
        ▼
build/main.js, build/plugins/**, build/scripts/**, build/native/**, ...
        │
        ├── npm start / npm test / các script trong package.json
        └── electron-builder files / extraFiles / asarUnpack
```

- `tools/ts-build.ts` duyệt các root trên, transpile từng `.ts` bằng
  `oxc-transform` (bỏ type, `sourceType: 'commonjs'`, target ES2022) và ghi
  `build/<đường dẫn tương ứng>.js`.
- Asset tĩnh cần ship được copy cạnh file emit. Allowlist nằm trong
  `tools/ts-build.ts`: `plugins`, `native/engines/zcall`,
  `native/addons/zfile`, `extensions`, `tests`. Source Rust, metadata Cargo,
  `target/`, `audio/` và cache Python được bỏ qua có chủ đích.
- `build/` là thư mục sinh ra và bị git-ignore. **Không bao giờ sửa file trong
  `build/`.**

Entry Electron là `build/main.js` (`package.json#main`). Test, benchmark, script
build và các hook pre/post đều trỏ vào `build/`.

## Bộ công cụ

| Công cụ              | Phiên bản | Công dụng trong repo                                                                 |
| :------------------- | :-------- | :----------------------------------------------------------------------------------- |
| `typescript` (`tsc`) | 7.0.2     | Type-check `tsconfig.json`; chỉ compile `tools/` qua `tsconfig.tools.json`           |
| `oxc-transform`      | 0.161.0   | Transpile TypeScript → CommonJS từng file cho mirror `build/`; bỏ type, không bundle |
| `oxlint`             | 1.96.0    | Lint correctness cho JS/TS (category `correctness` là error)                         |
| `oxfmt`              | 0.81.0    | Format code + Markdown (`tabWidth: 4`, `singleQuote`, `printWidth: 100`)             |
| `node --test`        | Node 22+  | Test runner; chạy test đã compile trong `build/tests`                                |
| `electron-builder`   | 26.x      | Đóng gói `build/main.js`, `build/plugins/**` và extra files vào AppImage             |
| `@electron/asar`     | 4.x       | Kiểm tra nội dung package (`npx asar list`)                                          |

Có hai config là cố ý:

- `tsconfig.json` — **chỉ check** (`noEmit`). Include mọi cây nguồn, dùng
  `module: nodenext`, `moduleDetection: force`, `strict: false` và
  `erasableSyntaxOnly: true`.
- `tsconfig.tools.json` — compiler bootstrap chỉ emit `tools/**` vào
  `build/tools`, để `tools/ts-build.ts` chạy được trước khi emit phần còn lại.

`erasableSyntaxOnly: true` là ràng buộc cứng: TypeScript chỉ được dùng cú pháp
biến mất khi transpile. **Không dùng `enum`, `namespace`, parameter property
(`constructor(private x)`), hay `import =`.** Dùng object `const` + union type
thay thế.

## Các lệnh

| Lệnh                                  | Tác dụng                                                                                     |
| :------------------------------------ | :------------------------------------------------------------------------------------------- |
| `npm run ts:build`                    | Compile `tools/`, sau đó emit toàn bộ mirror `build/` và copy asset tĩnh                     |
| `npm run typecheck`                   | `tsc -p tsconfig.json` — type-check toàn bộ, không emit                                      |
| `npm run lint`                        | `oxlint` toàn repo                                                                           |
| `npm run format`                      | `oxfmt` cho `**/*.{ts,tsx,js,jsx,mjs,cjs,md}` (không đụng JSON/YAML/HTML/CSS)                |
| `npm run format:check`                | Kiểm tra format, CI dùng lệnh này                                                            |
| `npm test`                            | Chạy `pretest` (`ts:build`) rồi `node --test 'build/tests/**/*.test.js'`                     |
| `npm run start`                       | `prestart`: build + preflight app; sau đó `electron .` (entry `build/main.js`)               |
| `npm run build`                       | `prebuild`: build + preflight app; sau đó build AppImage Phase 1/Phase 2                     |
| `npm run prepare-app`                 | Extract Zalo, build native addon, apply toàn bộ platform patch (cần cho checkout mới)        |
| `npm run apply-patches`               | Chỉ apply lại platform patch vào `app/`                                                      |
| `npm run prepare-zadark`              | Build asset ZaDark                                                                           |
| `npm run build:native`                | Build native addon/engine                                                                    |
| `npm run main`                        | Pipeline cũ all-in-one: `SETUP=true BUILD=true` (`main:setup` / `main:build` cho từng phase) |
| `node build/scripts/preflight-app.js` | Kiểm tra/patch `app/` trước khi chạy Electron; được `prestart`/`build` gọi tự động           |
| `npx asar list <archive>`             | Xem thực tế đã đóng gói những gì                                                             |

Chưa có script `typecheck:strict`. Wave 2 sẽ thêm nó cùng
`tsconfig.strict.json` (xem bên dưới).

## Quy tắc đường dẫn (đọc trước khi đổi bất kỳ `__dirname` nào)

Việc chuyển từ `repo/foo.js` sang `repo/build/foo.js` làm thay đổi mọi đường dẫn
tương đối.

- Không hard-code `__dirname/..`. Import path từ
  [`scripts/utils/paths.ts`](../../scripts/utils/paths.ts):
  `ROOT`, `BUILD_DIR`, `SCRIPTS_DIR`, `PATCHES_DIR`, `BUILDER_SCRIPT`,
  `APP_DIR`, `APP_MAIN_DIST`, `PLUGINS_DIR`, `ZCALL_DIR`, `DIST_DIR`,
  `TEMP_DIR`.
- Asset của source tree (Zalo extract, `target/` native, vendor) resolve từ
  `ROOT`, không phải từ `build/`.
- File runtime ship (`main.ts`, `plugins/**`) resolve sibling qua `__dirname`
  bên trong `build/`; layout mirror giữ nguyên nên require sibling vẫn chạy.
- Code trong `build/` cần lên repo root thì dùng thêm một `..`, tốt nhất dùng
  `ROOT`/`BUILD_DIR`.
- Code packaged phải xử lý hai layout:
    - dev: `__dirname` là `repo/build/...`, `app/` là `repo/app`;
    - packaged: `app/` là `dirname(process.execPath)/app`, asset plugin nằm dưới
      `resources/app.asar/build/plugins`.
      `main.ts` và `paths.ts` đã có cả hai nhánh; giữ nguyên chúng.
- Test: dùng `ROOT` từ `scripts/utils/paths.ts` cho đường dẫn repo, không dùng
  `path.join(__dirname, '..')` (trỏ vào `build/`, không phải repo).

## Quy tắc cứng

1. **TypeScript là nguồn duy nhất.** Code mới phải là `.ts`. Không thêm `.js`
   mới (trừ output sinh ra và bị ignore). Không sửa `build/`.
2. **Không thêm `// @ts-nocheck`.** 75 file hiện có là nợ được liệt kê trong
   `TS-TODO.md`; allowlist chỉ được thu hẹp.
3. **Cấm `any` tường minh từ Wave 2.** Dùng `unknown` ở biên (payload IPC, JSON,
   kết quả native addon) rồi narrow trước khi dùng. Nếu buộc phải có escape
   hatch thật, ghi lý do ngay cạnh dòng và thêm mục vào `TS-TODO.md`; không rải
   `any` âm thầm.
4. **Cấm `@ts-ignore`.** `@ts-expect-error` chỉ được dùng kèm lý do và mục TODO;
   hiện tại con số là 0.
5. **Không làm yếu toolchain.** Không nới `tsconfig.json`, không tắt
   `erasableSyntaxOnly`, không thêm hack `skipLibCheck`, không exclude thư mục
   để CI xanh.
6. **Giữ nguyên hình dạng runtime.** Giữ `require`/`module.exports` CommonJS,
   tên export, arity function, `this` binding, hành vi sync/async. Đây không phải
   cuộc rewrite sang ESM.
7. **Không `enum`/`namespace`/parameter property** vì `erasableSyntaxOnly`.
8. **Renderer classic script phải giữ classic.** Các file này được inject bằng
   `executeJavaScript`, dựa vào IIFE + `window`; không thêm `require`/
   `module.exports` top-level, không chuyển thành module:
   `plugins/recalled-messages/renderer.ts`,
   `plugins/screenshot/ui/screencap.ts`,
   `plugins/zcall/ui/{call,assets,i18n,incoming}.ts`,
   `plugins/language-core/renderer.ts`, `plugins/offline/renderer.ts`,
   `plugins/zadark/renderer.ts`, `extensions/zalo-for-linux/content.ts`.
9. **Phạm vi format.** `npm run format` chỉ đụng code và Markdown. Không format
   JSON/YAML/TOML/HTML/CSS; `package.json` và lockfile bị ignore.
10. **Test không được assert theo format.** Khi test đọc source `.ts` và match
    text, dùng regex chịu whitespace (`\s*`, `[\s\S]*?`) và đọc file nguồn,
    không đọc file emit. Code cần chạy thì lấy từ `build/**/*.js`.

## Quy trình hằng ngày

```bash
# một lần cho mỗi checkout
npm ci
npm run prepare-app        # extract + native + patch (cần trước lần start/build đầu)

# sau mỗi thay đổi
npm run ts:build
npm run typecheck
npm run lint
npm run format:check
npm test
```

`npm start` và `npm run build` chạy `scripts/preflight-app.ts` trước. Nó kiểm
tra `app/main-dist/main.js` có hai marker:

- Linux codesign guard do `patch-linux-guards` ghi
  (`if("darwin"!==process.platform){this.isAppSigned=!1;return!1;}`);
- marker native-call `ZCALL_ENGINE_JS`.

Nếu thiếu marker, preflight chạy `apply-patches`. Nếu patch không hoàn tất (ví
dụ thiếu native binary hoặc payload OCR Windows), nó thoát với
`Run "npm run prepare-app" and retry.` Không bao giờ chạy/đóng gói `app/` chưa
patch: Zalo sẽ gọi `codesign` trên Linux và login treo.

## Chuyển một file (công thức)

Trước khi sửa:

1. Đọc toàn bộ file và liệt kê: loại module (CommonJS hay classic renderer),
   tên export, global được dùng, `require(...)` động, `vm`/`eval`/
   `new Function`, Electron API, native addon, file đọc từ đĩa, timer, cách dùng
   `this`.
2. Tìm mọi caller (`grep`, `lsp references`), test liên quan, và patch script
   match text trong source. Assertion theo text sẽ vỡ khi đổi format code; cập
   nhật sang pattern chịu whitespace.
3. Ghi baseline: `npm run ts:build`,
   `node --test build/tests/<related>.test.js`, `npm run typecheck`.

Trong khi sửa:

1. Xoá `// @ts-nocheck` của file.
2. Thêm type cho tham số và return. Inline type import là erasable và an toàn
   trong file CommonJS, ví dụ `import('electron').App`,
   `import('electron').IpcMain`, `import('electron').BrowserWindow`.
3. Type dữ liệu ngoài ở biên: định nghĩa interface, validate hoặc narrow rồi
   mới dùng. Ưu tiên `unknown` thay vì `any` cho IPC/JSON/kết quả native.
4. Type cấu trúc dùng chung trong `types/*.d.ts` mới khi nhiều module cần; không
   import `.d.ts` lúc runtime.
5. Xoá JSDoc tag trùng với type TS; giữ comment giải thích.
6. Giữ nguyên `module.exports` và chữ ký function. Không đổi tên export trong
   thay đổi chỉ để type.
7. Nếu file nhỏ và tự chứa, có thể làm strict-ready luôn; nếu không, để strict
   rollout cho `tsconfig.strict.json`.

Sau khi sửa:

```bash
npm run ts:build
npm run typecheck
npm run lint
npm run format:check
node --test build/tests/<related>.test.js
```

Sau đó tick đúng file trong `TS-TODO.md`. Không tick cả thư mục khi còn file
mang `@ts-nocheck`.

## Rollout strict

Bật `strict` theo từng thư mục, không bật toàn cục một lần. Bắt đầu bằng
`tsconfig.strict.json`:

```json
{
    "extends": "./tsconfig.json",
    "compilerOptions": {
        "strict": true
    },
    "include": ["scripts/utils/**/*.ts", "tools/**/*.ts"]
}
```

và script:

```json
"typecheck:strict": "tsc -p tsconfig.strict.json"
```

Sau đó:

1. Thêm từng thư mục một vào `include`.
2. Sửa lỗi mà không làm yếu strict (`any`, non-null assertion, hay cast chỉ để
   compiler im lặng đều không phải fix).
3. Chạy test của thư mục và full suite.
4. Ghi tiến độ vào `TS-TODO.md`.

Khi mọi thư mục pass strict, chuyển `"strict": true` vào `tsconfig.json`, xoá
`tsconfig.strict.json` và `typecheck:strict`, rồi thêm rule cấm `any` vào
`.oxlintrc.json`:

```json
"rules": { "typescript/no-explicit-any": "error" }
```

## Checklist nghiên cứu trước mỗi wave sau

Làm trước khi type một thư mục; việc này tránh vỡ runtime bất ngờ.

1. **Inventory.** Liệt kê file, trạng thái `@ts-nocheck`, symbol export, và test
   có đọc file dưới dạng text hay không.
2. **Biên runtime.** Xác định Electron API, tên IPC channel, entry native addon,
   file JSON, payload mạng. Viết interface trước khi chuyển call site.
3. **Code động.** Tìm `vm`, `eval`, `new Function`, `require(biến)`,
   `Module._load`; chúng cần type rõ hoặc escape hatch có ghi chú.
4. **Kiểm tra classic renderer.** Xác nhận file có nằm trong danh sách script
   classic được inject ở trên hay không.
5. **Coupling với patch.** Tìm trong `scripts/patches/**` pattern string nhắm vào
   file; đổi hình dạng code có thể làm patch hết match.
6. **Thử strict.** Chạy `npx tsc --strict --noEmit` trên thư mục (hoặc strict
   config include nó) và đếm lỗi; chia nhỏ nếu số lỗi lớn.
7. **Độ phủ test.** Chạy test của thư mục; chỉ thêm test khi hành vi chưa được
   phủ (không thêm test wiring/tautology).
8. **Kế hoạch rollback.** Mỗi thư mục một PR/commit để revert regression mà
   không đụng module khác.

## Xử lý sự cố

| Triệu chứng                                              | Nguyên nhân / cách sửa                                                                                       |
| :------------------------------------------------------- | :----------------------------------------------------------------------------------------------------------- |
| Test fail `Cannot find module '../build/...'`            | Test đã compile vào `build/tests`; source repo truy cập bằng `../scripts/...` (Node 22.18+ strip TS).        |
| Runtime không tìm thấy file                              | Sai số `..` sau khi vào `build/`; dùng `ROOT`/`BUILD_DIR` từ `paths.ts`.                                     |
| Test assert text fail sau format                         | Assertion encode khoảng trắng/nháy; dùng `\s*` / `[\s\S]*?`, đọc source `.ts` qua `ROOT`.                    |
| `npm start` thoát ngay                                   | Instance Zalo khác giữ single-instance lock, hoặc preflight abort; đọc lỗi preflight.                        |
| Login quay vòng, stderr có `spawn codesign ENOENT`       | `app/` chưa patch. Chạy `node build/scripts/preflight-app.js`, hoặc `npm run prepare-app` nếu thiếu cây app. |
| `ZALO_WIN_VERSION is required; run prepare-app.js first` | Payload OCR plugin thiếu trong `temp/`; chạy `npm run prepare-app` (hoặc set version có sẵn trong `temp/`).  |
| Pipeline patch hết RAM                                   | `apply-patches` đã memory-bounded; đóng bớt Electron/Node khác rồi chạy lại.                                 |
| Asset mới không có trong AppImage                        | Thêm vào allowlist static-copy trong `tools/ts-build.ts`, rồi `build.files`/`extraFiles` nếu cần ship.       |
| `oxfmt` format cả YAML/JSON không mong muốn              | Chạy `npm run format` (chỉ code + Markdown), không chạy `npx oxfmt` trần.                                    |
| CI fail chỉ ở Node                                       | CI dùng Node 22 mới nhất; test dựa vào native TS stripping (22.18+). Dùng Node local tương ứng.              |

## Ghi chú tài liệu tạm thời

Tài liệu này, bản tiếng Việt, và `TS-TODO.md` là **tạm thời**. Khi
`TS-TODO.md` được tick hết và các gate cuối pass, xoá:

- `docs/dev/typescript-migration.md`
- `docs/dev/typescript-migration.vi.md`
- `TS-TODO.md`
- link tới chúng trong README/docs

Chỉ khi đó repository mới thật sự "toàn TypeScript, không còn nợ migration".
