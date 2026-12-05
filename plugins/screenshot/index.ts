// @ts-nocheck
/**
 * plugins/screenshot/index.js
 *
 * Built-in Zalo screenshot plugin for Linux (Wayland & X11).
 * Features standalone silent screen capture and native Zalo screenshot UI
 * without any third-party screenshot software dependencies.
 */

'use strict';

let electron = {};
try {
    const mod = require('electron');
    if (mod && typeof mod === 'object') {
        electron = mod;
    }
} catch (_) {}
const fs = require('fs');
const path = require('path');
const { pathToFileURL } = require('url');
const { captureScreen } = require('./capture');
const { createStore, DEFAULT_SETTINGS } = require('../advanced-settings/store');
const screenshotLocaleMessages = require('./ui/locale.json').messages;
const screenshotText = (key, locale = _locale) => {
    const entry = screenshotLocaleMessages['screenshot.' + key];
    return entry ? entry[locale] : key;
};

const appDir = fs.existsSync(path.join(__dirname, '..', '..', '..', 'app'))
    ? path.join(path.join(__dirname, '..', '..', '..', 'app'))
    : path.join(path.dirname(process.execPath), 'app');

const fontPath = path.join(appDir, 'screenshot-assets', 'ui', 'fonts', 'zalo-pc-screencap.ttf');

let _mainWindow = null;
let _overlayWindow = null;
let _isCapturing = false;
let _ipcMain = null;
let _app = null;
let _locale = 'vi';

function isNativeWayland() {
    try {
        const app = _app || electron.app;
        const platform = app.commandLine.getSwitchValue('ozone-platform');
        const hint = app.commandLine.getSwitchValue('ozone-platform-hint');
        return (
            platform === 'wayland' ||
            ((hint === 'wayland' || hint === 'auto') && process.env.XDG_SESSION_TYPE === 'wayland')
        );
    } catch (_) {
        return process.env.XDG_SESSION_TYPE === 'wayland';
    }
}

function setApp(app) {
    _app = app;
}

function getScreenshotDelay(mode, customApp) {
    try {
        const app = customApp || _app || electron.app;
        const userDataDir =
            app && app.getPath
                ? app.getPath('userData')
                : path.join(require('os').tmpdir(), 'zalo-screencap');
        const store = createStore(userDataDir);
        const settings = store.read();
        if (mode === 'withZalo') {
            return typeof settings.screenshotDelayWithZalo === 'number'
                ? settings.screenshotDelayWithZalo
                : DEFAULT_SETTINGS
                  ? DEFAULT_SETTINGS.screenshotDelayWithZalo
                  : 100;
        } else {
            return typeof settings.screenshotDelayWithoutZalo === 'number'
                ? settings.screenshotDelayWithoutZalo
                : DEFAULT_SETTINGS
                  ? DEFAULT_SETTINGS.screenshotDelayWithoutZalo
                  : 500;
        }
    } catch (_) {
        return mode === 'withZalo' ? 100 : 500;
    }
}

function ensureFont() {
    if (fs.existsSync(fontPath)) return;

    const scriptPath = path.join(__dirname, '..', '..', 'scripts', 'extract-screenshot-assets.js');
    if (fs.existsSync(scriptPath)) {
        try {
            const extractor = require(scriptPath);
            if (typeof extractor.main === 'function') {
                const res = extractor.main();
                // Bắt unhandled rejection nếu main() trả về Promise
                if (res && typeof res.catch === 'function') {
                    res.catch((_err) => {
                        // The Github Actions doesn't extract the app (prepare-app)
                    });
                }
            }
        } catch (_) {}
    }
}

