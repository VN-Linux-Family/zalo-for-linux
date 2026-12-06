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
| File `.ts`             | 162                                       |
| File emit `build/`     | 161 JS + 27 static file                   |
| File còn `@ts-nocheck` | 68                                        |
| `@ts-expect-error`     | 0                                         |
| `any` tường minh       | 0                                         |
| Test                   | 414 pass                                  |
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

- [x] 2.1 Tái tạo danh sách nợ (68 file tại 2026-12-07; chạy lại lệnh ở
      "Cách dùng checklist" sau mỗi upstream merge)
- [x] 2.2 Tạo `tsconfig.strict.json` (`extends`, `strict:true`, ban đầu include
      `tools/**` + `scripts/preflight-app.ts`) + script `typecheck:strict`;
      pass với 2 file này
- [x] 2.3 Quy ước shared type: `types/*.d.ts` (chỉ type, không import runtime);
      đã ghi trong migration guide. Chỉ tạo thư mục khi module đầu tiên cần.
- [x] 2.4 Module graph: runtime = `main.ts` → `plugins/index` (toàn bộ plugin),
      `plugins/{zcall,tray-host,tray-menu,deep-link,language-core/main-transport,shell-open}`,
      rồi `app/main-dist` qua `bootstrap()`; build-time = `scripts/main|prepare-app|build`
      → `scripts/utils` + `patches/*` + `native/builder` + `tools/ts-build`;
      tests import `scripts/*.ts` (Node strip TS) và đọc source plugin.
- [x] 2.5 Code động: `vm.Script/runInNewContext` ở patch-plugin-component-registry,
      patch-zalo-language-bridge/transport, patch-zcall-native và 7 test;
      `require(biến)` ở `main.ts:405` (bootstrap), `plugins/zadark` (main bundle),
      `scripts/utils/patch-worker` (module path), `native/builder` (package.json),
      `scripts/patches/patch-{zfile,v8-profiles,zlang,zwalker}`; không có
      `eval`/`Module._load`.
- [x] 2.6 Electron API: `main.ts` (app, BrowserWindow, Menu, Tray, ipcMain,
      nativeImage, screen, dialog, shell); plugins zcall (screen/BrowserWindow),
      zcall/ui, userscripts (dialog); patch scripts chỉ nhúng string Electron,
      không import runtime.
- [x] 2.7 Native boundary: `native/addons/zfile` require `zfile-native.node`;
      patch nhúng `.node` cho db-cross-v4, file-utils, mp4thumb, zjxl;
      zimage/zlang/os-sys-info dùng loader trong `app/native/nativelibs`;
      zcall/zcap là Rust, giao tiếp qua socket/protocol.
- [x] 2.8 Classic renderer đúng 8 file plugin: recalled-messages, zcall/ui
      (assets, call, i18n, incoming), language-core, offline, zadark; cộng
      `extensions/zalo-for-linux/content.ts`.
- [x] 2.9 Patch coupling: 12 patch nhúng global/string vào app:
      auto-launch, auto-theme, db-cross-v4, offline-startup, platform-id,
      plugin-component-registry, shell-open-linux, titlebar-linux,
      wco-react, zalo-language-transport, zcap-linux, zwalker; xem lại khi
      đổi interface plugin/global tương ứng.
- [x] 2.10 34 test đọc file qua `readFileSync`; nhóm chính: advanced-settings
      (2), language/offline (5), patch pipeline/titlebar (9), plugins/stores
      (5), zcall (8), addon/script (5). Khi sửa source phải giữ assertion
      whitespace-tolerant hoặc cập nhật regex.
- [x] 2.11 Strict baseline toàn cục: **749 lỗi**. Nặng nhất:
      `plugins/window-state` (55), `scripts/utils/patch-groups` (54),
      `plugins/advanced-settings/index` (43), `tests/patch-pipeline` (35),
      `main.ts` (34), `plugins/launcher-badge` (27),
      `scripts/utils/generate-release-notes` (22), `scripts/extract` (21).
      Chia nhỏ theo đúng thứ tự Wave 3; không bật strict toàn cục trước.

## Wave 3 — Type + strict theo thư mục

Thứ tự bắt buộc: utils/build tools trước, runtime plugins sau, test cuối.

