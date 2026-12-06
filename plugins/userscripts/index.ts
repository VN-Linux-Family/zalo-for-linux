// @ts-nocheck
'use strict';

const crypto = require('crypto');
const fs = require('fs');
const path = require('path');
const { fileURLToPath } = require('url');

const MAX_SCRIPT_SIZE = 2 * 1024 * 1024;
const ERROR_CODES = Object.freeze({
    EMPTY_SCRIPT: 'USERSCRIPTS_EMPTY_SCRIPT',
    SCRIPT_TOO_LARGE: 'USERSCRIPTS_SCRIPT_TOO_LARGE',
    NAME_TOO_LONG: 'USERSCRIPTS_NAME_TOO_LONG',
    SCRIPT_NOT_FOUND: 'USERSCRIPTS_SCRIPT_NOT_FOUND',
});
function createError(code) {
    const error = new Error(code);
    error.code = code;
    return error;
}
const localeMessages = require('./locale.json').messages;
const translate = (key, locale) => {
    const entry = localeMessages['userscripts.' + key];
    return entry ? entry[locale === 'en' ? 'en' : 'vi'] : key;
};
const IPC = {
    list: 'userscripts:list',
    save: 'userscripts:save',
    remove: 'userscripts:remove',
    toggle: 'userscripts:toggle',
    importFile: 'userscripts:import-file',
};

let advancedSettings;
let storePath;
let injectedDialog;
let allowedZaloPages = new Set();

function parseMetadata(code) {
    const metadata = {};
    const block = String(code).match(/\/\/\s*==UserScript==([\s\S]*?)\/\/\s*==\/UserScript==/i);
    if (!block) return metadata;

    const lines = block[1].split(/\r?\n/);
    for (const line of lines) {
        const match = line.match(/^\s*\/\/\s*@([\w:-]+)\s+(.+?)\s*$/);
        if (!match) continue;
        const key = match[1].toLowerCase();
        const value = match[2];
        if (metadata[key] === undefined) metadata[key] = value;
        else if (Array.isArray(metadata[key])) metadata[key].push(value);
        else metadata[key] = [metadata[key], value];
    }
    return metadata;
}

function metadataValues(metadata, key) {
    if (metadata[key] === undefined) return [];
    return Array.isArray(metadata[key]) ? metadata[key] : [metadata[key]];
}

function firstMetadataValue(metadata, key) {
    return metadataValues(metadata, key)[0] || '';
}

function normalizeScript(input, existing) {
    const code = typeof input.code === 'string' ? input.code : '';
    if (!code.trim()) throw createError(ERROR_CODES.EMPTY_SCRIPT);
    if (Buffer.byteLength(code, 'utf8') > MAX_SCRIPT_SIZE) {
        throw createError(ERROR_CODES.SCRIPT_TOO_LARGE);
    }

    const metadata = parseMetadata(code);
    const suppliedName = typeof input.name === 'string' ? input.name.trim() : '';
    const name =
        suppliedName ||
        firstMetadataValue(metadata, 'name') ||
        (existing && existing.name) ||
        'Untitled userscript';
    if (name.length > 160) throw createError(ERROR_CODES.NAME_TOO_LONG);

    return {
        id: existing ? existing.id : crypto.randomBytes(16).toString('hex'),
        name,
        description: firstMetadataValue(metadata, 'description'),
        version: firstMetadataValue(metadata, 'version'),
        enabled:
            typeof input.enabled === 'boolean' ? input.enabled : existing ? existing.enabled : true,
        code,
        metadata,
        createdAt: existing ? existing.createdAt : new Date().toISOString(),
        updatedAt: new Date().toISOString(),
    };
}

function readScripts() {
    let parsed;
    try {
        parsed = JSON.parse(fs.readFileSync(storePath, 'utf8'));
    } catch (error) {
        if (error.code === 'ENOENT') return [];
        console.error('Cannot read userscripts:', error);
        throw new Error('Cannot read Userscripts store; refusing to overwrite it.');
    }
    if (
        !parsed ||
        !Array.isArray(parsed.scripts) ||
        parsed.scripts.some(
            (script) =>
                !script ||
                typeof script !== 'object' ||
                Array.isArray(script) ||
                typeof script.id !== 'string' ||
                typeof script.name !== 'string' ||
                typeof script.code !== 'string' ||
                typeof script.enabled !== 'boolean',
        )
    ) {
        throw new Error('Invalid Userscripts store; refusing to overwrite it.');
    }
    if (parsed.version !== undefined && parsed.version !== 1) {
        throw new Error('Unsupported Userscripts store version; refusing to overwrite it.');
    }
    return parsed.scripts;
}

