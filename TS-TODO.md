# TS migration TODO

> **TẠM THỜI.** Xoá file này cùng `docs/dev/typescript-migration*.md` sau khi
> migration hoàn tất và các gate cuối pass. Hướng dẫn đầy đủ:
> [`docs/dev/typescript-migration.md`](./docs/dev/typescript-migration.md) /
> [`docs/dev/typescript-migration.vi.md`](./docs/dev/typescript-migration.vi.md).

Checklist thực thi migration TypeScript. Tick `[ ]` → `[x]` ngay khi mục đó xong;
không tick gộp khi còn file con chưa đạt.

## Cách dùng checklist

- Một thư mục = một PR/commit nhỏ. Không trộn nhiều thư mục trong một PR.
- Một file chỉ được tick khi: đã xoá `// @ts-nocheck`, đã type tham số/return và
  biên dữ liệu ngoài, `npm run typecheck` + test liên quan pass.
- Một mục "thư mục strict" chỉ tick khi thư mục đã nằm trong
  `tsconfig.strict.json` và `npm run typecheck:strict` pass.
- Không thêm `@ts-nocheck`, `any`, `@ts-ignore` mới.
- Sau mỗi file/thư mục chạy:

    ```bash
    npm run ts:build
    npm run typecheck
    npm run lint
    npm run format:check
    node --test build/tests/<related>.test.js
    ```

- Danh sách file còn nợ (nguồn sự thật):

    ```bash
    grep -rl '@ts-nocheck' --include='*.ts' \
      main.ts plugins scripts native extensions benchmarks tests tools | sort
    ```

## Trạng thái hiện tại

| Chỉ số                 | Giá trị                                   |
| :--------------------- | :---------------------------------------- |
| File `.ts`             | 178                                       |
| File emit `build/`     | 177 JS + 35 static file                   |
| File còn `@ts-nocheck` | 75                                        |
| `@ts-expect-error`     | 0                                         |
| `any` tường minh       | 0                                         |
| Test                   | 434 pass                                  |
| Gate                   | typecheck/lint/format:check/test đều pass |
| `strict`               | `false` toàn cục                          |

## Wave 0 — Toolchain & pipeline (xong)

- [x] `typescript@7.0.2`, `@types/node`, `oxc-transform`, `oxlint`, `oxfmt`
- [x] `tsconfig.json` (check-only, `strict:false`, `erasableSyntaxOnly:true`)
- [x] `tsconfig.tools.json` (bootstrap `tools/` → `build/tools`)
- [x] `.oxlintrc.json`, `.oxfmtrc.json` (format code + Markdown)
- [x] `tools/ts-build.ts`: emit mirror + static copy (allowlist `plugins`,
      `native/engines/zcall`, `native/addons/zfile`, `extensions`, `tests`)
- [x] `package.json`: `main`, scripts, pre-hooks, `build.files/extraFiles/asarUnpack`
- [x] `scripts/preflight-app.ts`: patch `app/` thô trước khi start/build

## Wave 1 — Skeleton (xong)

- [x] Rename L1: `scripts/**`, `native/builder`, `benchmarks`, `tests` → `.ts`
- [x] Rename L2: `plugins/**`, `native/engines/zcall/**`, `zfile-linux`,
      `extensions/content` → `.ts`
- [x] Rename L3: `main.js` → `main.ts`
- [x] Path fixes: `paths.ts`, `main.ts`, plugins, zcall engine, `patch-zfile`
- [x] Path fixes: test files (ROOT, spawn `build/`, text-vs-vm)
- [x] Path fixes: GitHub workflows + `build-stage2.sh` + `build-commit`
- [x] `npm run ts:build` emit toàn cây; `npm test` 434 pass; lint/format pass
- [x] Packaging smoke: asar có `build/`, không có `.ts`; engine đủ file

## Wave 2 — Nghiên cứu & safety net (làm trước khi type)

Mục tiêu: biết chính xác cái gì có thể vỡ trước khi sửa type.

- [ ] 2.1 Tái tạo danh sách nợ, lưu vào PR description (75 file hiện tại)
- [ ] 2.2 Tạo `tsconfig.strict.json` (`extends`, `strict:true`, include
      `tools/**`, `scripts/utils/**`) + script `typecheck:strict`
- [ ] 2.3 Quyết định nơi đặt shared type: `types/*.d.ts` (chỉ type, không import
      runtime); ghi lại quy ước trong PR đầu tiên
- [ ] 2.4 Vẽ module graph cho `scripts/utils` → `scripts` → `plugins` → engine;
      xác định module nào load runtime, module nào chỉ build-time
