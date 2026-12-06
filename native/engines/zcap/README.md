# zcap

**English** | [Tiếng Việt](./README.vi.md)

Native Linux screen-capture helper for Zalo. `zcap` is a single Rust binary built on GPUI. It implements Zalo's screenshot request protocol, captures the screen, renders the selection overlay, edits and annotates the image, and writes the result to the clipboard or to a file.

Nothing is delegated to external programs: no screenshot utility, no `xclip`/`wl-copy`, no XWayland screenshot path and no Qt runtime.

## At a glance

| Item                                 | Value                                                         |
| ------------------------------------ | ------------------------------------------------------------- |
| Binary                               | `zcap`                                                        |
| Language / UI                        | Rust, GPUI (`gpui-ce`)                                        |
| Zalo entry point                     | `zcap zalo2017 <log-dir>`                                     |
| IPC                                  | newline JSON on stdin, framed JSON on stdout                  |
| X11 capture                          | XRandR through `x11rb`                                        |
| Wayland capture                      | `wl_output` + `org.freedesktop.portal.Screenshot`             |
| Clipboard                            | `arboard` (Wayland data-control, X11 selection)               |
| Clipboard / file transfer in Flatpak | `org.freedesktop.portal.FileTransfer`                         |
| OCR backend                          | `zocr-host`, loaded from `../ocr/zocr-host` beside the helper |
| Output format                        | PNG                                                           |

## Role in zalo-for-linux

The extracted Zalo application expects a macOS screen-capture helper. On Linux, `scripts/patches/patch-zcap-linux.js` rewrites that helper lookup so the application spawns `zcap` instead. The renderer is not patched: `zcap` reacts only to the commands Zalo already sends.

The patch chooses between two paths:

1. Development: `<main.js dir>/../native/zcap/zcap`
2. Packaged: `<Zalo executable dir>/app/native/zcap/zcap`

The development path is used when it exists; otherwise the packaged path is returned. `scripts/build-native.js zcap` builds the binary and the patch copies it to `app/native/zcap/zcap` during `prepare-app`. The helper's icons and fonts are extracted from Zalo's own macOS helper into `app/native/zcap/assets/` by `scripts/extract-zcap-assets.js`; they are not committed.

## Command-line modes

| Mode                         | Behaviour                                                                                                                                                       |
| ---------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `zcap zalo2017 <log-dir>`    | Helper mode. Serves Zalo's protocol on stdin/stdout and logs to `<log-dir>/scrshot.log`.                                                                        |
| `zcap --selftest`            | Loads icons and the annotation font, checks the response framing and the annotation crop, then prints `zcap selftest OK`.                                       |
| `zcap --ocr <image>`         | Runs OCR on an image through `zocr-host` and prints the recognised text.                                                                                        |
| `zcap --filetransfer <key>`  | Resolves a portal FileTransfer token and prints the authorised paths as a JSON array.                                                                           |
| `zcap --overlay <dir>`       | Standalone overlay for manual testing. Reads `<dir>/meta.json` (`monitor`, `options`) and `<dir>/base.png`, and writes protocol replies to stdout.              |
| `zcap --save-portal <image>` | Internal mode used by the Save action: opens the desktop save dialog in a detached process, copies the temporary image to the chosen path and sends the result. |
| `zcap --help`, `zcap -h`     | Prints the helper and selftest usage.                                                                                                                           |

`zalo2017` is a fixed protocol tag that Zalo always passes as the first argument; it is not a mode selector or a variable. `zcap` matches the exact string and uses the next argument as `<log-dir>`.

In `--overlay` mode, `ZCAP_PARENT_PID` makes the overlay exit when that process disappears. The overlay also forwards text copied from the OCR panel as `zcap:textClipboard` so a parent process can keep it on the clipboard.

## Wire protocol

Requests are one JSON object per line:

```json
{ "cmd": "zalo:capture", "data": { "language": "_vn", "enableAccept": 1 } }
```

`data` may be an object, a JSON string or a plain value. Non-JSON lines are logged and ignored. Unknown commands are logged and ignored.

