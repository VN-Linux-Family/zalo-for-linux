---
status: Accepted
date: 2026-11-24
deciders: ngxccc
---

# 1. Linux autostart: opt-in by default, OS state as source of truth, and Flatpak vs Host separation

## Context

In [Issue #229](https://github.com/VN-Linux-Family/zalo-for-linux/issues/229), a user deleted `~/.config/autostart/Zalo.AppImage.desktop` and `~/.config/autostart/zalo.desktop`, but Zalo created the autostart file again on the next launch. The user ran Wayland with Umbriel, where `org.freedesktop.portal.Background` is missing and returns `UnknownMethod`.

We found three causes in `app/main-dist/main.js`, `app/main-dist/compact-app.js`, and `scripts/patches/patch-auto-launch.js`:

1. Upstream Zalo checks `!1 !== e.get("autolaunch")`, which defaults to `true` when `autolaunch` is unset. When `isEnabled()` returns `false` on startup, Zalo calls `enable()` and writes the `.desktop` file again.
2. `__zaloWrapLinuxLauncher.enable()` always called `r.enable()`, even after `RequestBackground` succeeded. On a non-Flatpak host, `gdbus call ... RequestBackground` only checks whether D-Bus accepted the call, not the async `org.freedesktop.portal.Request::Response` signal.
3. `LAUNCHER_OPTIONS_PATCHED` and `COMPACT_LAUNCHER_OPTIONS_PATCHED` set `e.path = process.env.APPIMAGE || i.getPath("exe")` without setting `e.name`. Without `e.name`, `auto-launch` wrote `<basename(APPIMAGE)>.desktop`, such as `Zalo.AppImage.desktop`, instead of `zalo.desktop`.

- Target module: `scripts/patches/patch-auto-launch.js`
- Spec reference: `docs/design/linux-autostart-ssot.md`

## Decision

1. Make autostart opt-in on Linux and use the OS state as the single source of truth. Zalo no longer turns on autostart by default and never recreates a missing autostart entry on startup. It reads `isEnabled()` from Portal in Flatpak or from `~/.config/autostart/zalo.desktop` on Host, and only writes or removes autostart entries when the user toggles `toggleAutoLaunch`.
2. Separate Flatpak and Host behavior:
    - In Flatpak, when `FLATPAK_ID` or `/.flatpak-info` exists, use `org.freedesktop.portal.Background.RequestBackground` and `PermissionStore` only. Never call `r.enable()` or `r.disable()`.
    - On Host builds, including AppImage, `.deb`, Nix, and tarball, use XDG Autostart via `r.enable()` and `r.disable()` only. Never call `RequestBackground`.
3. Set `e.name = "zalo"` on Linux so Host autostart always uses `~/.config/autostart/zalo.desktop`, regardless of the AppImage filename. When `disable()` runs on Host, delete any leftover `Zalo.AppImage.desktop` file too.

## Good results

- Deleting `~/.config/autostart/zalo.desktop` or turning off autostart in desktop settings stays off after restarting Zalo.
- Flatpak builds no longer write host-style `.desktop` files inside the sandbox.
- Host Wayland compositors such as Umbriel, Sway, and Hyprland, as well as X11 sessions, avoid the 5-second D-Bus timeout and silent `RequestBackground` rejections.
- Renaming or updating an AppImage, such as `Zalo-26.08.20.AppImage`, updates `zalo.desktop` instead of leaving old `.desktop` files behind.

## Trade-offs and risks

- Fresh Linux installs no longer start on login by default. Users must turn on autostart in Zalo Settings.
- AppImage and `.deb` builds use `~/.config/autostart/zalo.desktop` instead of `org.freedesktop.portal.Background` on GNOME and KDE.
- Patching the startup sync in `app/main-dist/main.js` and `compact-app.js` adds one more regex anchor to maintain when upstream Zalo updates.

## Why we chose this

- Linux users expect autostart to be opt-in and expect deleting a `.desktop` file to stick. We chose that over matching Windows and macOS opt-out behavior.
- Writing `~/.config/autostart/zalo.desktop` on Host works across all desktops. `RequestBackground` on Host can fail silently without a `Response` signal listener and matching app IDs in `/usr/share/applications`.