- [ ] 2.5 Inventory code động: `vm`, `eval`, `new Function`,
      `require(biến)`, `Module._load`, JSON `require` (ghi file:dòng)
- [ ] 2.6 Inventory Electron API dùng trong `main.ts` + `plugins/**`
      (`app`, `BrowserWindow`, `ipcMain`, `Tray`, `dialog`, `nativeImage`,
      `webContents.executeJavaScript`, `session`)
- [ ] 2.7 Inventory native addon boundary: zfile, zimage, zjxl, zlang,
      db-cross-v4, os-sys-info, zcall engine (input/output thực tế)
- [ ] 2.8 Xác nhận danh sách classic renderer vẫn đúng 9 file + `extensions/content`
- [ ] 2.9 Scan `scripts/patches/**` tìm pattern string trỏ vào source sắp sửa;
      ghi các cặp (patch : source : pattern) có rủi ro
- [ ] 2.10 Scan test đọc source dạng text; ghi lại những assertion cần regex
      `\s*`/`[\s\S]*?` trước khi format lại code
- [ ] 2.11 Chạy thử strict từng thư mục, ghi số lỗi baseline vào PR
      (`npx tsc --strict --noEmit` hoặc strict config)

## Wave 3 — Type + strict theo thư mục

Thứ tự bắt buộc: utils/build tools trước, runtime plugins sau, test cuối.

### 3.1 Tools & preflight

- [x] `tools/ts-build.ts` (đã type)
- [x] `scripts/preflight-app.ts` (đã type)
- [ ] 3.1.0 Research: xác nhận `include` strict cho `tools/**` không kéo
      `build/`; chạy `typecheck:strict`

### 3.2 `scripts/utils/` (8 file)

- [ ] 3.2.0 Research: `logger` được mọi script dùng; `paths` là nguồn path duy
      nhất; `patch-groups`/`patch-pipeline`/`patch-worker` chạy child process
- [ ] `scripts/utils/logger.ts`
- [ ] `scripts/utils/paths.ts`
- [ ] `scripts/utils/build-commit.ts`
- [ ] `scripts/utils/generate-release-notes.ts`
- [ ] `scripts/utils/ast-transform.ts` (ast-grep node types)
- [ ] `scripts/utils/patch-pipeline.ts`
- [ ] `scripts/utils/patch-groups.ts`
- [ ] `scripts/utils/patch-worker.ts`
- [ ] 3.2.9 Thư mục `scripts/utils` pass `typecheck:strict`

### 3.3 Native builder

- [ ] 3.3.0 Research: đọc `native/builder.ts`, xác định contract với
      `native/addons/**/build.*`, biến môi trường, output path
- [ ] `native/builder.ts`
- [ ] 3.3.9 `native/builder.ts` pass strict (include file vào strict config)

### 3.4 `scripts/` (top-level, 17 file)

- [ ] 3.4.0 Research: pipeline `main`/`prepare-app`/`extract`/`download` dùng
      env + spawn; ghi rõ input/output từng script
- [ ] `scripts/main.ts`
- [ ] `scripts/prepare-app.ts`
- [ ] `scripts/extract.ts`
- [ ] `scripts/download.ts`
- [ ] `scripts/apply-patches.ts`
- [ ] `scripts/build.ts`
- [ ] `scripts/build-native.ts`
- [ ] `scripts/prepare-zadark.ts`
- [ ] `scripts/integrate-zadark.ts`
- [ ] `scripts/check-versions.ts`
- [ ] `scripts/clean-unused.ts`
- [ ] `scripts/ensure-desktop-schemes.ts`
- [ ] `scripts/extract-screenshot-assets.ts`
- [ ] `scripts/extract-zcall-assets.ts`
- [ ] `scripts/trim-appdir.ts`
- [ ] 3.4.9 `scripts/*.ts` (top-level) pass strict

### 3.5 `scripts/patches/` (39 file, chia theo nhóm)

- [ ] 3.5.0 Research: mỗi patch là transform trên bundle Zalo; xác định kiểu
      input `{ content, root }`, kiểu trả về, patch nào text-only
- [ ] 3.5.1 Window/titlebar: `patch-titlebar-linux`, `patch-titlebar-linux-css`,
      `patch-wco-react`, `patch-app-lock-titlebar`
- [ ] 3.5.2 Language: `patch-zalo-language-bridge`, `patch-zalo-language-transport`,
      `patch-zlang`, `patch-zadark-translate`
- [ ] 3.5.3 Media/native: `patch-zcall-native`, `patch-zcall-callgate`,
      `patch-zfile`, `patch-zimage`, `patch-zjxl`, `patch-mp4thumb`