Replies are framed lines. The outer envelope carries an incrementing `id`; its `data` field is a **string** containing another `{cmd, data}` JSON object:

```text
@cap_resp@{"id":1,"data":"{\"cmd\":\"cap:running\",\"data\":null}"}@end_cap_resp@
```

Consecutive frames are separated by at least 8 ms because Electron reads only the first frame in each stdout chunk. A lone frame is written immediately. The writer is shared by the reader thread and the UI thread, so frames never interleave.

### Inbound commands

| Command                                          | Data                                                                  | Effect                                                                                      |
| ------------------------------------------------ | --------------------------------------------------------------------- | ------------------------------------------------------------------------------------------- |
| `zalo:capture`                                   | `language`, `enableAccept`, `enableSend2Me`, `viMyCloud`, `enMyCloud` | Captures the desktop and opens the overlay. Ignored while another capture is open.          |
| `zalo:editPhoto`                                 | `localImg` / `filePath` / `path`, same option fields                  | Opens the overlay on an existing image instead of a fresh capture.                          |
| `zalo:captureMultiStart`                         | `region` or `x`/`y`/`w`/`h`, `idReq` / `id` / `sessionId`, options    | Starts a scrolling capture and asks for the first page.                                     |
| `zalo:captureMultiDoneAPage`                     | `isLastPage`                                                          | Captures the next scrolling page; stitches and opens the overlay on the last page.          |
| `zalo:getDataClipboard`                          | `idReq` / `requestId` / `id`                                          | Reads clipboard paths and answers with `cap:getClipboard`; the helper then exits.           |
| `zalo:convertBitmap`                             | request id                                                            | Acknowledges with `cap:convertBitmap`; the helper exits after a short idle grace.           |
| `zalo:changeDataClipboard`                       | `text`, `urls` / `paths` / `files`                                    | Writes text and/or a file list to the clipboard. The helper exits after a short idle grace. |
| `zalo:recvAck`                                   | —                                                                     | Activity marker used while waiting to exit; does not extend the grace by itself.            |
| `zalo:ocrAvailability`                           | `enabled`, `canShareOCRContent` / `can_share_ocr_content`             | Updates OCR availability for the next capture.                                              |
| `cap:quitAction`, `zalo:quit`, `zalo:quitAction` | —                                                                     | Answers `cap:quitAction` and terminates.                                                    |

Capture options:

- `language` is `_vn` or `_en`; anything containing `en` selects English, everything else selects Vietnamese.
- `enableAccept` adds the **Done** action. It is absent for main-window captures.
- `enableSend2Me` adds **Send to My Cloud**. The label comes from `viMyCloud`/`enMyCloud`, falling back to the built-in translation.
- Missing `enableAccept`/`enableSend2Me` default to enabled, matching Zalo's conversation capture.

### Outbound commands

| Command                    | Data                                            | Meaning                                                                       |
| -------------------------- | ----------------------------------------------- | ----------------------------------------------------------------------------- |
| `cap:initSuccess`          | `{}`                                            | Helper is ready. Sent at startup.                                             |
| `cap:ocrRequest`           | `{"idReq":"ocr-0"}`                             | OCR probe sent at startup.                                                    |
| `cap:running`              | `null`                                          | A capture or scrolling session started.                                       |
| `cap:captureAPage`         | `{"idReq": …}`                                  | Requests the next scrolling page.                                             |
| `cap:captureMultiDone`     | `{"idReq", "w", "h"}`                           | Scrolling pages were stitched and the overlay is open.                        |
| `cap:cancelScrs`           | `null` or `{"reason": …}`                       | Capture or scrolling cancelled or failed. A capture error carries the reason. |
| `cap:noPermission`         | `null`                                          | Capture failed with a permission/denied error.                                |
| `cap:acceptScrs`           | `"w=<width>#h=<height>"`                        | **Done**.                                                                     |
| `cap:copyScrs`             | `"w=<width>#h=<height>"`                        | **Copy**. Followed by `zalo:changeDataClipboard`.                             |
| `cap:saveScrs`             | selected path                                   | Save dialog finished and the file was written.                                |
| `cap:send2meScrs`          | `"w=<width>#h=<height>"`                        | **Send to My Cloud**.                                                         |
| `cap:forwardScrs`          | temporary path                                  | **Forward**. The image was written to a temporary PNG.                        |
| `cap:forwardTextScrs`      | `{"text": …}`                                   | **Share** from the OCR panel.                                                 |
| `cap:getClipboard`         | JSON string `{idReq, requestId, urls, content}` | Clipboard paths; `content` joins them with a vertical bar.                    |
| `cap:convertBitmap`        | JSON string `{idReq, isSuccess}`                | Bitmap conversion acknowledgement.                                            |
| `cap:logActionOcr`         | `{"action":"ocr","length": …}`                  | OCR produced text.                                                            |
| `cap:osEvent`              | `"0"`, `"1"`, `"4"` or `"5"`                    | Session lock/unlock or suspend/resume.                                        |
| `cap:quitAction`           | `null`                                          | Reply to a quit request.                                                      |
| `zalo:changeDataClipboard` | `{}`                                            | Sent after `cap:copyScrs` so the renderer refreshes its clipboard view.       |

