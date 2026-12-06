# Feature Overview ✨

**English** | [Tiếng Việt](./features.vi.md)

This document highlights features added to **Zalo for Linux** that are not present in the official Zalo client.

---

### 🌐 1. Offline Mode

Read locally cached chats, contacts, and groups when working without an internet connection.

- **How it works**: Open Zalo online once with "Remember Login" checked. If internet is disconnected later, Zalo boots into offline mode with a visual indicator.
- **Auto-reconnect**: Zalo retries authentication in the background and reloads once network access returns.
- **Notes**: Uncached attachments or messages sent during downtime remain unavailable until reconnection. Logging out clears the offline session cache.

---

### 🙈 2. Start Minimized to System Tray

Launch Zalo hidden in the system tray on startup or from the command line.

- **How to enable**:
    - **In App**: Navigate to **Settings → General** and enable **"Launch Zalo on system startup"**.
    - **CLI Command**: Launch directly with `--hidden` or `--start-hidden`:
        ```bash
        /path/to/zalo --hidden
        ```
- **How to open window**: Click the tray icon, click an incoming notification, or launch Zalo again.
- **Failsafe**: If no system tray is detected in your desktop environment, the flag is ignored so the window is never lost.

---

### ⚙️ 3. Advanced Linux Audio Settings

Customize call ringtones and audio playback without modifying application assets.

- **How to access**: **Settings → Advanced Settings**.
- **Configurable sounds**:
    - **Ringtone**: Custom audio file for incoming calls.
    - **Ringback**: Custom audio file played while waiting for outgoing calls to connect.
- **How to use**: Enter a path or **Browse** → **Preview**. Changes save automatically; **Default** restores the original sound.
- **Formats**: MP3, WAV, OGG, M4A, AAC, FLAC, OPUS, WEBM.

---

### 📸 4. Native Screenshot Tool & Capture Delays

Screenshots are handled by the built-in native `zcap` helper. Set a capture delay to avoid screenshots taken during Zalo window or desktop transitions.

- **Native engine**: Capture, the selection overlay, annotation, clipboard handling and OCR orchestration run through [`zcap`](../../native/engines/zcap/README.md) (OCR uses `zocr-host`); no external screenshot utility is required.
- **How to access**: Open **Settings → Advanced Settings → Screenshot**.
- **Separate modes**: **Screenshot with Zalo window** (0 ms) and **Screenshot WITHOUT Zalo window** (0 ms).
- **How to use**: Enter 0–10,000 ms → saved automatically. **Default** resets that row only.

---

### 🧩 5. Built-in Userscripts Manager

Run custom Tampermonkey-compatible JavaScript extensions directly inside Zalo.

- **How to access**: **Settings → Advanced Settings → Userscripts manager**.
- **Supported features**:
    - Search, **Create new**, or **Import file** (`.js`, `.user.js`).
    - Edit a script's name, source, and **Enable** state. New scripts are enabled by default. Limits: 160-character names, 2 MB source.
    - **Save** to apply edits; **Cancel** to discard unsaved content. **Delete** → confirm in Zalo's dialog to remove a script.
    - Metadata: `@name`, `@description`, `@version`, `@match`, `@include`, `@exclude`, `@exclude-match`. GM APIs: `GM_info`, `GM_addStyle`, `GM_getValue`, `GM_setValue`, `GM_deleteValue`, `GM_listValues`, `unsafeWindow`.
- **When changes apply**: Scripts use the new configuration on the next Zalo page load.
- **Security**: Scripts can access the UI and messages. Only use trusted sources.

---

### 🌙 6. Integrated ZaDark Theme

Native dark mode, privacy enhancements, and custom UI personalization powered by [ZaDark](https://github.com/quaric/zadark).

- **Dark Mode**: Fully optimized dark theme matching modern Linux desktop aesthetics.
- **Privacy Protections**: Anti-peeking message blurring and optional hidden typing/read indicators.
- **Customization**: Custom conversation wallpapers, font overrides, quick translation, and 80+ emoji reactions.
- **Integration**: Pre-compiled and bundled directly into the AppImage during build.

---

### 🗂️ 7. Keep Recalled Messages

Keeps the content of messages that others recall, so you can read them later. Off by default.

- **How to enable**: **Settings → Advanced Settings → Advanced features** → enable **Keep recalled messages**. Applies immediately; no restart needed.
- **How to view**: When a message is recalled, a **Recalled** button appears above the message composer. The list has two tabs: **This conversation** and **All**. Photos and videos show as thumbnails; click one to view the photo full size or play the video. The delete action follows the tab: **Clear conversation** or **Clear all**.
- **Limitations**:
    - Only messages recalled while Zalo is running on this computer are kept.
    - Text, links, photos and videos are kept. For photos and videos only the link to Zalo's server is stored, so a file that Zalo deletes from its server can no longer be shown.
    - Stored on this computer, up to 500 messages. Turning the feature off deletes everything it kept.

---

## Developer Mode

Developer Mode controls whether Chrome DevTools can be opened for Zalo windows. It is disabled by default.

- **How to enable**: **Settings → Advanced Settings → Developer Mode** → enable the switch.
- **Open DevTools**: Press `Ctrl+Shift+I` in a Zalo window, or right-click the system tray icon and select **Toggle DevTools**.
- **Environment override**: Set `ZALO_DEV_MODE=1` to force Developer Mode on without changing the saved setting.