function register({ ipcMain: customIpcMain, app: customApp } = {}) {
    ensureFont();
    if (customApp) _app = customApp;
    const ipc = customIpcMain || electron.ipcMain;
    if (!ipc) return;
    _ipcMain = ipc;

    const originalHandle = ipc.handle.bind(ipc);
    ipc.handle = function (channel, handler) {
        if (channel === 'screen-capture') {
            const wrappedHandler = async (event, ...args) => {
                if (_isCapturing) {
                    if (_overlayWindow && !_overlayWindow.isDestroyed()) {
                        _overlayWindow.focus();
                    }
                    return true;
                }

                const opts = args[0] || {};
                const hideWindow = opts && opts.captureMode === false;

                let success = false;
                try {
                    _isCapturing = true;

                    // Settle time depending on capture mode (with or without Zalo)
                    if (hideWindow) {
                        // Hide or minimize main window if requested (chế độ chụp không có Zalo)
                        if (_mainWindow && !_mainWindow.isDestroyed()) {
                            if (
                                isNativeWayland() ||
                                process.env.FLATPAK_ID ||
                                fs.existsSync('/.flatpak-info')
                            ) {
                                _mainWindow.minimize();
                            } else {
                                _mainWindow.hide();
                            }
                        }
                        // Wait for WM/DE to unmap window / finish minimize animations
                        const delay = getScreenshotDelay('withoutZalo', customApp);
                        if (delay > 0) {
                            await new Promise((r) => setTimeout(r, delay));
                        }
                    } else {
                        // Chế độ chụp có Zalo
                        const delay = getScreenshotDelay('withZalo', customApp);
                        if (delay > 0) {
                            await new Promise((r) => setTimeout(r, delay));
                        }
                    }

                    success = await startInteractiveScreenshot(event);
                    if (!success) {
                        console.warn(
                            '[Screenshot Plugin] Screenshot session ended without accepting image',
                        );
                    }
                } catch (e) {
                    console.error(
                        '[Screenshot Plugin] Critical failure in screenshot session:',
                        e.stack || e,
                    );
                } finally {
                    _isCapturing = false;
                    restoreMainWindow(hideWindow);
                }

                // Auto-paste captured screenshot into chat if accepted
                if (success) {
                    const targetSender =
                        event && event.sender && !event.sender.isDestroyed()
                            ? event.sender
                            : _mainWindow && !_mainWindow.isDestroyed()
                              ? _mainWindow.webContents
                              : null;

                    if (targetSender && !targetSender.isDestroyed()) {
                        setTimeout(() => {
                            try {
                                if (!targetSender.isDestroyed()) {
                                    targetSender.send('zalo-linux-auto-paste-screenshot');
                                }
                            } catch (_) {}
                        }, 300);
                    }
                }

                return true;
            };
            return originalHandle(channel, wrappedHandler);
        }
        return originalHandle(channel, handler);
    };
    return {
        setLocale(locale) {
            if (locale !== 'vi' && locale !== 'en') return false;
            _locale = locale;
            if (_overlayWindow && !_overlayWindow.isDestroyed()) {
                _overlayWindow.webContents.send('screencap:language', {
                    locale,
                    messages: screenshotLocaleMessages,
                });
            }
            return true;
        },
        onLanguageUpdateRequest(request) {
            if (!request || request.type !== 'LANGUAGE_UPDATE_REQUEST') return false;
            if (request.locale !== 'vi' && request.locale !== 'en') return false;
            _locale = request.locale;
            if (_overlayWindow && !_overlayWindow.isDestroyed()) {
                _overlayWindow.webContents.send('screencap:language', {
                    locale: _locale,
                    messages: screenshotLocaleMessages,
                });
            }
            return true;
        },
    };
}

function restoreMainWindow(wasHidden) {
    if (wasHidden && _mainWindow && !_mainWindow.isDestroyed()) {
        try {
            if (_mainWindow.isMinimized()) _mainWindow.restore();
            _mainWindow.show();
            _mainWindow.focus();
            _mainWindow.moveTop();
            if (!_mainWindow.webContents.isDestroyed()) {
                _mainWindow.webContents.send('show-from-tray');
            }
        } catch (e) {
            console.error('[Screenshot Plugin] Restore error:', e);
        }
    }
}