## Helper lifecycle

At startup the helper writes `cap:initSuccess` and `cap:ocrRequest`, then blocks on stdin. GPUI, wgpu, GPU drivers, fonts and icons are **not** loaded yet, so an idle helper waiting for a clipboard request stays small.

The first `zalo:capture` or `zalo:editPhoto` starts the GPUI event loop. Asset loading (icons, fonts, OCR client, desktop theme) runs on a side thread while GPUI initialises its platform. Assets are reused for the lifetime of that helper, so a capture that starts shortly after a previous one reuses the warm context.

Exit behaviour depends on the last action:

- Clipboard-only requests never start GPUI. `zalo:getDataClipboard` exits as soon as its response is written.
- `zalo:convertBitmap` and `zalo:changeDataClipboard` exit after 100 ms without a newer request, leaving the renderer time to read the clipboard.
- **Cancel** and **Forward** exit immediately after their response.
- **Copy**, **Send to My Cloud** and **Done** publish the image, then exit after a 100 ms clipboard grace.
- **Save** starts a detached `--save-portal` child, closes the overlay and keeps the helper alive until the dialog closes and the child has responded.
- Any stdin close, quit command or UI close ends the process. Electron starts a fresh helper for the next capture, so GPU and texture memory are not retained between captures.
- A failed capture, edit or overlay open also ends the helper immediately; no idle helper is left behind after a finished task.

The OS-event watcher starts with the UI, not with the idle helper.

## Screen capture

### X11

`x11rb` enumerates monitors through XRandR. A normal capture grabs the whole virtual desktop so one overlay can span every monitor. Region captures (for scrolling) intersect the requested rectangle with each monitor, capture that monitor at its native pixel density and place the crops at their relative offsets.

### Wayland

The helper talks pure Wayland. Outputs and their logical positions, current modes, transforms and integer scales come from `wl_output`; pixels come from the non-interactive `org.freedesktop.portal.Screenshot` request. The returned file is decoded, cropped to the requested output or region and deleted. No XRandR, XWayland or compositor-specific screenshot interface is used, and no screenshot binary is executed.

A Wayland fullscreen surface belongs to one output, so one overlay covers one monitor. The X11 desktop canvas is not available on Wayland; the region is cut from the portal image at the requested logical-to-native scale.

### Scrolling capture

`zalo:captureMultiStart` records the region, monitor scale and capture options and asks for page 1. For every `zalo:captureMultiDoneAPage`, the same region is captured again. Rows shared with the previous page are detected and removed, then the pages are joined vertically.

Limits: 200 pages and 60,000 px of stitched height. Exceeding a limit, or failing a page capture, answers `cap:cancelScrs` and drops the session. On the last page the stitched image opens in the normal overlay and `cap:captureMultiDone` reports its dimensions.

### Edited images