- [ ] 3.5.4 Storage/db: `patch-sqlite3`, `patch-db-cross-v4`,
      `patch-file-utilities`, `patch-file-utils`, `patch-disk-space`,
      `patch-v8-profiles`
- [ ] 3.5.5 Network/offline: `patch-network-and-sync-fix`,
      `patch-offline-startup`, `patch-call-signal-fix`
- [ ] 3.5.6 Platform/UX: `patch-linux-guards`, `patch-shell-open-linux`,
      `patch-xdg-user-dirs`, `patch-flatpak-file-transfer`, `patch-devtools`,
      `patch-auto-launch`, `patch-quit-no-show`, `patch-notification-badge`,
      `patch-auto-theme`, `patch-zadark-keep`, `patch-pasting-img`
- [ ] 3.5.7 OCR/registry: `patch-zocr-pc-dist`, `patch-zocr-runtime`,
      `patch-plugin-component-registry`, `patch-zwalker`
- [ ] 3.5.8 Research: kiểm tra chữ ký `main(options)` của từng patch khớp
      caller trong `patch-groups`/`apply-patches` (không đổi runtime)
- [ ] 3.5.9 `scripts/patches/**` pass strict

### 3.6 `plugins/` (37 file)

- [ ] 3.6.0 Research: mỗi plugin export `register(context)`; xác định context
      field thực dùng; liệt kê IPC channel + payload; liệt kê script classic
- [ ] 3.6.1 Core: `plugins/index.ts`, `plugins/deep-link/index.ts`
- [ ] 3.6.2 Tray/menu: `tray-menu/index.ts`, `tray-host/index.ts`,
      `tray-badge/{index,badge-icon}.ts`, `launcher-badge/index.ts`
- [ ] 3.6.3 Window/state: `start-hidden/index.ts`, `window-state/index.ts`,
      `shell-open/index.ts`
- [ ] 3.6.4 Advanced Settings: `advanced-settings/{index,inject-menu,store}.ts`
- [ ] 3.6.5 Language Core: `language-core/{index,main-transport,renderer}.ts`
- [ ] 3.6.6 Offline: `offline/{index,renderer,store}.ts`
- [ ] 3.6.7 Userscripts: `userscripts/index.ts`
- [ ] 3.6.8 Screenshot: `screenshot/{index,capture}.ts`,
      `screenshot/ui/{preload,screencap}.ts`
- [ ] 3.6.9 Dev mode / recalled / zadark: `dev-mode/index.ts`,
      `recalled-messages/{index,log,renderer}.ts`,
      `zadark/{index,renderer}.ts`
- [ ] 3.6.10 ZCall: `zcall/{index,incoming,window}.ts`,
      `zcall/ui/{assets,call,i18n,incoming}.ts`
- [ ] 3.6.11 Research: xác nhận 8 file renderer classic không bị biến thành
      module; chạy test plugin tương ứng
- [ ] 3.6.12 `plugins/**` pass strict

### 3.7 Native engines & addons

- [ ] 3.7.0 Research: protocol engine ↔ main (`update`, `init`, `updateLocal`,
      socket payload); đọc `zcall-native.ts` và `engine-core.ts` trước
- [ ] `native/engines/zcall/native-engine/zcall-native.ts`
- [ ] `native/engines/zcall/native-engine/engine-core.ts`
- [ ] `native/engines/zcall/native-engine/call-window.ts`
- [ ] `native/engines/zcall/native-engine/ui-client.ts`
- [ ] `native/engines/zcall/native-engine/rtp.ts`
- [ ] `native/engines/zcall/native-engine/rtcp.ts`
- [ ] `native/engines/zcall/native-engine/send-rate.ts`
- [ ] `native/engines/zcall/native-engine/srtp-aes.ts`
- [ ] `native/engines/zcall/native-engine/zrtp-packet.ts`
- [ ] `native/engines/zcall/native-engine/video.ts`
- [ ] `native/engines/zcall/native-engine/backends/stub.ts`
- [ ] `native/engines/zcall/native-engine/backends/zrtc-media.ts`
- [ ] `native/engines/zcall/tools/lib/callv2-crypto.ts`
- [ ] `native/addons/zfile/zfile-linux.ts`
- [ ] 3.7.9 `native/**` pass strict (trừ binding sinh tự động nếu có)

### 3.8 Extensions & benchmarks

- [ ] 3.8.0 Research: `extensions/content.ts` là classic script; benchmark đo
      patch pipeline, giữ CLI output
- [ ] `extensions/zalo-for-linux/content.ts`
- [ ] `benchmarks/bench-all.ts`
- [ ] `benchmarks/bench-patches-real.ts`
- [ ] 3.8.9 `extensions` + `benchmarks` pass strict

