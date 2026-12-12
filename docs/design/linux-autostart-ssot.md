---
title: 'Linux autostart OS SSOT and environment-scoped launcher'
docType: 'feature-workflow'
status: 'approved'
date: '2026-11-24'
author: 'ngxccc'
version: '1.0.0'
---

# Linux autostart: OS state as source of truth and separate Flatpak and Host launchers

## Overview

### Summary

This change fixes [Issue #229](https://github.com/VN-Linux-Family/zalo-for-linux/issues/229) in `scripts/patches/patch-auto-launch.js`:

1. Remove upstream Zalo's startup auto-enable, where `!1 !== e.get("autolaunch")` called `d.enable()` whenever `isEnabled()` returned `false`. On Linux, autostart is off by default and only changes when the user toggles `toggleAutoLaunch`.
2. Route Flatpak builds through `org.freedesktop.portal.Background` and `PermissionStore` only. Route Host builds, including AppImage, `.deb`, Nix, and tarball, through `~/.config/autostart/zalo.desktop` only.
3. Set `e.name = "zalo"` on Linux so Host autostart always targets `~/.config/autostart/zalo.desktop` instead of `<AppImage-name>.desktop`.

### Why the bug happened

Issue #229 first guessed the bug happened because `r.enable()` ran after `org.freedesktop.portal.Background.RequestBackground` threw `UnknownMethod`. Blocking `.desktop` fallback when the portal is missing would break autostart on X11 and on minimal Wayland compositors such as `xdg-desktop-portal-wlr` and `xdg-desktop-portal-umbriel` that do not provide a Background portal.

The real cause was in upstream `app/main-dist/main.js`. It sets `autolaunch` to `true` by default via `!1 !== e.get("autolaunch")` and calls `d.enable()` at every startup if `d.isEnabled()` returns `false`. When a user deletes `~/.config/autostart/*.desktop`, Zalo's config still holds `true`, so Zalo recreates the file on the next launch.

Three smaller bugs made this worse:

- `__zaloWrapLinuxLauncher.enable()` always called `r.enable()` even when the Flatpak Portal succeeded.
- The patch did not set `e.name`, so `auto-launch` created `Zalo.AppImage.desktop` instead of `zalo.desktop`.
- Calling `gdbus call ... RequestBackground` on Host cannot see async rejections sent through `org.freedesktop.portal.Request::Response`.

### Goals

- Deleting `~/.config/autostart/zalo.desktop` or turning it off in desktop settings persists across Zalo restarts.
- Fresh Linux installs do not enable autostart without user opt-in.
- Portal and `auto-launch` never create duplicate `.desktop` files.
- Host autostart always uses `~/.config/autostart/zalo.desktop`, regardless of the AppImage filename or path.
- `patchAutoLaunch` stays idempotent on `app/main-dist/main.js` and `app/main-dist/compact-app.js`.

### Non-goals

- Listening for `org.freedesktop.portal.Request::Response` D-Bus signals on non-Flatpak hosts.
- Changing Windows or macOS autostart behavior.

---

## How it works

```mermaid
flowchart TD
    UI["Zalo Settings UI / Startup"] --> IPC["IPC: checkAutoLaunchEnable / toggleAutoLaunch"]
    Startup["Upstream startup check"] -->|"Does not call enable()"| OSCheck["Read OS state via isEnabled"]
    IPC --> Wrapper["__zaloWrapLinuxLauncher in patch-auto-launch.js"]

    Wrapper -->|"isFlatpak == true"| Portal["D-Bus: RequestBackground & PermissionStore"]
    Wrapper -->|"isFlatpak == false (Host)"| XDG["auto-launch module: ~/.config/autostart/zalo.desktop"]

    Portal --> HostPortal["Host XDG Desktop Portal"]
    XDG --> HostFS["XDG Autostart Directory"]
```

### Changes in `scripts/patches/patch-auto-launch.js`

- `DBUS_LAUNCHER_HELPER` defines `__zaloWrapLinuxLauncher`:
    - `isEnabled()` queries `PermissionStore.GetPermission` in Flatpak when `n` is `true`, and calls `r.isEnabled()` on Host.
    - `enable()` calls `PermissionStore.SetPermission` with `['yes']` and `RequestBackground` with `autostart: true` in Flatpak, throwing an error if Portal fails. On Host, it calls `r.enable()` directly without calling Portal.
    - `disable()` calls `RequestBackground` with `autostart: false` and `PermissionStore.SetPermission` with `['no']` in Flatpak. On Host, it calls `r.disable()` and deletes any leftover `basename(APPIMAGE).desktop` file.
- `LAUNCHER_OPTIONS_PATCHED`, `COMPACT_LAUNCHER_OPTIONS_PATCHED`, and the AST path set `e.name = "zalo"`, `e.path = process.env.APPIMAGE || i.getPath("exe")`, and `e.isHidden = !0` on `linux`.
- The startup sync patch in `app/main-dist/main.js` and `app/main-dist/compact-app.js` stops `configureLauncher` from calling `enable()` on startup when the OS entry is missing. If `appConfig` was `true` while the OS entry is missing, it sets `appConfig` to `false`.

---

## User flows

```mermaid
sequenceDiagram
    autonumber
    participant User
    participant ZaloMain as "Zalo Main (u / configureLauncher)"
    participant IPC as "IPC Handlers (checkAutoLaunchEnable / toggleAutoLaunch)"
    participant Launcher as "__zaloWrapLinuxLauncher"
    participant OS as "Host FS / Flatpak Portal"

    Note over User,OS: Case 1: User deletes .desktop file and restarts Zalo
    User->>OS: rm ~/.config/autostart/zalo.desktop
    User->>ZaloMain: Launch Zalo
    ZaloMain->>Launcher: isEnabled()
    Launcher->>OS: Check if zalo.desktop exists (or Portal PermissionStore)
    OS-->>Launcher: false
    Launcher-->>ZaloMain: false
    Note over ZaloMain: OS is SSOT, so enable() is not called

    Note over User,OS: Case 2: User turns on autostart in Settings
    User->>IPC: toggleAutoLaunch(true)
    IPC->>Launcher: enable()
    alt Flatpak (n == true)
        Launcher->>OS: PermissionStore + RequestBackground(autostart=true)
    else Host (n == false)
        Launcher->>OS: Write ~/.config/autostart/zalo.desktop (Exec=$APPIMAGE --hidden)
    end
    IPC-->>User: true (autolaunch = true)
```

### State table

| Initial OS state           | `appConfig.autolaunch`       | Action                                    | New OS state                                 | New `appConfig.autolaunch`             |
| :------------------------- | :--------------------------- | :---------------------------------------- | :------------------------------------------- | :------------------------------------- |
| Missing                    | `undefined` on fresh install | App starts                                | Missing                                      | `false` or `undefined` without writing |
| Enabled via `zalo.desktop` | `true`                       | User deletes `.desktop` file and restarts | Missing                                      | Synced to `false`, not recreated       |
| Missing                    | `false`                      | User turns ON in Settings                 | Enabled via `zalo.desktop` or Portal         | `true`                                 |
| Enabled                    | `true`                       | User turns OFF in Settings                | Missing, old files deleted or Portal `false` | `false`                                |

---

## Safety and edge cases

- Flatpak builds never write to the host filesystem via `auto-launch`. They only use `org.freedesktop.portal.Background` and `PermissionStore`.
- `e.path` uses `process.env.APPIMAGE || app.getPath("exe")` and `e.name` is fixed to `"zalo"`, so renaming the binary cannot create unexpected `.desktop` filenames.
- On Host, `disable()` ignores `ENOENT` if `zalo.desktop` or `Zalo.AppImage.desktop` is already missing.
- On Flatpak, `enable()` passes D-Bus errors to `HANDLERS_PATCHED` via `linux_auto_launch_error`, so the UI reports the failure instead of showing success.
- When a user renames or updates an AppImage, toggling autostart updates `Exec=` inside `zalo.desktop` instead of creating a second file.
- If `Zalo.AppImage.desktop` remains from an older version, `disable()` deletes it alongside `zalo.desktop`.

---

## Invariants and tests

| ID      | Rule                                                                                                                                   | Verification                                                                              |
| :------ | :------------------------------------------------------------------------------------------------------------------------------------- | :---------------------------------------------------------------------------------------- |
| `INV-1` | Startup MUST NOT call `enable()` or create `~/.config/autostart/*.desktop` when the OS autostart entry is missing.                     | Unit test on patched `main.js` and `compact-app.js` startup sync                          |
| `INV-2` | When `FLATPAK_ID` or `/.flatpak-info` exists, `enable()` and `disable()` MUST NOT call `r.enable()` or `r.disable()`.                  | Unit test mocking `fs.existsSync`, `env.FLATPAK_ID`, and `child_process.execFile`         |
| `INV-3` | On Host, `enable()` and `disable()` MUST NOT call `gdbus` `RequestBackground` and MUST target `zalo.desktop` with `e.name === "zalo"`. | Unit test checking `execFile("gdbus", ...)` is not called on Host and `e.name === "zalo"` |
| `INV-4` | Running `patchAutoLaunch(content)` more than once MUST produce the same output on both `main.js` and `compact-app.js`.                 | `tests/patch-auto-launch.test.js`                                                         |