`zalo:editPhoto` loads `localImg`/`filePath`/`path` with the `image` crate and opens it in the same overlay. The monitor geometry of the active output is used for display scaling; if none can be determined, a 1×1 placeholder is used.

## Overlay interface

The overlay follows the Windows helper's layout:

- Dimmed desktop with a dashed selection rectangle and eight resize handles.
- A 45×45 vertical tool bar, bottom-aligned with the selection, placed to its right (or to its left when there is no room).
- A 45-pixel-high action bar under the selection, right-aligned; it flips above the selection when it would leave the screen.
- White popovers for the shape menu and the colour/pen panel.
- A loupe near the pointer with a magnified crop and the source pixel coordinate.
- Centred hint cards on an empty overlay, dark tooltips, a transient toast and a 360×260 OCR result panel.

### Tool bar

| Control | Behaviour                                                                          |
| ------- | ---------------------------------------------------------------------------------- |
| Text    | Text annotation tool; click places a caret and opens the IME.                      |
| Draw    | Freehand doodle tool.                                                              |
| Shape   | Keeps the last shape (rectangle, ellipse, arrow or line) and opens the shape menu. |
| Blur    | Mosaic tool; drag over an area to pixelate it.                                     |
| Colour  | Swatch for the current colour and pen size; opens the palette.                     |
| Undo    | Undoes the last annotation; dimmed when the history is empty.                      |
| OCR     | Present only when OCR is enabled and `zocr-host` was found.                        |

The palette has four colours (red, green, blue, black) and a pen-width slider shared by the drawing tools. Text size follows the pen width (14, 20 or 28 px).

### Action bar

The buttons are built from the host flags for each capture:

`Cancel` → `Forward` → `Send to My Cloud` (when `enableSend2Me`) → `Save` → `Copy` → `Done` (when `enableAccept`).

### Selection and editing

- Click and drag to create a selection; drag inside it to move it; drag a handle to resize it.
- The mouse wheel zooms from 1× to 8× around the pointer; `Ctrl++`/`Ctrl+-` zoom around the centre. Middle-button drag pans while zoomed.
- Right-click discards the annotation or text being edited; otherwise it cancels the capture. Double-click outside the chrome accepts the selection when **Done** is enabled.
- Arrow keys move the selection by 1 px; with `Shift`, by 10 px.
- With the Text tool, clicking an existing text annotation reopens it for editing. Other tools always create a new annotation.
- Text is entered through `zwp_text_input_v3` on Wayland and XIM on X11 (`EntityInputHandler`), so fcitx5 and ibus preedit, candidate windows and Vietnamese composition work whenever the compositor/XIM server provides an input context. The candidate popup is anchored to the caret.
- `Esc` unwinds state in order: close a menu or palette, close the OCR panel, discard the annotation being drawn, cancel the capture.
- `Enter` accepts only when the **Done** action is present. Numpad Enter is not distinguishable through GPUI and behaves like Return.

### Shortcuts

| Shortcut                 | Action                                        |
| ------------------------ | --------------------------------------------- |
| `Esc`                    | Cancel / unwind the current state             |
| `Enter`                  | Done (only when enabled)                      |
| `Ctrl+C`                 | Copy                                          |
| `Ctrl+S`                 | Save                                          |
| `Ctrl+Z`                 | Undo                                          |
| `Ctrl+Shift+Z`, `Ctrl+Y` | Redo                                          |
| `Ctrl++`, `Ctrl+=`       | Zoom in                                       |
| `Ctrl+-`                 | Zoom out                                      |
| `Alt+T`                  | Text tool                                     |
| `Alt+D`                  | Draw tool                                     |
| `Alt+R`                  | Rectangle                                     |
| `Alt+C`                  | Ellipse                                       |
| `Alt+A`                  | Arrow                                         |
| `Alt+B`                  | Mosaic                                        |
| `Backspace`, `Delete`    | Remove the last annotation                    |
| Arrow keys               | Move the selection (1 px, 10 px with `Shift`) |

### Window integration

