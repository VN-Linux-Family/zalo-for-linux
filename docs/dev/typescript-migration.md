# TypeScript Migration Guide

**English** | [Tiếng Việt](./typescript-migration.vi.md)

This guide explains how this repository was moved from plain CommonJS JavaScript
to TypeScript, how the TypeScript sources reach the Electron runtime, and how to
finish the migration: turning every `.ts` file into a real typed module while
`typecheck`, `lint`, `format:check`, and the test suite stay green.

The companion checklist is [`TS-TODO.md`](../../TS-TODO.md). This guide and
`TS-TODO.md` are temporary and are deleted once the migration is complete.

## Current status

The repository is at the **skeleton stage**: every source file is already `.ts`,
but most files still carry `// @ts-nocheck`.

| Metric                          | Value                           |
| :------------------------------ | :------------------------------ |
| TypeScript sources              | 178 files                       |
| Emitted runtime files           | 177 JS files in `build/`        |
| Files with `// @ts-nocheck`     | 75                              |
| `// @ts-expect-error`           | 0                               |
| Explicit `any`                  | 0 (the only match is a comment) |
| Tests                           | 434 passing, 0 failing          |
| `typecheck` / `lint` / `format` | all passing (`strict: false`)   |
| Runtime target                  | Electron 43, Node 22.18+        |

Do not read "typecheck passes" as "the code is typed": with `strict: false` and
`@ts-nocheck`, most files are only syntax-checked. Wave 2 onwards removes that
excuse file by file.

## Why there is a `build/` mirror

Electron cannot execute TypeScript. The migration therefore keeps TypeScript as
the only source of truth and emits a 1:1 JavaScript mirror:

```text
main.ts, plugins/**, scripts/**, native/**, extensions/**, benchmarks/**, tests/**
        │
        │  npm run ts:build
        ▼
build/main.js, build/plugins/**, build/scripts/**, build/native/**, ...
        │
        ├── npm start / npm test / package scripts
        └── electron-builder files / extraFiles / asarUnpack
```

- `tools/ts-build.ts` walks those roots, transpiles each `.ts` with
  `oxc-transform` (types stripped, `sourceType: 'commonjs'`, target ES2022), and
  writes `build/<same path>.js`.
- Static assets that must ship are copied next to the emitted files. The copy
  allowlist lives in `tools/ts-build.ts`: `plugins`, `native/engines/zcall`,
  `native/addons/zfile`, `extensions`, `tests`. Native Rust sources, Cargo
  metadata, `target/`, `audio/`, and Python caches are intentionally skipped.
- `build/` is generated and git-ignored. **Never edit files under `build/`.**

The Electron app entry is `build/main.js` (`package.json#main`). Tests,
benchmarks, build scripts, and pre/post hooks all point into `build/` as well.

## Toolchain

| Tool                 | Version  | Purpose in this repository                                                                  |
| :------------------- | :------- | :------------------------------------------------------------------------------------------ |
| `typescript` (`tsc`) | 7.0.2    | Type-checks `tsconfig.json`; compiles only `tools/` through `tsconfig.tools.json`           |
| `oxc-transform`      | 0.161.0  | Per-file TypeScript → CommonJS transpile for the `build/` mirror; strips types, no bundling |
| `oxlint`             | 1.96.0   | Correctness linting for JS and TS (`correctness` category is an error)                      |
| `oxfmt`              | 0.81.0   | Formatting for code + Markdown only (`tabWidth: 4`, `singleQuote`, `printWidth: 100`)       |
| `node --test`        | Node 22+ | Test runner; executes compiled tests from `build/tests`                                     |
| `electron-builder`   | 26.x     | Packages `build/main.js`, `build/plugins/**`, and extra files into the AppImage             |
| `@electron/asar`     | 4.x      | Inspecting packaged archives (`npx asar list`)                                              |

Two configs exist on purpose:

- `tsconfig.json` — **check only** (`noEmit`). It includes every source tree,
  uses `module: nodenext`, `moduleDetection: force`, `strict: false`, and
  `erasableSyntaxOnly: true`.
- `tsconfig.tools.json` — bootstrap compiler that emits only `tools/**` into
  `build/tools`, so `tools/ts-build.ts` can run before the rest of the tree is
  emitted.