async function writeScripts(scripts) {
    await fs.promises.mkdir(path.dirname(storePath), { recursive: true });
    const temporaryPath =
        storePath + '.' + process.pid + '.' + crypto.randomBytes(8).toString('hex') + '.tmp';
    let handle;
    let failure = null;
    try {
        handle = await fs.promises.open(temporaryPath, 'wx', 0o600);
        await handle.chmod(0o600);
        // The store is machine-managed data, not a hand-edited config file. Compact
        // JSON cuts disk I/O for large source files; async writes keep Electron's
        // main event loop responsive while the durable atomic replacement finishes.
        await handle.writeFile(JSON.stringify({ version: 1, scripts }), 'utf8');
        await handle.sync();
        await handle.close();
        handle = null;
        await fs.promises.rename(temporaryPath, storePath);
    } catch (error) {
        failure = error;
    }
    if (handle) await handle.close();
    try {
        await fs.promises.unlink(temporaryPath);
    } catch (error) {
        if (error.code !== 'ENOENT') throw error;
    }
    if (failure) throw failure;
}

function publicScript(script) {
    return {
        id: script.id,
        name: script.name,
        description: script.description,
        version: script.version,
        enabled: script.enabled,
        code: script.code,
        createdAt: script.createdAt,
        updatedAt: script.updatedAt,
    };
}

function assertManagerSender(event) {
    advancedSettings.assertManagerSender(event);
}

function globToRegExp(glob) {
    const escaped = glob.replace(/[.+?^${}()|[\]\\]/g, '\\$&').replace(/\*/g, '.*');
    return new RegExp('^' + escaped + '$');
}

function scriptMatches(script, realUrl) {
    const metadata = script.metadata || parseMetadata(script.code);
    // Desktop Zalo is loaded from a local file. This alias lets normal Zalo-web
    // @match rules work for imported Tampermonkey scripts.
    const urls = [realUrl, 'https://chat.zalo.me/'];
    const includes = [...metadataValues(metadata, 'match'), ...metadataValues(metadata, 'include')];
    const excludes = [
        ...metadataValues(metadata, 'exclude-match'),
        ...metadataValues(metadata, 'exclude'),
    ];
    const test = (pattern) => {
        try {
            if (pattern === '<all_urls>') return true;
            if (pattern.startsWith('/') && pattern.lastIndexOf('/') > 0) {
                const lastSlash = pattern.lastIndexOf('/');
                const expression = new RegExp(
                    pattern.slice(1, lastSlash),
                    pattern.slice(lastSlash + 1),
                );
                return urls.some((url) => expression.test(url));
            }
            return urls.some((url) => globToRegExp(pattern).test(url));
        } catch (_) {
            return false;
        }
    };
    if (excludes.some(test)) return false;
    return includes.length === 0 || includes.some(test);
}

function isZaloPageUrl(url) {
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
}

function buildExecution(script) {
    const info = {
        script: {
            name: script.name,
            version: script.version || '',
            description: script.description || '',
        },
        scriptHandler: 'Zalo for Linux Userscripts',
        version: '1.0.0',
    };
    const namespace = 'zalux-userscript:' + script.id + ':';
    const sourceName = script.name.replace(/[^a-z0-9_.-]+/gi, '-').slice(0, 80) || script.id;

    return `(function () {
    const GM_info = ${JSON.stringify(info)};
    const unsafeWindow = window;
    const prefix = ${JSON.stringify(namespace)};
    const GM_getValue = (key, fallback) => {
      const value = localStorage.getItem(prefix + key);
      if (value === null) return fallback;
      try { return JSON.parse(value); } catch (_) { return fallback; }
    };
    const GM_setValue = (key, value) => localStorage.setItem(prefix + key, JSON.stringify(value));
    const GM_deleteValue = (key) => localStorage.removeItem(prefix + key);
    const GM_listValues = () => Object.keys(localStorage)
      .filter((key) => key.startsWith(prefix)).map((key) => key.slice(prefix.length));
    const GM_addStyle = (css) => {
      const style = document.createElement('style');
      style.textContent = css;
      (document.head || document.documentElement).appendChild(style);
      return style;
    };
    try {
      (function (GM_info, unsafeWindow, GM_getValue, GM_setValue, GM_deleteValue, GM_listValues, GM_addStyle) {
${script.code}
      })(GM_info, unsafeWindow, GM_getValue, GM_setValue, GM_deleteValue, GM_listValues, GM_addStyle);
    } catch (error) {
      console.error('[Userscript: ${sourceName}]', error);
    }
  })();\n//# sourceURL=userscript://${sourceName}.user.js`;
}

function runEnabledScripts(win) {
    if (!win || win.isDestroyed()) return;
    const url = win.webContents.getURL();
    if (!isZaloPageUrl(url)) return;

    let scripts;
    try {
        scripts = readScripts();
    } catch (error) {
        console.error(
            '[Userscripts] Skipping script injection because the store is unavailable:',
            error.message,
        );
        return;
    }
    for (const script of scripts) {
        if (!script.enabled || !scriptMatches(script, url)) continue;
        win.webContents.executeJavaScript(buildExecution(script), true).catch((error) => {
            console.error(`Userscript "${script.name}" failed:`, error);
        });
    }
}