- Wayland: a normal fullscreen `xdg_toplevel`. The compositor keeps it as a managed window for focus and input methods, and fullscreen covers panels/bars (niri renders a stationary fullscreen window above its top/bar layer; GNOME, KDE, sway and Hyprland cover their panels in fullscreen).
- X11: a managed fullscreen window marked `_NET_WM_STATE_FULLSCREEN`, `_NET_WM_STATE_ABOVE`, `_NET_WM_STATE_SKIP_TASKBAR` and `_NET_WM_STATE_SKIP_PAGER`. The window manager owns focus, so XIM can enable fcitx5/ibus; the helper still raises and focuses it itself as a fallback. `WM_NORMAL_HINTS` pins the window to the desktop size, and a guard re-applies fullscreen whenever the WM or another client drops it, so the overlay cannot be shrunk back to a tiled window.
- The chrome uses the single bundled dark theme; the desktop light/dark setting is not consulted.

## Annotations and export

Annotation types are rectangle, ellipse, arrow, line, doodle, mosaic and text. Each annotation stores its tool, start/end points, freehand points, colour, stroke width, text and font size. Undo and redo keep full snapshots of the annotation list.

The live overlay draws vector previews. Export does not screenshot the overlay: `render_crop` crops the original image at native pixel density and rasterises the annotations on the CPU with `imageproc` and `ab_glyph`. Mosaic blocks are clamped to 2–32 px. The exported PNG contains only the selected region and the annotations inside it; UI chrome, dimming, hints and the loupe are never included.

## Clipboard

A dedicated clipboard thread owns `arboard` for the process lifetime:

- Wayland: the compositor's data-control protocol.
- X11: the X11 selection, owned by this process.

The object is created on first use, so a helper that only captures never opens a clipboard connection. Supported operations: image, text and file list.

After publishing an image, the helper waits up to 300 ms so the renderer cannot read the clipboard before the pixels are there. `zalo:getDataClipboard` reads paths as follows:

1. Inside Flatpak (or `ZCAP_FLATPAK=1`), read the `application/vnd.portal.filetransfer` clipboard token first and resolve it through the document portal.
2. Otherwise read the file list.
3. Otherwise parse `file://` paths from ordinary text, percent-decoding each line and keeping only existing files.
4. Otherwise write a clipboard image to a temporary PNG under `zscr/` and return that path.

The read times out after 500 ms and returns an empty list.

## Save, Forward, Send to My Cloud

**Save** writes the selection to a temporary PNG and spawns a detached `zcap --save-portal <temp>` process. That process opens the desktop file chooser (`org.freedesktop.portal.FileChooser`) with a PNG filter and a default name of `screenshot_<epoch seconds>.png` in the XDG Pictures folder, copies the temporary image to the chosen path and sends `cap:saveScrs`, or `cap:cancelScrs` when the dialog is cancelled or fails. The temporary file is always removed.

**Forward** writes the selection to `zscr/zscr_<epoch>_<n>.png` under the system temporary directory and reports that path with `cap:forwardScrs`.

**Send to My Cloud** publishes the image to the clipboard and reports its size with `cap:send2meScrs`.

## OCR

`zocr-host` is loaded from one path: `<binary dir>/../ocr/zocr-host` (for the deployed helper, `app/native/ocr/zocr-host`).

A request writes the cropped selection to a temporary PNG, starts `zocr-host` with that directory as its working directory and a fresh `ZOCR_AUTH_TOKEN`, writes the token length and token, then sends one file-recognition frame with the PNG path and format. The reply is a JSON frame whose `result.lines[].text` values are joined with newlines. The host is killed and the temporary file removed afterwards; the request times out after 30 seconds.

In the overlay, OCR availability comes from the latest `zalo:ocrAvailability` message; the helper sends a probe at startup. The result panel offers **Copy** and, when `canShareOCRContent` is true, **Share**. Share sends the text with `cap:forwardTextScrs`. Successful recognition is reported with `cap:logActionOcr`.

## Flatpak file transfer

Inside a Flatpak sandbox, host paths on the clipboard are not readable. The helper reads the document-portal FileTransfer token from the clipboard and resolves it through `org.freedesktop.portal.FileTransfer.RetrieveFiles`, so the renderer receives sandbox-readable paths.