`erasableSyntaxOnly: true` is a hard constraint: TypeScript may only use syntax
that disappears at transpile time. **No `enum`, `namespace`, parameter
properties (`constructor(private x)`), or `import =`.** Use `const` objects plus
union types instead.

## Commands

| Command                               | What it does                                                                                  |
| :------------------------------------ | :-------------------------------------------------------------------------------------------- |
| `npm run ts:build`                    | Compile `tools/`, then emit the whole `build/` mirror and copy static assets                  |
| `npm run typecheck`                   | `tsc -p tsconfig.json` — type-check everything, no emit                                       |
| `npm run lint`                        | `oxlint` over the repository                                                                  |
| `npm run format`                      | `oxfmt` over `**/*.{ts,tsx,js,jsx,mjs,cjs,md}` (never JSON/YAML/HTML/CSS)                     |
| `npm run format:check`                | Format check used by CI                                                                       |
| `npm test`                            | Runs `pretest` (`ts:build`) then `node --test 'build/tests/**/*.test.js'`                     |
| `npm run start`                       | `prestart`: build + app preflight; then `electron .` (entry `build/main.js`)                  |
| `npm run build`                       | `prebuild`: build + app preflight; then Phase 1/Phase 2 AppImage build                        |
| `npm run prepare-app`                 | Extract Zalo, build native addons, apply all platform patches (needed on a fresh checkout)    |
| `npm run apply-patches`               | Re-apply the platform patches to `app/` only                                                  |
| `npm run prepare-zadark`              | Build ZaDark assets                                                                           |
| `npm run build:native`                | Build native addons/engines                                                                   |
| `npm run main`                        | Old all-in-one: `SETUP=true BUILD=true` pipeline (`main:setup` / `main:build` for each phase) |
| `node build/scripts/preflight-app.js` | Verify/patch `app/` before running Electron; invoked automatically by `prestart`/`build`      |
| `npx asar list <archive>`             | Inspect what actually shipped                                                                 |

There is no `typecheck:strict` script yet. Wave 2 adds it together with
`tsconfig.strict.json` (see below).

## Path rules (read before changing any `__dirname`)

The move from `repo/foo.js` to `repo/build/foo.js` changes every relative path.

- Never hard-code `__dirname/..` guesses. Import paths from
  [`scripts/utils/paths.ts`](../../scripts/utils/paths.ts):
  `ROOT`, `BUILD_DIR`, `SCRIPTS_DIR`, `PATCHES_DIR`, `BUILDER_SCRIPT`, `APP_DIR`,
  `APP_MAIN_DIST`, `PLUGINS_DIR`, `ZCALL_DIR`, `DIST_DIR`, `TEMP_DIR`.
- Source-tree assets (Zalo extraction, native `target/`, vendor) resolve from
  `ROOT`, not from `build/`.
- Runtime files that ship (`main.ts`, `plugins/**`) resolve siblings through
  `__dirname` inside `build/`, which mirrors the source layout, so sibling
  requires keep working.
- Paths that need the repository root from `build/` code use one more `..` than
  before, or better `ROOT`/`BUILD_DIR`.
- Packaged code must handle two layouts:
    - development: `__dirname` is `repo/build/...`, `app/` is `repo/app`;
    - packaged: `app/` is `dirname(process.execPath)/app` and plugin assets are
      under `resources/app.asar/build/plugins`.
      `main.ts` and `paths.ts` already implement both branches; keep them intact.
- Tests: use `ROOT` from `scripts/utils/paths.ts` for repository paths, never
  `path.join(__dirname, '..')` (that points at `build/`, not the repo).

## Hard rules

1. **TypeScript is the only source.** Add new code as `.ts`. Do not add new `.js`
   files except generated/ignored output. Do not edit `build/`.
2. **No new `// @ts-nocheck`.** The 75 existing ones are debt listed in
   `TS-TODO.md`; the allowlist only shrinks.
3. **No explicit `any` from Wave 2 onwards.** Use `unknown` at boundaries
   (IPC payloads, JSON, native addon results) and narrow before use. If a true
   escape hatch is unavoidable, document why next to the line and add a
   `TS-TODO.md` entry; do not silently sprinkle `any`.
