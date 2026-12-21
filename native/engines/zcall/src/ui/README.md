# Zalo call UI (egui)

[Tiếng Việt](README.vi.md) | English

This directory is the Rust UI module of the `zcall` executable. It is not a
second binary: the engine re-executes `zcall --ui` so the window gets its own
address space and all of its RAM is returned when the call ends.

## Runtime shape

- `eframe`/`egui` with `glow` (OpenGL), X11 + Wayland only, no wgpu/Vulkan,
  no default fonts. The window uses server-side decorations (SSD); the UI
  never draws a client-side title bar.
- Fonts come from `assets/fonts` beside the executable; only Regular and
  Semibold are opened. Every button image is loaded from Zalo's own
  `assets/icon*` PNG/SVG files (no hand-drawn button icons).
- One Tokio current-thread runtime owns IPC. Control messages are JSON lines
  over a private Unix socket managed by `src/ui/native.rs`.
- Video/frames are decoded once by the engine-side transport into RGBA in
  `/dev/shm/zcall-ui-frame-*.rgba`; egui reads the shared file and updates the
  texture with `TextureHandle::set_partial`.
- Avatars are fetched from the URLs in the engine state, downscaled to 160 px,
  and cached. A 24×24 blurred copy is used as the per-person background, so the
  backdrop follows the caller/participant avatar.
- No JavaScript/WebView, plugin TCP listener, or `ZCALL_UI_*` environment
  variable is used by this path.

## Custom buttons from the legacy JS module

The legacy controls all have an egui control and a command mapping:

| Legacy control                           | Command                                         |
| ---------------------------------------- | ----------------------------------------------- |
| `#screen`                                | start monitor / choose window / stop screen     |
| `#cam`, `#camCaret`                      | camera toggle, camera device menu               |
| `#end`                                   | hangup                                          |
| `#mute`, `#micCaret`                     | mute, microphone/speaker menu                   |
| `#full`                                  | fullscreen toggle                               |
| `#invite`                                | invite members                                  |
| `#layout`                                | grid/conference layout                          |
| `#settings`                              | device settings dialog                          |
| `#compactBtn`                            | compact/expand window                           |
| `#reject`, `#accept`, `#noCam`, `#close` | reject / accept / accept without camera / close |

The specification's extra controls (speaker toggle and dropdown, hide-self,
mini window, menu rows, share picker, notification dialog) are laid out from
`spec/zcall-darwin-ui-spec.md`.

## Measurements on this machine

- UI cold start to accepted socket: ~50 ms median.
- Incoming notice PSS: ~34–36 MB on this software-GL host (font atlas,
  original PNG/SVG button assets, audio tone and the 344×291 window).
- 1:1 video PSS: ~36 MB.
- 3-member group PSS: ~36 MB.
- These PSS values include the software OpenGL rasterizer (`llvmpipe`) used by
  the headless verification host; a hardware GL driver removes that share.
- The UI process exits after the call/notice close deadline, returning its
  private pages to the OS.