The same lookup is exposed for manual checks:

```sh
zcap --filetransfer <portal-key>
```

It prints a JSON array of authorised paths.

## OS events

Once the UI starts, a watcher polls logind every second and forwards state changes over the protocol:

| Code | Meaning                                               |
| ---- | ----------------------------------------------------- |
| `0`  | Session locked (`LockedHint` turned true)             |
| `1`  | Session unlocked                                      |
| `4`  | Preparing for sleep (`PreparingForSleep` turned true) |
| `5`  | Resumed from sleep                                    |

Only transitions are sent. If logind or its manager/session proxy is unavailable, OS events are disabled and a warning is logged.

## Assets, fonts and theme

Assets live in one directory: `<binary dir>/assets`.

Icons are read from `assets/icons` by the exact filenames the overlay uses: the macOS helper set `light-*-icon.svg`, `ocr.svg`, `zoom-in.svg`, `Close.svg` and `zalo.ico`.

Fonts are read from `assets/fonts`: the two Segoe UI Text faces for the overlay UI; the annotation text uses `Segoe-UI-Variable-Static-Text.ttf` and falls back to the system sans-serif face. The build-time extractor requires `fonts/Segoe-UI-Variable-Static-Small.ttf`, `icons/ocr.svg` and `msc_icons/crop-icon.svg`, and fails if Zalo's helper no longer provides them.

## Logging

When Zalo starts the helper with a log directory, the log is `<log-dir>/scrshot.log`. Otherwise it is `$XDG_CONFIG_HOME/ZaloData/scrshot.log`, falling back to `~/.config/ZaloData/scrshot.log` and then `/tmp/scrshot.log`.

Every line is written to stderr and appended to the file:

```text
#<epoch milliseconds> | <level> <message>
```

Startup logs the arguments; capture, clipboard, OCR, save, scroll limits, unknown commands and ignored protocol lines are logged as they happen.

## Environment variables

| Variable                                                                | Purpose                                                                                    |
| ----------------------------------------------------------------------- | ------------------------------------------------------------------------------------------ |
| `ZCAP_GPU_PREF`                                                         | `default` skips the OpenGL re-exec, leaving Vulkan available.                              |
| `ZCAP_GPU_PREPARED`                                                     | Internal marker set on the OpenGL re-exec; prevents a loop.                                |
| `ZCAP_FLATPAK`                                                          | `1` forces the Flatpak clipboard/portal path.                                              |
| `ZCAP_PARENT_PID`                                                       | `--overlay` exits when this process disappears.                                            |
| `MALLOC_TRIM_THRESHOLD_`                                                | Set to `65536` on re-exec when unset, so freed upload buffers return to the kernel sooner. |
| `VK_ICD_FILENAMES`, `VK_DRIVER_FILES`, `__EGL_VENDOR_LIBRARY_FILENAMES` | Set internally on the OpenGL re-exec; not user settings.                                   |

## GPU selection

OpenGL is the only backend used. Before GPUI creates its wgpu instance, the helper re-executes itself with:

- `VK_ICD_FILENAMES` / `VK_DRIVER_FILES` pointed at a missing file, so the Vulkan loader finds no driver and wgpu enumerates no Vulkan adapter,
- `__EGL_VENDOR_LIBRARY_FILENAMES` with Mesa first, so Intel/AMD integrated GPUs are enumerated before a discrete NVIDIA device and Mesa's llvmpipe device stays available. An existing list, such as the one Flatpak provides for host GL extensions, is kept and reordered; otherwise `/usr/share/glvnd/egl_vendor.d` is used,
- `MALLOC_TRIM_THRESHOLD_=65536` when it is not already set.

GPUI tests adapters in order (discrete, integrated, other, then CPU). If the hardware GL device cannot create a surface or device, it selects the llvmpipe software adapter instead, so the overlay still renders when the hardware GL driver fails. Systems without an EGL vendor directory keep the default EGL search path.