### 3.1 Tools & preflight

- [x] `tools/ts-build.ts` (đã type)
- [x] `scripts/preflight-app.ts` (đã type)
- [x] 3.1.0 Research: xác nhận `include` strict cho `tools/**` không kéo
      `build/`; `typecheck:strict` pass cho tools + preflight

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

### 3.4 `scripts/` (top-level, 16 file)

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
- [ ] `scripts/extract-zcall-assets.ts`
- [ ] `scripts/extract-zcap-assets.ts`
- [ ] `scripts/trim-appdir.ts`
- [ ] 3.4.9 `scripts/*.ts` (top-level) pass strict

### 3.5 `scripts/patches/` (40 file, chia theo nhóm)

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
      `patch-xdg-user-dirs`, `patch-platform-id`, `patch-devtools`,
      `patch-auto-launch`, `patch-quit-no-show`, `patch-notification-badge`,
      `patch-auto-theme`, `patch-zadark-keep`, `patch-screenshot-mode-menu`,
      `patch-zcap-linux`
- [ ] 3.5.7 OCR/registry: `patch-zocr-pc-dist`, `patch-zocr-runtime`,
      `patch-plugin-component-registry`, `patch-zwalker`
- [ ] 3.5.8 Research: kiểm tra chữ ký `main(options)` của từng patch khớp
      caller trong `patch-groups`/`apply-patches` (không đổi runtime)
- [ ] 3.5.9 `scripts/patches/**` pass strict

### 3.6 `plugins/` (34 file)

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
- [ ] 3.6.8 Capture: `capture-delay/index.ts`
- [ ] 3.6.9 Dev mode / recalled / zadark: `dev-mode/index.ts`,
      `recalled-messages/{index,log,renderer}.ts`,
      `zadark/{index,renderer}.ts`
- [ ] 3.6.10 ZCall: `zcall/{index,incoming,window}.ts`,
      `zcall/ui/{assets,call,i18n,incoming}.ts`
- [ ] 3.6.11 Research: xác nhận 8 file renderer classic không bị biến thành
      module; chạy test plugin tương ứng
- [ ] 3.6.12 `plugins/**` pass strict

### 3.7 Native addons (TS)

ZCall và ZCap hiện là Rust (`native/engines/zcall`, `native/engines/zcap`,
`native/crates/pipewire-client`), không nằm trong phạm vi TypeScript. Chỉ còn
binding JS của addon nằm trong cây TS.

- [ ] 3.7.0 Research: hợp đồng JS ↔ native của `zfile-linux` (API, kiểu trả
      về, lỗi); xác nhận `native/engines/**` không còn file `.ts`
- [ ] `native/addons/zfile/zfile-linux.ts`
- [ ] 3.7.9 `native/addons/**` pass strict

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
      `patch-pipeline`, `patch-platform-id`, `patch-screenshot-mode-menu`
- [ ] 3.9.3 Patches B: `patch-quit-no-show`, `patch-runtime-26-11-20`,
      `patch-titlebar-linux-css`, `patch-titlebar-linux`, `patch-wco-react`,
      `patch-xdg-user-dirs`, `patch-zadark-translate`, `patch-zcall-callgate`,
      `patch-zcap-linux`
- [ ] 3.9.4 Plugins: `plugins-badge-icon`, `plugins-capture-delay`,
      `plugins-dev-mode`, `plugins-orchestrator`, `plugins-recalled-messages`,
      `plugins-shell-open`, `plugins-stores`, `plugins-zadark-flatpak`,
      `advanced-settings-native-runtime`, `advanced-settings-react-behavior`
- [ ] 3.9.5 Scripts/build: `scripts-build-native`, `scripts-clean-unused`,
      `scripts-decouple-pipeline`, `scripts-ensure-desktop-schemes`,
      `scripts-patches`, `scripts-paths`, `scripts-trim-appdir`,
      `generate-release-notes`, `runtime-compatibility`, `preflight-app`
- [ ] 3.9.6 ZCall: `zcall-audio`, `zcall-group-audio-twcc`,
      `zcall-group-members`, `zcall-srtp-noseq`, `zcall-status-codes`,
      `zcall-ui-place-self`, `zcall-unix-socket`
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