async function startInteractiveScreenshot(_event) {
    const userDataDir =
        electron.app && electron.app.getPath
            ? electron.app.getPath('userData')
            : path.join(require('os').tmpdir(), 'zalo-screencap');
    const targetDir = path.join(userDataDir, 'screenshot-cache');
    const capturePath = await captureScreen({
        desktopCapturer: electron.desktopCapturer,
        screen: electron.screen,
        targetDir,
    });

    if (!capturePath || !fs.existsSync(capturePath)) {
        console.error(
            '[Screenshot Plugin] Screen capture failed: no valid screenshot image was produced.',
        );
        return false;
    }

    const fileUrl = pathToFileURL(capturePath).href;

    return new Promise((resolve) => {
        let resolved = false;

        const scr = electron.screen;
        const cursorPt =
            scr && scr.getCursorScreenPoint ? scr.getCursorScreenPoint() : { x: 0, y: 0 };
        const activeDisplay =
            scr &&
            (scr.getDisplayNearestPoint
                ? scr.getDisplayNearestPoint(cursorPt)
                : scr.getPrimaryDisplay
                  ? scr.getPrimaryDisplay()
                  : null);
        const bounds = (activeDisplay && activeDisplay.bounds) || {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };

        if (!electron.BrowserWindow) {
            resolve(false);
            return;
        }

        _overlayWindow = new electron.BrowserWindow({
            x: bounds.x,
            y: bounds.y,
            width: bounds.width,
            height: bounds.height,
            frame: false,
            transparent: false,
            backgroundColor: '#000000',
            alwaysOnTop: true,
            fullscreen: true,
            skipTaskbar: true,
            resizable: false,
            movable: false,
            hasShadow: false,
            show: false,
            webPreferences: {
                preload: path.join(__dirname, 'ui', 'preload.js'),
                contextIsolation: true,
                nodeIntegration: false,
            },
        });

        _overlayWindow.setAlwaysOnTop(true, 'screen-saver');

        _overlayWindow.webContents.on(
            'did-fail-load',
            (_evt, errorCode, errorDescription, validatedURL) => {
                console.error(
                    `[Screenshot Plugin] Overlay UI failed to load: (${errorCode}) ${errorDescription} at ${validatedURL}`,
                );
            },
        );

        _overlayWindow.webContents.on('render-process-gone', (_evt, details) => {
            console.error(
                '[Screenshot Plugin] Overlay render process terminated unexpectedly:',
                details,
            );
        });

        const htmlPath = path.join(__dirname, 'ui', 'index.html');
        const fontUrl = pathToFileURL(fontPath).href;
        _overlayWindow.loadFile(htmlPath, { query: { img: fileUrl, font: fontUrl } });
        _overlayWindow.webContents.once('did-finish-load', () => {
            if (_overlayWindow && !_overlayWindow.isDestroyed()) {
                _overlayWindow.webContents.send('screencap:language', {
                    locale: _locale,
                    messages: screenshotLocaleMessages,
                });
            }
        });

        _overlayWindow.once('ready-to-show', () => {
            if (_overlayWindow && !_overlayWindow.isDestroyed()) {
                _overlayWindow.show();
                _overlayWindow.focus();
                try {
                    _overlayWindow.webContents.send('screencap:init', { imageSrc: fileUrl });
                } catch (err) {
                    console.error(
                        '[Screenshot Plugin] Failed to dispatch screencap:init to overlay:',
                        err,
                    );
                }
            }
        });

        const cleanup = () => {
            if (!resolved) {
                resolved = true;
                resolve(false);
            }
            try {
                if (fs.existsSync(capturePath)) {
                    fs.unlinkSync(capturePath);
                }
            } catch (_) {}
            if (_overlayWindow && !_overlayWindow.isDestroyed()) {
                _overlayWindow.destroy();
                _overlayWindow = null;
            }
        };

        _overlayWindow.on('closed', cleanup);

        // Listen to actions from the overlay window
        const actionChannel = 'screencap:action';
        const actionListener = async (_evt, data) => {
            if (
                !_overlayWindow ||
                _overlayWindow.isDestroyed() ||
                _evt.sender !== _overlayWindow.webContents
            ) {
                return;
            }
            const ipc = _ipcMain || electron.ipcMain;
            if (ipc && ipc.removeListener) {
                ipc.removeListener(actionChannel, actionListener);
            }

            const action = data && data.action;
            const dataUrl = data && data.dataUrl;

            if (action === 'accept' && dataUrl) {
                try {
                    const img =
                        electron.nativeImage && electron.nativeImage.createFromDataURL(dataUrl);
                    if (!img || img.isEmpty()) {
                        throw new Error('Rendered screenshot dataURL yielded an empty NativeImage');
                    }
                    if (electron.clipboard) {
                        electron.clipboard.writeImage(img);
                    }
                    resolved = true;
                    cleanup();
                    resolve(true);
                } catch (e) {
                    console.error(
                        '[Screenshot Plugin] Failed to process accepted screenshot image:',
                        e.stack || e,
                    );
                    cleanup();
                    resolve(false);
                }
            } else if (action === 'copy' && dataUrl) {
                try {
                    const img =
                        electron.nativeImage && electron.nativeImage.createFromDataURL(dataUrl);
                    if (!img || img.isEmpty()) {
                        throw new Error('Rendered screenshot dataURL yielded an empty NativeImage');
                    }
                    if (electron.clipboard) {
                        electron.clipboard.writeImage(img);
                    }
                    resolved = true;
                    cleanup();
                    resolve(false); // copied to clipboard, but not pasting to chat
                } catch (e) {
                    console.error(
                        '[Screenshot Plugin] Failed to copy screenshot image to clipboard:',
                        e.stack || e,
                    );
                    cleanup();
                    resolve(false);
                }
            } else if (action === 'save' && dataUrl) {
                try {
                    cleanup(); // close overlay first before opening save dialog
                    const img =
                        electron.nativeImage && electron.nativeImage.createFromDataURL(dataUrl);
                    if (!img || img.isEmpty()) {
                        throw new Error('Rendered screenshot dataURL yielded an empty NativeImage');
                    }
                    const pngBuffer = img.toPNG();

                    const now = new Date();
                    const pad = (n) => String(n).padStart(2, '0');
                    const timestamp = `${now.getFullYear()}${pad(now.getMonth() + 1)}${pad(now.getDate())}_${pad(now.getHours())}${pad(now.getMinutes())}${pad(now.getSeconds())}`;
                    const picsDir =
                        (electron.app &&
                            electron.app.getPath &&
                            (electron.app.getPath('pictures') ||
                                electron.app.getPath('documents'))) ||
                        require('os').homedir();
                    const defaultPath = path.join(picsDir, `Zalo_Screenshot_${timestamp}.png`);

                    let filePath = null;
                    if (electron.dialog && electron.dialog.showSaveDialog) {
                        const res = await electron.dialog.showSaveDialog(_mainWindow, {
                            title: screenshotText('saveTitle'),
                            defaultPath,
                            filters: [{ name: 'PNG Image', extensions: ['png'] }],
                        });
                        if (!res.canceled) filePath = res.filePath;
                    }

                    if (filePath) {
                        fs.writeFileSync(filePath, pngBuffer);
                    }
                    resolved = true;
                    resolve(false);
                } catch (e) {
                    console.error(
                        '[Screenshot Plugin] Failed to save screenshot image to disk:',
                        e.stack || e,
                    );
                    cleanup();
                    resolve(false);
                }
            } else {
                // cancel
                cleanup();
                resolve(false);
            }
        };

        const ipc = _ipcMain || electron.ipcMain;
        if (ipc && ipc.on) {
            ipc.on(actionChannel, actionListener);
        }
    });
}

function setMainWindow(win) {
    _mainWindow = win;
}

module.exports = {
    register,
    setMainWindow,
    setApp,
    getScreenshotDelay,
    ensureFont,
};
