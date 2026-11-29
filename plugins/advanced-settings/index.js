'use strict';

const fs = require('fs');
const path = require('path');
const { pathToFileURL } = require('url');
const { createStore, AUDIO_EXTENSIONS, defaultSoundUrl, ERROR_CODES, createError } = require('./store');

function register({ app, ipcMain, BrowserWindow, dialog, devMode }) {
  const store = createStore(app.getPath('userData'));
  if (!devMode || typeof devMode.getStatus !== 'function' || typeof devMode.setEnabled !== 'function') {
    throw new Error('Advanced Settings requires the Dev Mode plugin.');
  }
  let mainWindow = null;
  let managerWindow = null;
  let currentLocale = 'vi';
  let setKeepRecalledHandler = null;

  function getWindow() { return managerWindow && !managerWindow.isDestroyed() ? managerWindow : mainWindow; }

  function assertSender(event) {
    if (!mainWindow || mainWindow.isDestroyed() ||
        event.sender !== mainWindow.webContents || event.senderFrame !== event.sender.mainFrame) {
      throw new Error('Settings request was rejected.');
    }
  }

  function assertManagerSender(event) {
    if (!managerWindow || managerWindow.isDestroyed() ||
        event.sender !== managerWindow.webContents || event.senderFrame !== event.sender.mainFrame) {
      throw new Error('Settings request was rejected.');
    }
  }

  function dispatchRpc(method, args) {
    switch (method) {
      case 'get':
        return { ...store.read(), ...devMode.getStatus(), locale: currentLocale };
      case 'saveSound':
        return store.save(args[0], args[1]);
      case 'saveScreenshotDelay':
        return store.saveScreenshotDelay(args[0], args[1]);
      case 'setKeepRecalled':
        if (typeof setKeepRecalledHandler !== 'function') throw new Error('Recalled messages handler unavailable');
        return setKeepRecalledHandler(args[0]);
      case 'setDevMode':
        if (typeof args[0] !== 'boolean') throw createError(ERROR_CODES.INVALID_DEV_MODE_VALUE);
        return devMode.setEnabled(args[0]);
      case 'openUserscripts':
        openUserscriptsManager();
        return true;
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
      if (managerWindow && !managerWindow.isDestroyed() &&
          event.sender === managerWindow.webContents && event.senderFrame === event.sender.mainFrame) {
        return { locale: currentLocale };
      }
      assertSender(event);
      return dispatchRpc('get', []);
    });
    const channels = {
      'linux-settings:save-sound': 'saveSound',
      'linux-settings:save-screenshot-delay': 'saveScreenshotDelay',
      'linux-settings:set-dev-mode': 'setDevMode',
      'linux-settings:pick-sound': 'pickSound',
      'linux-settings:preview-sound': 'previewSound'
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
      filters: [{ name: translate('audioFiles'), extensions: AUDIO_EXTENSIONS }]
    });
    if (result.canceled || !result.filePaths[0]) return null;
    return store.validatePath(result.filePaths[0]);
  }

  function open() {
    if (!mainWindow || mainWindow.isDestroyed()) return;
    mainWindow.webContents.executeJavaScript('window.__zaloAdvancedShowPanel && window.__zaloAdvancedShowPanel()', true).catch(() => {});
  }

  function closeEmbedded() {
    if (!mainWindow || mainWindow.isDestroyed()) return;
    mainWindow.webContents.executeJavaScript('window.__zaloAdvancedHidePanel && window.__zaloAdvancedHidePanel()', true).catch(() => {});
  }

  function openUserscriptsManager() {
    if (managerWindow && !managerWindow.isDestroyed()) {
      if (managerWindow.isMinimized()) managerWindow.restore();
      managerWindow.show();
      managerWindow.focus();
      return;
    }
    managerWindow = new BrowserWindow({
      parent: mainWindow && !mainWindow.isDestroyed() ? mainWindow : undefined,
      width: 980,
      height: 680,
      minWidth: 760,
      minHeight: 520,
      title: translate('userscriptsTitle'),
      webPreferences: {
        preload: path.join(__dirname, 'preload.js'),
        contextIsolation: true,
        nodeIntegration: false,
        sandbox: false
      }
    });
    managerWindow.setMenuBarVisibility(false);
    if (managerWindow.removeMenu) managerWindow.removeMenu();
    managerWindow.webContents.on('will-navigate', (event) => event.preventDefault());
    managerWindow.webContents.setWindowOpenHandler(() => ({ action: 'deny' }));
    managerWindow.loadFile(path.join(__dirname, '..', 'userscripts', 'manager.html'));
    managerWindow.on('closed', () => { managerWindow = null; });
  }




  const menuScript = fs.readFileSync(path.join(__dirname, 'inject-menu.js'), 'utf8');
  const localeMessages = require('./locale.json').messages;
  const menuMessages = JSON.stringify(localeMessages);
  const translate = (key) => { const entry = localeMessages['advanced-settings.' + key]; return entry ? entry[currentLocale] : key; };
  app.on('browser-window-created', (_event, win) => {
    const isZaloPage = () => /\/pc-dist\/(index|child)\.html(?:[?#]|$)/.test(win.webContents.getURL());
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
        let request;
        try { request = JSON.parse(decodeURIComponent(title.slice('LINUX_ADVANCED_SETTINGS_RPC:'.length))); }
        catch (_) { return; }
        if (!request || typeof request.id !== 'string' || typeof request.method !== 'string' || !Array.isArray(request.args)) return;
        Promise.resolve().then(() => dispatchRpc(request.method, request.args)).then(
          (result) => ({ id: request.id, result }),
          (error) => ({ id: request.id, error: { message: String(error && error.message || error), code: error && error.code || null } })
        ).then((response) => {
          if (win.isDestroyed()) return;
          win.webContents.executeJavaScript('window.__zaloAdvancedReceive && window.__zaloAdvancedReceive(' + JSON.stringify(response) + ')', true).catch(() => {});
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
      if (!isZaloPage()) return;
      if (/\/pc-dist\/index\.html(?:[?#]|$)/.test(win.webContents.getURL()) || !mainWindow || mainWindow.isDestroyed()) mainWindow = win;
      const localizedMenuScript = 'window.__zaloAdvancedSettingsMessages = ' + menuMessages + ';\n' + menuScript;
      win.webContents.executeJavaScript(localizedMenuScript, true).catch((error) => {
        console.error('[advanced-settings] Cannot inject menu:', error.message);
      });
    });
  });

  function setLocale(locale) {
    if (locale !== 'vi' && locale !== 'en') return false;
    currentLocale = locale;
    if (mainWindow && !mainWindow.isDestroyed()) {
      mainWindow.webContents.executeJavaScript('window.__zaloAdvancedSetLocale && window.__zaloAdvancedSetLocale(' + JSON.stringify(locale) + ')', true).catch(() => {});
    }
    if (managerWindow && !managerWindow.isDestroyed()) managerWindow.webContents.send('linux-settings:language-update', locale);
    return true;
  }

  return { getWindow, getLocale: () => currentLocale, assertSender, assertManagerSender, store, setLocale, setKeepRecalledHandler: (handler) => { setKeepRecalledHandler = handler; }, onLanguageUpdateRequest: (request) => request && request.type === 'LANGUAGE_UPDATE_REQUEST' && setLocale(request.locale) };
}

module.exports = { register };
