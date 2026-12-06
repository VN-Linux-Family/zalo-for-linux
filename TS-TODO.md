# TS migration TODO

Checklist thực thi migration TypeScript. Khi xong mục nào đổi `[ ]` -> `[x]`.

## Wave 0 - Toolchain & pipeline

- [x] Cài `typescript@7.0.2`, `@types/node`, `oxc-transform`, `oxlint`, `oxfmt`
- [x] `tsconfig.json` (check-only) + `tsconfig.tools.json` (bootstrap)
- [x] `.oxlintrc.json` + `.oxfmtrc.json` (tabWidth 4, singleQuote)
- [x] `tools/ts-build.ts` emit mirror `build/` + static copy
- [x] `package.json`: main/scripts/pre-hooks/build.files/extraFiles/asarUnpack

## Wave 1 - Skeleton (đổi đuôi, chưa type)

- [x] Rename L1: `scripts/**`, `native/builder.js`, `benchmarks`, `tests` -> `.ts`
- [x] Rename L2 payload: `plugins/**`, `native/engines/zcall/**/*.js`, `zfile-linux.js`, `extensions/content.js` -> `.ts`
- [x] Rename L3: `main.js` -> `main.ts`
- [x] Path fixes: `scripts/utils/paths.ts` (ROOT/BUILD_DIR/SCRIPTS_DIR/PATCHES_DIR/BUILDER_SCRIPT/PLUGINS_DIR)
- [x] Path fixes: `main.ts`, `plugins/advanced-settings/{index,store}.ts`, `plugins/screenshot/index.ts`, `plugins/userscripts/index.ts`, `plugins/zcall/{index,window}.ts`, `zrtc-media.ts`, `patch-zfile.ts`
- [x] Path fixes: 57 test files (ROOT, spawn build paths, text-vs-vm rule)
- [x] Path fixes: GitHub workflows (check-versions, hashFiles, build-commit, release-notes)
- [x] Path fixes: `scripts/build-stage2.sh`, `scripts/utils/build-commit.ts` (BASE_DIR/exclude)
- [x] `npm run ts:build` emits toàn bộ cây (175 JS + 35 static)
- [x] `npm run typecheck` pass (strict:false)
- [x] `npm test` trên `build/tests` pass (430 test case sau migration, 0 fail)
- [x] `npm run format` + `npm run format:check` pass
- [x] `npm run lint` pass (0 error)
- [x] Packaging smoke: asar có `build/`, không có `.ts`; zcall engine đủ file
      (`electron-builder --dir --linux`: asar 1.3MB chứa `build/main.js` + `build/plugins/**`, 0 file `.ts`, `portal.py` trong asar.unpacked; `dist/linux-unpacked/zcall-native` require-resolve sạch + `tools/opus_play.py`; `dist/linux-unpacked/app/main-dist/main.js` có mặt)

## Wave 2 - Type thật

- [ ] Xoá `// @ts-nocheck` khỏi 75 file (danh sách tái tạo: `npm run typecheck 2>&1 | grep 'error TS' | sed 's/(.*//' | sort -u`)
- [ ] `scripts/utils` (logger/paths/ast-transform/patch-pipeline)
- [ ] `plugins` main-process APIs (electron types)
- [ ] `native/engines/zcall` protocol types
- [ ] `scripts/patches` transform types (ast-grep node types)
- [ ] Tests helpers (`ROOT` fixture types)
- [ ] Bật `strict` theo từng thư mục
- [ ] Xoá JSDoc trùng lặp, thay bằng type TS
- [ ] Xoá mọi `// @ts-expect-error` tạm thời
