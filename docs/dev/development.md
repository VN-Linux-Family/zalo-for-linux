# Development

**English** | [Tiếng Việt](./development.vi.md)
This document covers building Zalo for Linux from source, including the
toolchain, scripts, and how to add new patches or native addons.

For an overview of how the project works, see
[architecture.md](./architecture.md). For info on the native addons
reimplementation, see [native/addons/README.md](../../native/addons/README.md).

## Prerequisites

- Linux x86_64 or aarch64
- Node.js (version 22+) and npm
- `7z` (`p7zip-full`) for extracting the macOS app
- C++ and Rust build toolchains (`cargo` / `rustup`) for native addons (see [native/addons/README.md](../../native/addons/README.md#requirements))

- **Debian / Ubuntu**:
    ```bash
    sudo apt-get update && sudo apt-get install -y p7zip-full build-essential libssl-dev liblzma-dev clang libclang-dev llvm cargo
    ```
- **Arch Linux**:
    ```bash
    sudo pacman -S p7zip base-devel openssl xz clang llvm rust
    ```
- **Fedora / RHEL**:
    ```bash
    sudo dnf install p7zip p7zip-plugins @development-tools openssl-devel xz-devel clang llvm cargo rust
    ```
- **openSUSE**:
    ```bash
    sudo zypper install p7zip patterns-devel-base-devel_basis libopenssl-devel xz-devel clang llvm rust cargo
    ```

> _Alternatively, install Rust via [rustup](https://rustup.rs/): `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh`_

## Quick Start

```bash
# Clone
git clone https://github.com/VN-Linux-Family/zalo-for-linux.git
cd zalo-for-linux

# Init submodules (ZaDark, etc.)
git submodule update --init --recursive

# Install dependencies
npm ci --prefer-offline --no-audit

# Setup + build (downloads DMG, extracts, patches, packages)
npm run main
```

Output: `dist/Zalo-<version>.AppImage`

## Two-Phase Build

You can run setup and build separately:

```bash
# Phase 1: download + extract (writes to app/ and temp/)
npm run main:setup

# Phase 2: package into AppImage (uses app/)
npm run main:build
```

## Development Scripts

| Command                  | Description                                                          |
| ------------------------ | -------------------------------------------------------------------- |
| `npm run main:setup`     | `SETUP=true node build/scripts/main.js` (check + download + prepare) |
| `npm run main:build`     | `BUILD=true node build/scripts/main.js` (build AppImage)             |
| `npm run start`          | Run the app in development mode (preflight patches `app/` if needed) |
| `npm run build`          | Build AppImage only (calls `build/scripts/build.js`)                 |
| `npm run download-dmg`   | Download Zalo DMG                                                    |
| `npm run prepare-app`    | Extract Zalo DMG and apply Linux patches                             |
| `npm run prepare-zadark` | Build ZaDark dark-mode assets                                        |
| `npm run ts:build`       | Emit the TypeScript sources into `build/`                            |
| `npm run typecheck`      | Type-check all TypeScript sources                                    |
| `npm run lint`           | Lint JS/TS with `oxlint`                                             |
| `npm test`               | Build, then run the compiled test suite                              |

TypeScript is now the source of truth and Electron runs the emitted `build/`
tree. Read the [TypeScript Migration Guide](./typescript-migration.md) before
adding files, changing paths, or removing `// @ts-nocheck`.

## Environment Variables

| Variable                | Description                                                                            | Example                   |
| ----------------------- | -------------------------------------------------------------------------------------- | ------------------------- |
| `ZALO_VERSION`          | Specify exact Zalo version to download/extract                                         | `ZALO_VERSION="25.11.20"` |
| `ZADARK_VERSION`        | Specify exact ZaDark version to download/integrate                                     | `ZADARK_VERSION="v8.3.4"` |
| `FORCE_DOWNLOAD`        | Force re-download even if file exists                                                  | `FORCE_DOWNLOAD=true`     |
| `ZALO_KEEP_LOCALES`     | Keep every Electron locale pack in the AppImage (default: keep `vi`, `en-US`, `en-GB`) | `ZALO_KEEP_LOCALES=1`     |
| `ZALO_TRIM_SWIFTSHADER` | Drop the software Vulkan fallback. Only useful when no GPU/VM fallback is needed       | `ZALO_TRIM_SWIFTSHADER=1` |
| `ZALO_TRIM_VULKAN`      | Drop the Vulkan loader. Breaks hardware/software Vulkan acceleration                   | `ZALO_TRIM_VULKAN=1`      |

### Payload trimming

`scripts/clean-unused.js` strips non-Linux binaries, native build sources
(`.rs`, `Cargo.*`, `.cargo`) and addon build-only files (`zlang/index.ts`,
`zlang/scripts`, ...) before packaging, then warns if any non-Linux `.node`
survives the sweep.

`scripts/trim-appdir.js` runs from `scripts/build-stage2.sh` right before the
AppDir is repacked, so it applies to both the Original and the reused ZaDark
AppDir. By default it keeps only the `vi`, `en-US` and `en-GB` locale packs;
missing locales fall back to `en-US` at runtime. The GPU fallbacks are opt-in
because VMs and remote desktops may depend on them.

## Versioned Mode Example

```bash
# Download a specific Zalo version
ZALO_VERSION="25.8.2" npm run download-dmg

# Extract that specific version
ZALO_VERSION="25.8.2" npm run prepare-app

# Force re-download even if cached
FORCE_DOWNLOAD=true npm run download-dmg
```

## Interactive DMG Selection

If multiple DMG files exist in `temp/`, `npm run prepare-app` shows an
interactive menu:

```
📋 Available DMG files:
   Use ↑↓ arrow keys to navigate, Enter to select, Esc to cancel

  ● ZaloSetup-universal-26.1.0.dmg
    Version: v26.1.0 | Size: 198.5MB | Date: 12/20/2024, 3:45:12 PM

  ○ ZaloSetup-universal-25.8.2.dmg
    Version: v25.8.2 | Size: 195.2MB | Date: 12/15/2024, 10:23:45 AM
```

A single DMG is auto-selected.

## Adding a New Patch

> For a comprehensive walkthrough on authoring resilient patches, execution order, and testing, see [patch-guide.md](./patch-guide.md).

Patches live in `scripts/patches/` as individual files. To add a new patch:

1. Create `scripts/patches/patch-<name>.js`:

```javascript
const fs = require('fs-extra');
const path = require('path');

const APP_DIR = path.join(__dirname, '..', '..', 'app');

async function main() {
    console.log('🔧 Patching...');

    const targetPath = path.join(APP_DIR, 'main-dist', 'main.js');
    if (!fs.existsSync(targetPath)) {
        console.log('⚠️  File not found, skipping');
        return;
    }

    let content = fs.readFileSync(targetPath, 'utf8');
    if (content.includes('OLD_PATTERN')) {
        content = content.replace(/OLD_PATTERN/g, 'NEW_PATTERN');
        fs.writeFileSync(targetPath, content, 'utf8');
        console.log('✅ Applied my-patch');
    }
}

module.exports = { main };
```

2. Add to `scripts/prepare-app.js`:

```javascript
const { main: patchName } = require('./patches/patch-<name>');
await patchName();
```

Always check for the expected pattern before replacing — Zalo versions change, and patterns may shift.

## Debugging the Extracted App

- **Enable Developer Mode**: **Settings → Advanced Settings → Developer Mode** → turn on the switch. DevTools is disabled by default.
- **Open DevTools**: Press `Ctrl+Shift+I` in a Zalo window, or right-click the tray icon and select **Toggle DevTools**.
- **Environment override**: Set `ZALO_DEV_MODE=1` to force Developer Mode on without changing the saved setting.
- **Logs**: Check `~/.config/Zalo/logs/` or run with `ELECTRON_ENABLE_LOGGING=1`.

## Plugin Development

Plugins and plugin-related modules live under `plugins/`. The application has two integration points:

- `plugins/index.js` coordinates feature-plugin lifecycle. It calls `initEarly()` for initialization that must happen before window creation, then calls each plugin's `register()` with the Electron services and dependencies it needs. Registration is isolated so a failure in one plugin does not prevent the remaining plugins from loading.
- `main.js` connects runtime components that need to participate directly in application startup, window management, tray construction, or the call-engine lifecycle. A directory under `plugins/` is not necessarily registered by `plugins/index.js`.

### Adding or changing a plugin

1. Identify where the feature belongs in the startup lifecycle. Use `plugins/index.js` for coordinated feature-plugin registration; use the direct integration in `main.js` only when the feature must be wired there.
2. Keep the plugin's state, UI, persistence, and cleanup within its own module where practical. Receive Electron services and dependencies through the registration context instead of importing application globals unnecessarily.
3. Preserve existing ownership boundaries and behavior. In particular, do not take over menu items, shortcuts, IPC channels, or settings owned by another plugin.
4. Isolate failures, validate IPC inputs, and remove listeners, timers, and window references when the plugin or its windows are disposed.
5. Add or update focused tests under `tests/`, then run `npm test` and `git diff --check`.

### Multilingual Plugin Integration

For multilingual plugin development, see the [Plugin Multilingual Integration Guide](./plugin-multilingual-integration.md).