4. **No `@ts-ignore`.** `@ts-expect-error` is allowed only with a reason and a
   TODO entry; there are zero today.
5. **Do not weaken the toolchain.** Do not relax `tsconfig.json`, disable
   `erasableSyntaxOnly`, add `skipLibCheck: false` hacks, or exclude directories
   to make CI pass.
6. **Preserve runtime shape.** Keep CommonJS `require`/`module.exports`, export
   names, function arity, `this` binding, and synchronous/async behavior. This
   migration is not an ESM rewrite.
7. **No `enum`/`namespace`/parameter properties** due to `erasableSyntaxOnly`.
8. **Classic renderer scripts stay classic.** These files are injected with
   `executeJavaScript` and rely on an IIFE + `window`; do not add top-level
   `require`/`module.exports` or convert them to modules:
   `plugins/recalled-messages/renderer.ts`,
   `plugins/screenshot/ui/screencap.ts`,
   `plugins/zcall/ui/{call,assets,i18n,incoming}.ts`,
   `plugins/language-core/renderer.ts`, `plugins/offline/renderer.ts`,
   `plugins/zadark/renderer.ts`, `extensions/zalo-for-linux/content.ts`.
9. **Formatting scope.** `npm run format` touches code and Markdown only. Do not
   format JSON/YAML/TOML/HTML/CSS; `package.json` and lockfiles are ignored.
10. **Tests must not assert formatting.** When a test reads a `.ts` source and
    matches text, use whitespace-tolerant regexes (`\s*`, `[\s\S]*?`) and read
    the source file, not the emitted file. Execute code under test from
    `build/**/*.js`.

## Day-to-day workflow

```bash
# once per checkout
npm ci
npm run prepare-app        # extract + native + patches (needed before first start/build)

# after every change
npm run ts:build
npm run typecheck
npm run lint
npm run format:check
npm test
```

`npm start` and `npm run build` run `scripts/preflight-app.ts` first. It checks
`app/main-dist/main.js` for two markers:

- the Linux codesign guard written by `patch-linux-guards`
  (`if("darwin"!==process.platform){this.isAppSigned=!1;return!1;}`);
- the native-call patch marker `ZCALL_ENGINE_JS`.

If a marker is missing, preflight runs `apply-patches`. If patching cannot
complete (for example native binaries or the Windows OCR payload are missing),
it exits with `Run "npm run prepare-app" and retry.` Never launch or package an
unpatched `app/` tree: Zalo then calls `codesign` on Linux and login hangs.

## Converting one file (recipe)

Before editing:

1. Read the whole file and list: module kind (CommonJS vs classic renderer),
   exported names, globals it touches, dynamic `require(...)`, `vm`/`eval`/
   `new Function`, Electron APIs, native addons, files read from disk, timers,
   and `this` usage.
2. Find every caller (`grep`, `lsp references`), related tests, and patch scripts
   that string-match the file's source. Text assertions break when you reformat
   code; update them to whitespace-tolerant patterns.
3. Record a baseline: `npm run ts:build`,
   `node --test build/tests/<related>.test.js`, `npm run typecheck`.

While editing:

1. Delete the file's `// @ts-nocheck`.
2. Add parameter and return types. Inline type imports are erasable and safe in
   CommonJS files, e.g. `import('electron').App`, `import('electron').IpcMain`,
   `import('electron').BrowserWindow`.
3. Type external data at the boundary: define an interface, validate or narrow,
   then use it. Prefer `unknown` over `any` for IPC/JSON/native results.
4. Type shared structures in a new `types/*.d.ts` when several modules need them;
   never import a `.d.ts` at runtime.
5. Remove JSDoc tags that now duplicate TS types; keep explanatory prose.
6. Keep `module.exports` and function signatures unchanged. Do not rename exports
   in a typing-only change.
7. If the file is small and self-contained, consider making it strict-ready in
   the same change; otherwise leave strict rollout to `tsconfig.strict.json`.

After editing:

```bash
npm run ts:build
npm run typecheck
npm run lint
npm run format:check
node --test build/tests/<related>.test.js
```