function registerIpc(ipcMain) {
    ipcMain.handle(IPC.list, (event) => {
        assertManagerSender(event);
        return dispatch('userscripts:list', []);
    });
    ipcMain.handle(IPC.save, (event, input) => {
        assertManagerSender(event);
        return dispatch('userscripts:save', [input]);
    });
    ipcMain.handle(IPC.remove, (event, id) => {
        assertManagerSender(event);
        return dispatch('userscripts:remove', [id]);
    });
    ipcMain.handle(IPC.toggle, (event, id, enabled) => {
        assertManagerSender(event);
        return dispatch('userscripts:toggle', [id, enabled]);
    });
    ipcMain.handle(IPC.importFile, async (event) => {
        assertManagerSender(event);
        return dispatch('userscripts:import-file', []);
    });
}

function dispatch(method, args) {
    if (method === 'userscripts:list') return readScripts().map(publicScript);
    if (method === 'userscripts:save') {
        const input = args[0] || {};
        const scripts = readScripts();
        const index = input.id ? scripts.findIndex((script) => script.id === input.id) : -1;
        if (input.id && index < 0) throw createError(ERROR_CODES.SCRIPT_NOT_FOUND);
        const saved = normalizeScript(input, index >= 0 ? scripts[index] : null);
        if (index >= 0) scripts[index] = saved;
        else scripts.unshift(saved);
        const result = publicScript(saved);
        delete result.code;
        return writeScripts(scripts).then(() => result);
    }
    if (method === 'userscripts:remove') {
        const id = args[0];
        const scripts = readScripts();
        const next = scripts.filter((script) => script.id !== id);
        if (next.length === scripts.length) throw createError(ERROR_CODES.SCRIPT_NOT_FOUND);
        return writeScripts(next).then(() => true);
    }
    if (method === 'userscripts:toggle') {
        const [id, enabled] = args;
        if (typeof enabled !== 'boolean')
            throw new TypeError('Userscripts enabled state must be a boolean.');
        const scripts = readScripts();
        const script = scripts.find((item) => item.id === id);
        if (!script) throw createError(ERROR_CODES.SCRIPT_NOT_FOUND);
        script.enabled = enabled;
        script.updatedAt = new Date().toISOString();
        return writeScripts(scripts).then(() => publicScript(script));
    }
    if (method === 'userscripts:import-file') {
        const activeDialog =
            injectedDialog ||
            (() => {
                try {
                    return require('electron').dialog;
                } catch (_) {
                    return null;
                }
            })();
        if (!activeDialog) return Promise.resolve(null);
        return activeDialog
            .showOpenDialog(advancedSettings.getWindow(), {
                title: translate('importDialogTitle', advancedSettings.getLocale()),
                properties: ['openFile'],
                filters: [
                    {
                        name: translate('importFileType', advancedSettings.getLocale()),
                        extensions: ['js'],
                    },
                    {
                        name: translate('allFiles', advancedSettings.getLocale()),
                        extensions: ['*'],
                    },
                ],
            })
            .then((result) => {
                if (result.canceled || !result.filePaths[0]) return null;
                const stat = fs.statSync(result.filePaths[0]);
                if (stat.size > MAX_SCRIPT_SIZE) throw createError(ERROR_CODES.SCRIPT_TOO_LARGE);
                const code = fs.readFileSync(result.filePaths[0], 'utf8');
                const metadata = parseMetadata(code);
                return {
                    code,
                    suggestedName:
                        firstMetadataValue(metadata, 'name') ||
                        path.basename(result.filePaths[0], '.js'),
                };
            });
    }
    throw new Error('Unknown Userscripts request.');
}

function register({ app, ipcMain, advancedSettings: settings, dialog, appDir }) {
    advancedSettings = settings;
    if (dialog) injectedDialog = dialog;
    const zaloAppDir =
        appDir ||
        path.join(
            typeof app.getAppPath === 'function'
                ? app.getAppPath()
                : path.resolve(__dirname, '..', '..', '..'),
            'app',
        );
    allowedZaloPages = new Set(
        ['index.html', 'child.html'].map((file) => path.resolve(zaloAppDir, 'pc-dist', file)),
    );
    storePath = path.join(app.getPath('userData'), 'userscripts.json');
    registerIpc(ipcMain);
    if (advancedSettings && typeof advancedSettings.setUserscriptsHandler === 'function') {
        advancedSettings.setUserscriptsHandler(dispatch);
    }

    app.on('browser-window-created', (_event, win) => {
        win.webContents.on('dom-ready', () => {
            const url = win.webContents.getURL();
            if (!isZaloPageUrl(url)) return;
            runEnabledScripts(win);
        });
    });
}

module.exports = {
    register,
    parseMetadata,
    scriptMatches,
    normalizeScript,
    buildExecution,
    ERROR_CODES,
};
