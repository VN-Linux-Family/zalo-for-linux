'use strict';

const fs = require('fs');
const path = require('path');
const { pathToFileURL, fileURLToPath } = require('url');
const {
    createStore,
    AUDIO_EXTENSIONS,
    defaultSoundUrl,
    ERROR_CODES,
    createError,
} = require('./store');

function register({ app, ipcMain, dialog, devMode, appDir }) {
    const store = createStore(app.getPath('userData'));
    if (
        !devMode ||
        typeof devMode.getStatus !== 'function' ||
        typeof devMode.setEnabled !== 'function'
    ) {
        throw new Error('Advanced Settings requires the Dev Mode plugin.');
    }
    let mainWindow = null;
    let currentLocale = 'vi';
    let setKeepRecalledHandler = null;
    let userscriptsHandler = null;

    function getWindow() {
        return mainWindow;
    }

    function assertSender(event) {
        if (
            !mainWindow ||
            mainWindow.isDestroyed() ||
            !isZaloPageUrl(mainWindow.webContents.getURL()) ||
            event.sender !== mainWindow.webContents ||
            event.senderFrame !== event.sender.mainFrame
        ) {
            throw new Error('Settings request was rejected.');
        }
    }

    function assertManagerSender(event) {
        assertSender(event);
    }

    const devicePrefsPath = path.join(app.getPath('userData'), 'zcall-devices.json');
    function readDeviceBackends() {
        try {
            const saved = JSON.parse(fs.readFileSync(devicePrefsPath, 'utf8'));
            return {
                cameraBackend: ['auto', 'v4l2', 'pipewire', 'portal'].includes(saved.cameraBackend)
                    ? saved.cameraBackend
                    : 'auto',
                audioBackend: ['auto', 'pulse', 'pipewire'].includes(saved.audioBackend)
                    ? saved.audioBackend
                    : 'auto',
            };
        } catch {
            return { cameraBackend: 'auto', audioBackend: 'auto' };
        }
    }

    function saveDeviceBackends(cameraBackend, audioBackend) {
        if (
            !['auto', 'v4l2', 'pipewire', 'portal'].includes(cameraBackend) ||
            !['auto', 'pulse', 'pipewire'].includes(audioBackend)
        ) {
            throw createError(ERROR_CODES.INVALID_VALUE);
        }
        fs.mkdirSync(path.dirname(devicePrefsPath), { recursive: true });
        let current = {};
        try {
            const saved = JSON.parse(fs.readFileSync(devicePrefsPath, 'utf8'));
            if (saved && typeof saved === 'object' && !Array.isArray(saved)) current = saved;
        } catch {
            /* A missing or malformed preference file uses defaults. */
        }
        const next = { ...current, cameraBackend, audioBackend };
        const temporary = devicePrefsPath + '.tmp';
        fs.writeFileSync(temporary, JSON.stringify(next, null, 2), { mode: 0o600 });
        fs.renameSync(temporary, devicePrefsPath);
        return { cameraBackend, audioBackend };
    }

    function dispatchRpc(method, args) {
        switch (method) {
            case 'get':
                return {
                    ...store.read(),
                    ...devMode.getStatus(),
                    ...readDeviceBackends(),
                    locale: currentLocale,
                };
            case 'saveDeviceBackends':
                return saveDeviceBackends(args[0], args[1]);
            case 'saveSound':
                return store.save(args[0], args[1]);
            case 'saveScreenshotDelay':
                return store.saveScreenshotDelay(args[0], args[1]);
            case 'setKeepRecalled':
                if (typeof setKeepRecalledHandler !== 'function')
                    throw new Error('Recalled messages handler unavailable');
                return setKeepRecalledHandler(args[0]);
            case 'setDevMode':
                if (typeof args[0] !== 'boolean')
                    throw createError(ERROR_CODES.INVALID_DEV_MODE_VALUE);
                return devMode.setEnabled(args[0]);
            case 'userscripts:list':
            case 'userscripts:save':
            case 'userscripts:remove':
            case 'userscripts:toggle':
            case 'userscripts:import-file':
                if (typeof userscriptsHandler !== 'function')
                    throw new Error('Userscripts manager unavailable.');
                return userscriptsHandler(method, args);
            case 'pickSound':
                return pickSound(args[0]);
            case 'previewSound': {
                store.validateKind(args[0]);
                const validated = store.validatePath(args[1]);
                return validated ? pathToFileURL(validated).href : defaultSoundUrl(args[0]);
            }
            default:
                throw new Error('Unknown Advanced Settings request.');
        }
    }

    if (ipcMain && typeof ipcMain.handle === 'function') {
        ipcMain.handle('linux-settings:get', (event) => {
            assertSender(event);
            return dispatchRpc('get', []);
        });
        const channels = {
            'linux-settings:save-sound': 'saveSound',
            'linux-settings:save-screenshot-delay': 'saveScreenshotDelay',
            'linux-settings:set-dev-mode': 'setDevMode',
            'linux-settings:pick-sound': 'pickSound',
            'linux-settings:preview-sound': 'previewSound',
        };
        for (const [channel, method] of Object.entries(channels)) {
            ipcMain.handle(channel, (event, ...args) => {
                assertSender(event);
                return dispatchRpc(method, args);
            });
        }
    }

    async function pickSound(kind) {
        store.validateKind(kind);
        const result = await dialog.showOpenDialog(mainWindow, {
            title: translate(kind === 'ringtone' ? 'chooseRingtone' : 'chooseRingback'),
            defaultPath: store.read()[kind] || undefined,
            properties: ['openFile'],
            filters: [{ name: translate('audioFiles'), extensions: AUDIO_EXTENSIONS }],
        });
        if (result.canceled || !result.filePaths[0]) return null;
        return store.validatePath(result.filePaths[0]);
    }

    function open() {
        if (!mainWindow || mainWindow.isDestroyed()) return;
        mainWindow.webContents
            .executeJavaScript(
                'window.__zaloAdvancedShowPanel && window.__zaloAdvancedShowPanel()',
                true,
            )
            .catch(() => {});
    }

    function closeEmbedded() {
        if (!mainWindow || mainWindow.isDestroyed()) return;
        mainWindow.webContents
            .executeJavaScript(
                'window.__zaloAdvancedHidePanel && window.__zaloAdvancedHidePanel()',
                true,
            )
            .catch(() => {});
    }

    const menuScript = fs.readFileSync(path.join(__dirname, 'inject-menu.js'), 'utf8');
    const localeMessages = require('./locale.json').messages;
    const menuMessages = JSON.stringify({
        ...localeMessages,
        ...require('../userscripts/locale.json').messages,
    });
    const translate = (key) => {
        const entry = localeMessages['advanced-settings.' + key];
        return entry ? entry[currentLocale] : key;
    };
    const zaloAppDir =
        appDir ||
        path.join(
            typeof app.getAppPath === 'function'
                ? app.getAppPath()
                : path.resolve(__dirname, '..', '..', '..'),
            'app',
        );
    const allowedZaloPages = new Set(
        ['index.html', 'child.html'].map((file) => path.resolve(zaloAppDir, 'pc-dist', file)),
    );
    const isZaloPageUrl = (url) => {
        try {
            const parsed = new URL(url);
            return (
                parsed.protocol === 'file:' &&
                !parsed.host &&
                allowedZaloPages.has(path.resolve(fileURLToPath(parsed)))
            );
        } catch (_) {
            return false;
        }
    };
    app.on('browser-window-created', (_event, win) => {
        const isZaloPage = () => isZaloPageUrl(win.webContents.getURL());
        win.on('page-title-updated', (event, title) => {
            if (!isZaloPage()) return;
            if (title === 'LINUX_ADVANCED_SETTINGS_TRIGGER') {
                event.preventDefault();
                mainWindow = win;
                open();
                return;
            }
            if (title === 'LINUX_ADVANCED_SETTINGS_CLOSE' && mainWindow === win) {
                event.preventDefault();
                closeEmbedded();
                return;
            }
            if (title.startsWith('LINUX_ADVANCED_SETTINGS_RPC:') && mainWindow === win) {
                event.preventDefault();
                const id = title.slice('LINUX_ADVANCED_SETTINGS_RPC:'.length);
                if (!/^\d+$/.test(id)) return;
                const takeRequest =
                    'window.__zaloAdvancedTakeRequest && window.__zaloAdvancedTakeRequest(' +
                    JSON.stringify(id) +
                    ')';
                Promise.resolve()
                    .then(() => win.webContents.executeJavaScript(takeRequest, true))
                    .then(
                        (request) => {
                            if (
                                !request ||
                                request.id !== id ||
                                typeof request.method !== 'string' ||
                                !Array.isArray(request.args)
                            ) {
                                return {
                                    id,
                                    error: {
                                        message: 'Invalid or expired Advanced Settings request.',
                                        code: 'ADVANCED_SETTINGS_INVALID_REQUEST',
                                    },
                                };
                            }
                            return Promise.resolve()
                                .then(() => dispatchRpc(request.method, request.args))
                                .then(
                                    (result) => ({ id, result }),
                                    (error) => ({
                                        id,
                                        error: {
                                            message: String((error && error.message) || error),
                                            code: (error && error.code) || null,
                                        },
                                    }),
                                );
                        },
                        (error) => ({
                            id,
                            error: {
                                message: String((error && error.message) || error),
                                code: (error && error.code) || null,
                            },
                        }),
                    )
                    .then((response) => {
                        if (win.isDestroyed()) return;
                        win.webContents
                            .executeJavaScript(
                                'window.__zaloAdvancedReceive && window.__zaloAdvancedReceive(' +
                                    JSON.stringify(response) +
                                    ')',
                                true,
                            )
                            .catch(() => {});
                    });
                return;
            }
        });
        win.on('closed', () => {
            if (mainWindow !== win) return;
            closeEmbedded();
            mainWindow = null;
        });
        win.webContents.on('dom-ready', () => {
            const url = win.webContents.getURL();
            if (!isZaloPageUrl(url)) return;
            if (
                path.resolve(fileURLToPath(url)) ===
                    path.resolve(zaloAppDir, 'pc-dist', 'index.html') ||
                !mainWindow ||
                mainWindow.isDestroyed()
            )
                mainWindow = win;
            const localizedMenuScript =
                'window.__zaloAdvancedSettingsMessages = ' + menuMessages + ';\n' + menuScript;
            win.webContents.executeJavaScript(localizedMenuScript, true).catch((error) => {
                console.error('[advanced-settings] Cannot inject menu:', error.message);
            });
        });
    });

    function setLocale(locale) {
        if (locale !== 'vi' && locale !== 'en') return false;
        currentLocale = locale;
        if (mainWindow && !mainWindow.isDestroyed()) {
            mainWindow.webContents
                .executeJavaScript(
                    'window.__zaloAdvancedSetLocale && window.__zaloAdvancedSetLocale(' +
                        JSON.stringify(locale) +
                        ')',
                    true,
                )
                .catch(() => {});
        }
        return true;
    }

    return {
        getWindow,
        getLocale: () => currentLocale,
        assertSender,
        assertManagerSender,
        store,
        setLocale,
        setKeepRecalledHandler: (handler) => {
            setKeepRecalledHandler = handler;
        },
        setUserscriptsHandler: (handler) => {
            userscriptsHandler = handler;
        },
        onLanguageUpdateRequest: (request) =>
            request && request.type === 'LANGUAGE_UPDATE_REQUEST' && setLocale(request.locale),
    };
}

module.exports = { register };