Then tick the exact file in `TS-TODO.md`. Do not tick a directory while any file
in it still has `@ts-nocheck`.

## Strict mode rollout

`strict` is enabled per directory, never globally in one jump. Start by adding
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

and a script:

```json
"typecheck:strict": "tsc -p tsconfig.strict.json"
```

Then:

1. Add one directory at a time to `include`.
2. Fix errors without weakening strictness (`any`, non-null assertions, or casts
   that only silence the compiler are not fixes).
3. Run the directory's tests and the full suite.
4. Record progress in `TS-TODO.md`.

When every directory passes strict, move `"strict": true` into `tsconfig.json`,
delete `tsconfig.strict.json` and `typecheck:strict`, and add the no-`any` rule
to `.oxlintrc.json`:

```json
"rules": { "typescript/no-explicit-any": "error" }
```

## Research checklist before each later wave

Do this before typing a directory; it prevents surprise runtime breakage.

1. **Inventory.** List files, current `@ts-nocheck` status, exported symbols, and
   whether tests read the file as text.
2. **Runtime boundaries.** Identify Electron APIs, IPC channel names, native
   addon entry points, JSON files, and network payloads. Write the interfaces
   before converting call sites.
3. **Dynamic code.** Search for `vm`, `eval`, `new Function`, `require(variable)`,
   and `Module._load`; these need explicit types or a documented escape hatch.
4. **Classic renderer check.** Confirm the file is or is not one of the injected
   classic scripts listed above.
5. **Patch coupling.** Search `scripts/patches/**` for string patterns that
   target the file; changing code shape can invalidate a patch.
6. **Baseline trial.** Run `npx tsc --strict --noEmit` on the directory (or a
   strict config including it) and count errors; split the work if the count is
   large.
7. **Test coverage.** Run the directory's test files; add missing coverage only
   where behavior is not exercised (do not add wiring/tautology tests).
8. **Rollback plan.** One directory per pull request/commit so a regression can
   be reverted without touching unrelated modules.

## Troubleshooting

| Symptom                                                  | Cause / fix                                                                                                          |
| :------------------------------------------------------- | :------------------------------------------------------------------------------------------------------------------- |
| Test fails `Cannot find module '../build/...'`           | Test was compiled into `build/tests`; repository sources are reached with `../scripts/...` (Node 22.18+ strips TS).  |
| Runtime cannot find a file                               | Wrong number of `..` after moving into `build/`; use `ROOT`/`BUILD_DIR` from `paths.ts`.                             |
| Test text assertion fails after formatting               | Assertion encodes spaces/quotes; use `\s*` / `[\s\S]*?`, and read the `.ts` source via `ROOT`.                       |
| `npm start` exits immediately                            | Another Zalo instance holds the single-instance lock, or preflight aborted; read the preflight error.                |
| Login spins forever, stderr has `spawn codesign ENOENT`  | `app/` is unpatched. Run `node build/scripts/preflight-app.js`, or `npm run prepare-app` if the app tree is missing. |
| `ZALO_WIN_VERSION is required; run prepare-app.js first` | OCR plugin payload missing from `temp/`; run `npm run prepare-app` (or set the version that exists in `temp/`).      |
| Patch pipeline runs out of memory                        | `apply-patches` is memory-bounded by design; close other Electron/Node processes and rerun.                          |
| New asset missing from the AppImage                      | Add it to the static-copy allowlist in `tools/ts-build.ts`, then to `build.files`/`extraFiles` if shipped.           |
| `oxfmt` reformats YAML/JSON you did not want touched     | Run `npm run format` (scoped to code + Markdown), not `npx oxfmt` without patterns.                                  |
| CI fails only on Node                                    | CI uses Node 22 latest; tests rely on native TS stripping (22.18+). Use a matching local Node.                       |

## Temporary documentation

This guide, its Vietnamese translation, and `TS-TODO.md` are **temporary**. When
`TS-TODO.md` is fully checked and the final gates pass, delete:

- `docs/dev/typescript-migration.md`
- `docs/dev/typescript-migration.vi.md`
- `TS-TODO.md`
- the README/docs links to them

Only then is the repository "all TypeScript with no migration debt".