The re-exec runs only for helper and `--overlay` modes, and not when `ZCAP_GPU_PREPARED` is set. `ZCAP_GPU_PREF=default` skips it entirely.

## Source layout

| Module              | Role                                                                                                       |
| ------------------- | ---------------------------------------------------------------------------------------------------------- |
| `main.rs`           | CLI modes, helper startup, GPUI lifecycle, overlay window options, selftest.                               |
| `protocol/`         | Request parsing, response framing, field helpers, paced stdout writer.                                     |
| `session/`          | stdin loop, command dispatch, capture worker, scrolling session.                                           |
| `session/scroll.rs` | Page limits, overlap detection and vertical stitching.                                                     |
| `capture/`          | Monitor discovery (XRandR/`wl_output`), portal screenshot, region scaling and cropping.                    |
| `gpu.rs`            | OpenGL re-exec and EGL vendor list.                                                                        |
| `ui/`               | Overlay state, window integration, theme, icons, strings, tooltips, loupe, toolbar, action bar, shortcuts. |
| `ui/overlay.rs`     | Interaction state machine, live rendering, text editing, export.                                           |
| `annotate/`         | Annotation model, crop, CPU rasterisation and mosaic.                                                      |
| `clipboard/`        | Clipboard thread, image/text/file operations, Flatpak token path.                                          |
| `save/`             | XDG Pictures resolution, portal save dialog, temporary forward paths, PNG writing.                         |
| `ocr/`              | `zocr-host` path and framed client.                                                                        |
| `filetransfer/`     | Portal FileTransfer token resolution.                                                                      |
| `os_events/`        | logind lock/suspend watcher.                                                                               |
| `assets.rs`         | Deployed asset paths.                                                                                      |
| `font/`             | Bundled UI/annotation font loading and system fallback.                                                    |
| `log/`              | timestamped level/message file and stderr logger.                                                          |

## Clean-room reverse engineering

The helper's original source is not available. `zcap` is a clean-room reimplementation based on observed protocol traffic, captured overlay behaviour and the desktop artifacts Zalo ships.

- The stdin/stdout protocol and command fields were derived from messages exchanged with Zalo, not from copied helper code.
- Overlay layout, shortcuts and export behaviour were reconstructed from captures and user-visible behaviour.
- Icons and fonts are extracted from Zalo's macOS helper at build time; they are not committed, and no helper binary or source code is reused.
- The project's clean-room rules keep analysis and implementation apart: the dirty analysis stage produces documentation only, its binaries and extracted code are removed, and the implementation is written fresh.

This section describes the method; it is not a legal statement.

## Build and deployment

From the repository root:

```sh
# Build only the helper through the project's native builder
node scripts/build-native.js zcap

# Or build the workspace crate directly
cargo build --release -p zcap
```

The project build `npm run main` builds all native targets and `prepare-app` runs `patch-zcap-linux`, which installs the binary at `app/native/zcap/zcap` and rewrites Zalo's helper lookup. Zalo's own macOS helper is also read at build time to extract the icon and font assets into `app/native/zcap/assets/`.

## Checks

```sh
cargo test -p zcap
app/native/zcap/zcap --selftest
```

The unit tests cover protocol framing and request parsing, capture option mapping, clipboard URI decoding, save URI decoding, scrolling overlap and limits, annotation rasterisation and the shortcut map. The selftest verifies the deployed assets, response markers, annotation cropping and option defaults.

## Limits and behaviour notes

- One overlay covers one monitor on Wayland; X11 can span the virtual desktop.
- Wayland capture depends on the desktop screenshot portal and its permission prompt; a denied request ends as `cap:noPermission` or `cap:cancelScrs`.
- A capture requested while the overlay is already open is ignored.
- Scrolling is capped at 200 pages / 60,000 px.
- Numpad Enter behaves like Return because GPUI does not distinguish it.
- OCR needs `zocr-host` at `<binary dir>/../ocr/zocr-host`; otherwise OCR actions are unavailable.
- Icons and fonts are not embedded in the binary; deploy them beside it in `<binary dir>/assets`.