### 3.9 Tests (57 file)

- [ ] 3.9.0 Research: phân loại test đọc source text vs chạy `build/**/*.js`;
      test nào dùng `vm`/spawn; test nào đọc fixture
- [ ] 3.9.1 Language/offline: `language-core`, `language-patches`,
      `offline`, `plugin-language-integration`, `recalled-messages-language`
- [ ] 3.9.2 Patches A: `patch-app-lock-titlebar`, `patch-auto-launch`,
      `patch-linux-guards`, `patch-network-and-sync`, `patch-offline-startup`,
      `patch-pasting-img`, `patch-pipeline`
- [ ] 3.9.3 Patches B: `patch-quit-no-show`, `patch-runtime-26-11-20`,
      `patch-titlebar-linux-css`, `patch-titlebar-linux`, `patch-wco-react`,
      `patch-xdg-user-dirs`, `patch-zadark-translate`, `patch-zcall-callgate`
- [ ] 3.9.4 Plugins: `plugins-badge-icon`, `plugins-dev-mode`,
      `plugins-orchestrator`, `plugins-recalled-messages`,
      `plugins-screenshot`, `plugins-shell-open`, `plugins-stores`,
      `plugins-zadark-flatpak`, `advanced-settings-native-runtime`,
      `advanced-settings-react-behavior`
- [ ] 3.9.5 Scripts/build: `scripts-build-native`, `scripts-clean-unused`,
      `scripts-decouple-pipeline`, `scripts-ensure-desktop-schemes`,
      `scripts-patches`, `scripts-paths`, `scripts-trim-appdir`,
      `generate-release-notes`, `runtime-compatibility`, `preflight-app`
- [ ] 3.9.6 ZCall: `zcall-audio`, `zcall-crypto-srtp`, `zcall-group-audio-twcc`,
      `zcall-group-members`, `zcall-ring-ping`, `zcall-rtp-rate`,
      `zcall-srtp-noseq`, `zcall-status-codes`, `zcall-ui-place-self`,
      `zcall-zrtp-packet`
- [ ] 3.9.7 Native addons: `db-cross-v4-addon`, `zfile-addon`,
      `zimage-addon`, `zjxl-addon`, `zlang-addon`, `os-sys-info-addon`,
      `v8-profiles-mock`
- [ ] 3.9.8 `tests/**` pass strict

## Wave 4 — JSDoc → TypeScript

- [ ] 4.1 Liệt kê JSDoc còn chứa `@param`, `@returns`, `@type` trùng type TS
- [ ] 4.2 Xoá tag trùng, giữ prose giải thích
- [ ] 4.3 Thay `@typedef`/`@property` bằng `interface`/`type` nếu file đã typed
- [ ] 4.4 Không đổi hành vi; gate + test sau mỗi nhóm file

## Wave 5 — Global strict & enforce

- [ ] 5.1 `tsconfig.strict.json` include toàn bộ cây; 0 lỗi
- [ ] 5.2 Chuyển `"strict": true` vào `tsconfig.json`; xoá
      `tsconfig.strict.json` + script `typecheck:strict`
- [ ] 5.3 `.oxlintrc.json` thêm
      `"rules": { "typescript/no-explicit-any": "error" }`
- [ ] 5.4 Thêm CI guard chặn `@ts-nocheck` mới (script nhỏ đếm file; allowlist
      rỗng sau khi xong)
- [ ] 5.5 Xác nhận `@ts-expect-error` = 0; nếu còn, xoá hết kèm TODO tương ứng
- [ ] 5.6 `grep -rl '@ts-nocheck'` trả rỗng

## Wave 6 — Kiểm chứng cuối & dọn tài liệu

- [ ] 6.1 `npm run ts:build` — 177 JS + 35 static; không có `.ts` trong `build/`
- [ ] 6.2 `npm run typecheck` — 0 lỗi (strict)
- [ ] 6.3 `npm run lint` — 0 error (gồm `no-explicit-any`)
- [ ] 6.4 `npm run format:check` — pass
- [ ] 6.5 `npm test` — toàn bộ pass
- [ ] 6.6 `npm run build` — build cả Original + ZaDark; chạy thử AppImage,
      `npx asar list` không có `.ts`, engine đủ file
- [ ] 6.7 `npm start` — login vào được, không có `spawn codesign ENOENT`
- [ ] 6.8 Xoá `TS-TODO.md`, `docs/dev/typescript-migration.md`,
      `docs/dev/typescript-migration.vi.md`, và link trong README/docs
- [ ] 6.9 Thông báo migration hoàn tất trong PR cuối
