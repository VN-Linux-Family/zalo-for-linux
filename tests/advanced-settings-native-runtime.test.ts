// @ts-nocheck
'use strict';

const assert = require('node:assert/strict');
const { EventEmitter } = require('node:events');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const test = require('node:test');
const { pathToFileURL } = require('node:url');
const vm = require('node:vm');
const { register } = require('../plugins/advanced-settings');
const userscriptsPlugin = require('../plugins/userscripts');
const { ROOT } = require('../scripts/utils/paths');

const pcDistDirectory = path.join(ROOT, 'app', 'pc-dist');

async function waitForValue(read, message, timeoutMs = 5000) {
    const deadline = Date.now() + timeoutMs;
    for (;;) {
        const value = read();
        if (value) return value;
        if (Date.now() >= deadline) assert.fail(message);
        await new Promise((resolve) => setTimeout(resolve, 10));
    }
}

function findPcDistAsset(pattern) {
    if (!fs.existsSync(pcDistDirectory)) return null;
    return fs.readdirSync(pcDistDirectory).find((name) => pattern.test(name)) || null;
}

test('Advanced Settings and Userscripts inject from the external AppImage app directory', () => {
    const runtimeDir = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-appimage-layout-'));
    const appDir = path.join(runtimeDir, 'app');
    const userData = path.join(runtimeDir, 'user-data');
    const pagePath = path.join(appDir, 'pc-dist', 'index.html');
    fs.mkdirSync(path.dirname(pagePath), { recursive: true });
    fs.mkdirSync(userData, { recursive: true });
    fs.writeFileSync(pagePath, '<!doctype html>');

    try {
        const app = new EventEmitter();
        app.getPath = () => userData;
        app.getAppPath = () => path.join(runtimeDir, 'resources', 'app.asar');
        const handlers = new Map();
        const ipcMain = { handle: (channel, handler) => handlers.set(channel, handler) };
        const injected = [];
        const webContents = new EventEmitter();
        webContents.mainFrame = {};
        webContents.getURL = () => pathToFileURL(pagePath).href;
        webContents.executeJavaScript = (source) => {
            injected.push(source);
            return Promise.resolve();
        };
        const win = new EventEmitter();
        win.webContents = webContents;
        win.isDestroyed = () => false;
        const advancedSettings = register({
            app,
            ipcMain,
            appDir,
            devMode: { getStatus: () => ({}), setEnabled: async () => ({}) },
        });
        const script = userscriptsPlugin.normalizeScript({
            name: 'AppImage fixture',
            code: '// ==UserScript==\n// @match https://chat.zalo.me/*\n// ==/UserScript==\nconsole.log("appimage");',
        });
        fs.writeFileSync(
            path.join(userData, 'userscripts.json'),
            JSON.stringify({ version: 1, scripts: [script] }),
        );
        userscriptsPlugin.register({ app, ipcMain, advancedSettings, appDir });

        app.emit('browser-window-created', {}, win);
        webContents.emit('dom-ready');

        assert.equal(
            advancedSettings.getWindow(),
            win,
            'the packaged Zalo index page is accepted as the native Settings window',
        );
        assert.ok(
            injected.some((source) => source.includes('__zaloAdvancedMenuInstalled')),
            'Advanced Settings injects its native menu into the packaged renderer',
        );
        assert.ok(
            injected.some((source) => source.includes('console.log("appimage")')),
            'Userscripts injects enabled scripts into the same packaged renderer',
        );
    } finally {
        fs.rmSync(runtimeDir, { recursive: true, force: true });
    }
});

test('native Settings RPC attaches to the Zalo window after DOM ready', async () => {
    const userData = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-advanced-settings-'));
    const app = new EventEmitter();
    app.getPath = () => userData;
    app.getAppPath = () => '/';
    const calls = [];
    const rpcRequests = new Map();
    const handlers = new Map();
    const ipcMain = { handle: (channel, handler) => handlers.set(channel, handler) };
    const webContents = new EventEmitter();
    webContents.mainFrame = {};
    let currentUrl = 'file:///app/pc-dist/index.html';
    webContents.getURL = () => currentUrl;
    webContents.executeJavaScript = (source) => {
        calls.push(source);
        const match = source.match(/__zaloAdvancedTakeRequest\("(\d+)"\)/);
        if (match) {
            const request = rpcRequests.get(match[1]) || null;
            rpcRequests.delete(match[1]);
            return Promise.resolve(request);
        }
        return Promise.resolve();
    };
    const win = new EventEmitter();
    win.webContents = webContents;
    win.isDestroyed = () => false;
    const managerWindows = [];
    class MockBrowserWindow extends EventEmitter {
        constructor(options) {
            super();
            this.options = options;
            this.webContents = new EventEmitter();
            this.webContents.mainFrame = {};
            this.webContents.setWindowOpenHandler = () => {};
            this.webContents.send = () => {};
            this.isDestroyed = () => false;
            this.setMenuBarVisibility = () => {};
            this.removeMenu = () => {};
            this.loadFile = (file) => {
                this.loadedFile = file;
                return Promise.resolve();
            };
            managerWindows.push(this);
        }
        show() {}
        focus() {}
        isMinimized() {
            return false;
        }
    }
    const plugin = register({
        app,
        ipcMain,
        BrowserWindow: MockBrowserWindow,
        dialog: {},
        devMode: {
            getStatus: () => ({ devModeEnabled: false, devModeForced: false }),
            setEnabled: async () => ({}),
        },
    });

    app.emit('browser-window-created', {}, win);
    webContents.emit('dom-ready');
    assert.equal(plugin.getWindow(), win);
    const spoofedContents = new EventEmitter();
    spoofedContents.mainFrame = {};
    spoofedContents.getURL = () => 'https://attacker.example/pc-dist/index.html';
    spoofedContents.executeJavaScript = (source) => {
        calls.push('SPOOFED:' + source);
        return Promise.resolve();
    };
    const spoofedWindow = new EventEmitter();
    spoofedWindow.webContents = spoofedContents;
    spoofedWindow.isDestroyed = () => false;
    app.emit('browser-window-created', {}, spoofedWindow);
    spoofedContents.emit('dom-ready');
    assert.strictEqual(
        plugin.getWindow(),
        win,
        'an external origin with a spoofed /pc-dist/index.html path cannot replace the authenticated Zalo window',
    );
    let spoofedTitlePrevented = false;
    spoofedWindow.emit(
        'page-title-updated',
        {
            preventDefault() {
                spoofedTitlePrevented = true;
            },
        },
        'LINUX_ADVANCED_SETTINGS_TRIGGER',
    );
    assert.equal(
        spoofedTitlePrevented,
        false,
        'external-origin windows cannot trigger the embedded Settings panel',
    );
    assert.throws(
        () =>
            plugin.assertSender({
                sender: spoofedContents,
                senderFrame: spoofedContents.mainFrame,
            }),
        /Settings request was rejected/,
        'a spoofed external frame cannot pass the Settings RPC sender check',
    );
    currentUrl = 'https://attacker.example/pc-dist/index.html';
    assert.throws(
        () => plugin.assertSender({ sender: webContents, senderFrame: webContents.mainFrame }),
        /Settings request was rejected/,
        'a previously trusted Zalo window loses RPC trust if it navigates away to an external origin',
    );
    currentUrl = 'file:///app/pc-dist/index.html';
    assert.ok(
        calls.some(
            (source) =>
                source.includes('__zaloAdvancedSettingsMessages') &&
                source.includes('__zaloAdvancedMenuInstalled'),
        ),
        'the renderer receives only the localized native menu script; Zalo already owns its stylesheet',
    );
    assert.equal(
        fs.existsSync(path.join(__dirname, '../plugins/advanced-settings/settings.css')),
        false,
        'Advanced Settings must not ship or inject a plugin-owned stylesheet',
    );

    rpcRequests.set('1', { id: '1', method: 'get', args: [] });
    let prevented = false;
    win.emit(
        'page-title-updated',
        {
            preventDefault: () => {
                prevented = true;
            },
        },
        'LINUX_ADVANCED_SETTINGS_RPC:1',
    );
    await new Promise((resolve) => setImmediate(resolve));
    await new Promise((resolve) => setImmediate(resolve));

    assert.equal(prevented, true);
    const response = calls.find((source) => source.startsWith('window.__zaloAdvancedReceive &&'));
    assert.ok(response, 'main process should return the RPC result to the renderer');
    assert.match(response, /"id":"1"/);
    assert.match(response, /"zcapDelayWithZalo":0/);
    assert.match(response, /"keepRecalled":false/);

    assert.equal(
        managerWindows.length,
        0,
        'Userscripts opens as an embedded Settings subpage without a separate window',
    );
    assert.equal(plugin.getWindow(), win);
    const importFile = path.join(userData, 'imported.user.js');
    const oversizedImportFile = path.join(userData, 'oversized.user.js');
    const missingImportFile = path.join(userData, 'missing.user.js');
    const importedCode =
        '// ==UserScript==\n// @name Imported fixture\n// @version 1.0\n// ==/UserScript==\nconsole.log("fixture");';
    fs.writeFileSync(importFile, importedCode);
    fs.writeFileSync(oversizedImportFile, Buffer.alloc(2 * 1024 * 1024 + 1));
    let importDialogCalls = 0;
    const importDialogResults = [
        { canceled: false, filePaths: [importFile] },
        { canceled: true, filePaths: [] },
        { canceled: false, filePaths: [oversizedImportFile] },
        { canceled: false, filePaths: [missingImportFile] },
    ];
    const importDialog = {
        showOpenDialog: async (parent, options) => {
            importDialogCalls += 1;
            assert.equal(
                parent,
                win,
                'the Userscripts import dialog is parented to the Zalo window',
            );
            assert.deepEqual(options.properties, ['openFile']);
            return importDialogResults.shift();
        },
    };
    userscriptsPlugin.register({ app, ipcMain, advancedSettings: plugin, dialog: importDialog });
    assert.ok(handlers.has('linux-settings:get'));
    assert.equal(
        handlers.has('linux-settings:set-keep-recalled'),
        false,
        'recalled messages owns its existing IPC channel',
    );
    rpcRequests.set('2', { id: '2', method: 'userscripts:list', args: [] });
    win.emit('page-title-updated', { preventDefault() {} }, 'LINUX_ADVANCED_SETTINGS_RPC:2');
    await new Promise((resolve) => setImmediate(resolve));
    await new Promise((resolve) => setImmediate(resolve));
    assert.ok(
        calls.some((source) => source.includes('"id":"2"') && source.includes('"result":[]')),
        'the embedded renderer reaches the Userscripts plugin through the authenticated Advanced Settings RPC',
    );
    const mainEvent = { sender: webContents, senderFrame: webContents.mainFrame };
    const untrustedEvent = { sender: {}, senderFrame: {} };
    for (const channel of [
        'linux-settings:save-sound',
        'linux-settings:save-screenshot-delay',
        'linux-settings:set-dev-mode',
        'linux-settings:pick-sound',
        'linux-settings:preview-sound',
    ]) {
        assert.throws(
            () => handlers.get(channel)(untrustedEvent),
            /Settings request was rejected/,
            channel + ' rejects an untrusted renderer',
        );
    }
    assert.doesNotThrow(
        () => plugin.assertSender(mainEvent),
        'the authenticated Zalo main frame owns Settings RPC',
    );
    for (const channel of [
        'userscripts:list',
        'userscripts:save',
        'userscripts:remove',
        'userscripts:toggle',
    ]) {
        const handler = handlers.get(channel);
        assert.equal(typeof handler, 'function', channel + ' is registered');
        assert.throws(
            () => handler({ sender: {}, senderFrame: {} }),
            /Settings request was rejected/,
            channel + ' rejects an untrusted sender',
        );
    }
    await assert.rejects(
        handlers.get('userscripts:import-file')({ sender: {}, senderFrame: {} }),
        /Settings request was rejected/,
        'userscripts:import-file rejects an untrusted sender before opening a dialog',
    );
    assert.deepEqual(
        handlers.get('userscripts:list')(mainEvent),
        [],
        'the authenticated Zalo main frame can list userscripts',
    );
    const managerEvent = mainEvent;
    const imported = await handlers.get('userscripts:import-file')(managerEvent);
    assert.deepEqual(
        imported,
        { code: importedCode, suggestedName: 'Imported fixture' },
        'the authenticated manager main frame can import a bounded JavaScript fixture',
    );
    assert.equal(
        await handlers.get('userscripts:import-file')(managerEvent),
        null,
        'cancelling the authenticated import dialog returns null without creating a record',
    );
    await assert.rejects(
        handlers.get('userscripts:import-file')(managerEvent),
        (error) => error.code === userscriptsPlugin.ERROR_CODES.SCRIPT_TOO_LARGE,
        'an oversized file is rejected before its contents are read',
    );
    await assert.rejects(
        handlers.get('userscripts:import-file')(managerEvent),
        (error) => error.code === 'ENOENT',
        'a file that disappears after selection reports its filesystem read failure',
    );
    assert.equal(importDialogCalls, 4, 'only authenticated import requests open the native dialog');
    assert.throws(
        () => handlers.get('userscripts:save')(managerEvent, { name: 'Empty', code: '' }),
        (error) => error.code === userscriptsPlugin.ERROR_CODES.EMPTY_SCRIPT,
        'save rejects an empty userscript with its stable validation error',
    );
    assert.throws(
        () => handlers.get('userscripts:remove')(managerEvent, 'missing-script'),
        (error) => error.code === userscriptsPlugin.ERROR_CODES.SCRIPT_NOT_FOUND,
        'remove rejects an unknown script without changing the list',
    );
    assert.throws(
        () => handlers.get('userscripts:toggle')(managerEvent, 'missing-script', false),
        (error) => error.code === userscriptsPlugin.ERROR_CODES.SCRIPT_NOT_FOUND,
        'toggle rejects an unknown script without changing the list',
    );
    const userscriptsFile = path.join(userData, 'userscripts.json');
    const staleTemporaryFile = userscriptsFile + '.tmp';
    fs.writeFileSync(staleTemporaryFile, 'stale temporary data');
    fs.chmodSync(staleTemporaryFile, 0o644);
    const savedScript = await handlers.get('userscripts:save')(managerEvent, {
        name: 'Fixture script',
        code: imported.code,
    });
    assert.equal(savedScript.name, 'Fixture script');
    assert.ok(savedScript.id, 'save returns the newly persisted script identity');
    assert.equal(
        handlers.get('userscripts:list')(managerEvent).length,
        1,
        'the authenticated manager main frame can list its saved script',
    );
    assert.equal(
        fs.statSync(userscriptsFile).mode & 0o777,
        0o600,
        'the atomically published Userscripts store always has owner-only permissions',
    );
    assert.equal(
        fs.statSync(staleTemporaryFile).mode & 0o777,
        0o644,
        'a pre-existing predictable .tmp file is neither reused nor exposed by the atomic writer',
    );
    assert.throws(
        () => handlers.get('userscripts:toggle')(managerEvent, savedScript.id, 'false'),
        /enabled state must be a boolean/,
        'toggle rejects string booleans instead of coercing "false" to true',
    );
    assert.equal(
        handlers.get('userscripts:list')(managerEvent)[0].enabled,
        true,
        'an invalid toggle value leaves the persisted enabled state unchanged',
    );
    const toggledScript = await handlers.get('userscripts:toggle')(
        managerEvent,
        savedScript.id,
        false,
    );
    assert.equal(
        toggledScript.enabled,
        false,
        'the authenticated manager main frame can toggle a script off',
    );
    assert.equal(
        handlers.get('userscripts:list')(managerEvent)[0].enabled,
        false,
        'the toggle result is persisted for subsequent list calls',
    );
    assert.equal(
        await handlers.get('userscripts:remove')(managerEvent, savedScript.id),
        true,
        'the authenticated manager main frame can remove its script',
    );
    assert.deepEqual(
        handlers.get('userscripts:list')(managerEvent),
        [],
        'remove persists an empty manager list',
    );

    const largeCode =
        '// ==UserScript==\n// @name Main bridge large fixture\n// ==/UserScript==\n/*' +
        'y'.repeat(1024 * 1024) +
        '*/';
    rpcRequests.set('3', {
        id: '3',
        method: 'userscripts:save',
        args: [{ name: 'Main bridge large fixture', code: largeCode }],
    });
    win.emit('page-title-updated', { preventDefault() {} }, 'LINUX_ADVANCED_SETTINGS_RPC:3');
    const largeSaveResponse = await waitForValue(
        () =>
            calls.find(
                (source) =>
                    source.includes('window.__zaloAdvancedReceive &&') &&
                    source.includes('"id":"3"'),
            ),
        'the main process acknowledges a large renderer request',
    );
    assert.ok(
        !largeSaveResponse.includes(largeCode.slice(-128)),
        'the save acknowledgement omits source already held by the renderer',
    );
    const largeSavedScript = handlers.get('userscripts:list')(managerEvent)[0];
    assert.equal(largeSavedScript.code, largeCode, 'the large source is persisted byte-for-byte');
    assert.equal(
        Object.hasOwn(
            JSON.parse(largeSaveResponse.slice(largeSaveResponse.indexOf('(') + 1, -1)).result,
            'code',
        ),
        false,
        'the large save response contains metadata only, avoiding a second multi-megabyte renderer transfer',
    );
    await handlers.get('userscripts:remove')(managerEvent, largeSavedScript.id);
    win.emit('page-title-updated', { preventDefault() {} }, 'LINUX_ADVANCED_SETTINGS_RPC:999');
    await new Promise((resolve) => setImmediate(resolve));
    assert.ok(
        calls.some(
            (source) =>
                source.includes('"id":"999"') &&
                source.includes('ADVANCED_SETTINGS_INVALID_REQUEST'),
        ),
        'a missing renderer request receives an immediate error instead of waiting for the renderer timeout',
    );

    fs.writeFileSync(userscriptsFile, '{broken json');
    const corruptStoreErrors = [];
    const originalConsoleError = console.error;
    console.error = (...args) => corruptStoreErrors.push(args);
    try {
        assert.throws(
            () => handlers.get('userscripts:list')(managerEvent),
            /Cannot read Userscripts store/,
            'a corrupt Userscripts store is reported instead of appearing as an empty list',
        );
        assert.throws(
            () =>
                handlers.get('userscripts:save')(managerEvent, {
                    name: 'Would overwrite',
                    code: 'console.log(1)',
                }),
            /Cannot read Userscripts store/,
            'save refuses to replace a corrupt Userscripts store',
        );
        assert.equal(
            fs.readFileSync(userscriptsFile, 'utf8'),
            '{broken json',
            'failed list/save operations preserve the original corrupt bytes for recovery',
        );
        assert.equal(
            corruptStoreErrors.length,
            2,
            'both failed operations report the corrupt store through the diagnostic logger',
        );
        assert.equal(
            corruptStoreErrors[0][0],
            'Cannot read userscripts:',
            'the parser diagnostic remains available to the logger without dumping a stack trace into test output',
        );
    } finally {
        console.error = originalConsoleError;
    }

    fs.writeFileSync(userscriptsFile, JSON.stringify({ version: 1, scripts: 'not-an-array' }));
    assert.throws(
        () =>
            handlers.get('userscripts:save')(managerEvent, {
                name: 'Would overwrite',
                code: 'console.log(1)',
            }),
        /Invalid Userscripts store/,
        'save also refuses a structurally invalid Userscripts store',
    );
    assert.deepEqual(
        JSON.parse(fs.readFileSync(userscriptsFile, 'utf8')),
        { version: 1, scripts: 'not-an-array' },
        'a structurally invalid store remains untouched',
    );
    const futureVersionStore = JSON.stringify({ version: 99, scripts: [] });
    fs.writeFileSync(userscriptsFile, futureVersionStore);
    assert.throws(
        () => handlers.get('userscripts:list')(managerEvent),
        /Unsupported Userscripts store version/,
        'a future schema version is rejected instead of being interpreted as an empty v1 store',
    );
    assert.throws(
        () =>
            handlers.get('userscripts:save')(managerEvent, {
                name: 'Would downgrade',
                code: 'console.log(1)',
            }),
        /Unsupported Userscripts store version/,
        'save refuses to downgrade an unsupported future store',
    );
    assert.equal(
        fs.readFileSync(userscriptsFile, 'utf8'),
        futureVersionStore,
        'an unsupported future schema remains byte-for-byte intact',
    );

    const getSettings = handlers.get('linux-settings:get');
    assert.throws(
        () => getSettings({ sender: {}, senderFrame: {} }),
        /Settings request was rejected/,
    );
    const mainSettings = await getSettings({
        sender: webContents,
        senderFrame: webContents.mainFrame,
    });
    assert.equal(mainSettings.zcapDelayWithZalo, 0);
    assert.deepEqual(
        { cameraBackend: mainSettings.cameraBackend, audioBackend: mainSettings.audioBackend },
        { cameraBackend: 'auto', audioBackend: 'auto' },
        'the authenticated settings snapshot includes default device backend preferences',
    );

    const devicePrefsPath = path.join(userData, 'zcall-devices.json');
    fs.writeFileSync(devicePrefsPath, JSON.stringify({ preservedPreference: true }));
    rpcRequests.set('6', {
        id: '6',
        method: 'saveDeviceBackends',
        args: ['pipewire', 'pulse'],
    });
    win.emit('page-title-updated', { preventDefault() {} }, 'LINUX_ADVANCED_SETTINGS_RPC:6');
    await new Promise((resolve) => setImmediate(resolve));
    await new Promise((resolve) => setImmediate(resolve));
    assert.deepEqual(
        JSON.parse(fs.readFileSync(devicePrefsPath, 'utf8')),
        { preservedPreference: true, cameraBackend: 'pipewire', audioBackend: 'pulse' },
        'the embedded Settings RPC atomically persists preferences without dropping other device config keys',
    );
    const savedDevicePrefs = await getSettings({
        sender: webContents,
        senderFrame: webContents.mainFrame,
    });
    assert.equal(savedDevicePrefs.cameraBackend, 'pipewire');
    assert.equal(savedDevicePrefs.audioBackend, 'pulse');
    rpcRequests.set('7', {
        id: '7',
        method: 'saveDeviceBackends',
        args: ['invalid', 'pulse'],
    });
    win.emit('page-title-updated', { preventDefault() {} }, 'LINUX_ADVANCED_SETTINGS_RPC:7');
    await new Promise((resolve) => setImmediate(resolve));
    await new Promise((resolve) => setImmediate(resolve));
    const invalidResponse = calls.filter((source) => source.includes('"id":"7"')).at(-1);
    assert.ok(
        invalidResponse && invalidResponse.includes('ADVANCED_SETTINGS_INVALID_VALUE'),
        'the authenticated RPC returns a stable validation error for an unsupported backend',
    );
    assert.deepEqual(
        JSON.parse(fs.readFileSync(devicePrefsPath, 'utf8')),
        { preservedPreference: true, cameraBackend: 'pipewire', audioBackend: 'pulse' },
        'invalid backend values leave the existing device preferences untouched',
    );

    plugin.setKeepRecalledHandler((enabled) => plugin.store.setKeepRecalled(enabled));
    for (const enabled of [true, false]) {
        const id = enabled ? '4' : '5';
        rpcRequests.set(id, { id, method: 'setKeepRecalled', args: [enabled] });
        win.emit(
            'page-title-updated',
            { preventDefault() {} },
            'LINUX_ADVANCED_SETTINGS_RPC:' + id,
        );
        await new Promise((resolve) => setImmediate(resolve));
        await new Promise((resolve) => setImmediate(resolve));
        assert.equal(
            plugin.store.read().keepRecalled,
            enabled,
            'the native Settings RPC delegates Keep recalled changes to the feature owner and persists them',
        );
        const toggleResponse = calls
            .filter((source) => source.includes('"id":"' + id + '"'))
            .at(-1);
        assert.ok(
            toggleResponse,
            'the native renderer receives the Keep recalled persistence response',
        );
        assert.match(toggleResponse, new RegExp('"keepRecalled":' + enabled));
    }

    fs.rmSync(userData, { recursive: true, force: true });
});

test('native Browse returns null on cancellation and validates then persists a selected audio file', async () => {
    const userData = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-advanced-browse-'));
    const audioDir = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-advanced-audio-'));
    const audioFile = path.join(audioDir, 'chosen-sound.wav');
    fs.writeFileSync(audioFile, 'fixture audio');

    try {
        const app = new EventEmitter();
        app.getPath = () => userData;
        app.getAppPath = () => '/';
        const handlers = new Map();
        const ipcMain = { handle: (channel, handler) => handlers.set(channel, handler) };
        const webContents = new EventEmitter();
        webContents.mainFrame = {};
        webContents.getURL = () => 'file:///app/pc-dist/index.html';
        webContents.executeJavaScript = () => Promise.resolve();
        const win = new EventEmitter();
        win.webContents = webContents;
        win.isDestroyed = () => false;
        const dialogResults = [
            { canceled: true, filePaths: [] },
            { canceled: false, filePaths: [audioFile] },
        ];
        const dialogCalls = [];
        const dialog = {
            showOpenDialog: async (...args) => {
                dialogCalls.push(args);
                return dialogResults.shift();
            },
        };
        const plugin = register({
            app,
            ipcMain,
            BrowserWindow: class extends EventEmitter {},
            dialog,
            devMode: {
                getStatus: () => ({ devModeEnabled: false, devModeForced: false }),
                setEnabled: async () => ({}),
            },
        });
        app.emit('browser-window-created', {}, win);
        webContents.emit('dom-ready');

        const pickSound = handlers.get('linux-settings:pick-sound');
        const event = { sender: webContents, senderFrame: webContents.mainFrame };
        assert.equal(
            await pickSound(event, 'ringtone'),
            null,
            'cancelling the native chooser resolves the pending Browse request without a selection',
        );
        assert.equal(
            plugin.store.read().ringtone,
            '',
            'cancellation does not mutate persisted sound settings',
        );

        assert.equal(
            await pickSound(event, 'ringtone'),
            audioFile,
            'a selected path is returned only after the main-process store validates it',
        );
        const saved = await handlers.get('linux-settings:save-sound')(event, 'ringtone', audioFile);
        assert.equal(saved.ringtone, audioFile);
        assert.equal(
            plugin.store.read().ringtone,
            audioFile,
            'the returned selection can be persisted through the normal save IPC',
        );
        assert.equal(dialogCalls.length, 2);
        assert.equal(dialogCalls[0][0], win, 'the native chooser is parented to the Zalo window');
        assert.deepEqual(dialogCalls[0][1].properties, ['openFile']);
        assert.throws(
            () => pickSound({ sender: {}, senderFrame: {} }, 'ringtone'),
            /Settings request was rejected/,
        );
    } finally {
        fs.rmSync(userData, { recursive: true, force: true });
        fs.rmSync(audioDir, { recursive: true, force: true });
    }
});

test('a corrupt Userscripts store skips page injection without escaping the window lifecycle', () => {
    const userData = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-userscripts-corrupt-runtime-'));
    try {
        const app = new EventEmitter();
        app.getPath = () => userData;
        app.getAppPath = () => '/';
        const handlers = new Map();
        const ipcMain = {
            handle(channel, handler) {
                handlers.set(channel, handler);
            },
        };
        const winContents = new EventEmitter();
        winContents.getURL = () => 'file:///app/pc-dist/index.html';
        winContents.executeJavaScript = () => Promise.resolve();
        const win = { webContents: winContents, isDestroyed: () => false };
        const advancedSettings = {
            assertManagerSender() {},
            getWindow: () => win,
            getLocale: () => 'vi',
        };
        userscriptsPlugin.register({ app, ipcMain, advancedSettings });
        const store = path.join(userData, 'userscripts.json');
        fs.writeFileSync(store, '{broken json');
        app.emit('browser-window-created', {}, win);

        const errors = [];
        const originalError = console.error;
        console.error = (...args) => errors.push(args);
        try {
            assert.doesNotThrow(
                () => winContents.emit('dom-ready'),
                'an unreadable Userscripts store must not throw from Electron dom-ready',
            );
            assert.equal(
                fs.readFileSync(store, 'utf8'),
                '{broken json',
                'skipping injection preserves the corrupt file for recovery',
            );
            assert.equal(
                errors.length,
                2,
                'the parser and injection boundary both report the store failure without crashing the lifecycle',
            );
            assert.equal(
                errors[1][0],
                '[Userscripts] Skipping script injection because the store is unavailable:',
            );

            const invalidStore = JSON.stringify({ version: 1, scripts: [null] });
            fs.writeFileSync(store, invalidStore);
            const managerEvent = { sender: {}, senderFrame: {} };
            assert.throws(
                () => handlers.get('userscripts:list')(managerEvent),
                /Invalid Userscripts store/,
                'a syntactically valid store with an invalid record is rejected before CRUD',
            );
            assert.doesNotThrow(
                () => winContents.emit('dom-ready'),
                'an invalid record must also be contained at the renderer injection boundary',
            );
            assert.equal(
                fs.readFileSync(store, 'utf8'),
                invalidStore,
                'invalid records remain untouched for recovery',
            );
            assert.equal(
                errors.length,
                3,
                'the invalid record is reported once at the injection boundary',
            );
        } finally {
            console.error = originalError;
        }
    } finally {
        fs.rmSync(userData, { recursive: true, force: true });
    }
});

test('Userscripts plugin injects enabled matching scripts into both Zalo renderer page types', async () => {
    const userData = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-userscripts-injection-'));
    try {
        const app = new EventEmitter();
        app.getPath = () => userData;
        app.getAppPath = () => '/';
        const handlers = new Map();
        const ipcMain = {
            handle(channel, handler) {
                handlers.set(channel, handler);
            },
        };
        const advancedSettings = {
            assertManagerSender() {},
            getWindow: () => null,
            getLocale: () => 'vi',
        };
        const matching = userscriptsPlugin.normalizeScript({
            name: 'Matching script',
            code: '// ==UserScript==\n// @match https://chat.zalo.me/*\n// ==/UserScript==\nconsole.log("matching");',
        });
        const disabled = userscriptsPlugin.normalizeScript({
            name: 'Disabled script',
            enabled: false,
            code: '// ==UserScript==\n// @match https://chat.zalo.me/*\n// ==/UserScript==\nconsole.log("disabled");',
        });
        const excluded = userscriptsPlugin.normalizeScript({
            name: 'Excluded script',
            code: '// ==UserScript==\n// @match https://chat.zalo.me/*\n// @exclude https://chat.zalo.me/*\n// ==/UserScript==\nconsole.log("excluded");',
        });
        const unrelated = userscriptsPlugin.normalizeScript({
            name: 'Unrelated script',
            code: '// ==UserScript==\n// @match https://example.com/*\n// ==/UserScript==\nconsole.log("unrelated");',
        });
        fs.writeFileSync(
            path.join(userData, 'userscripts.json'),
            JSON.stringify({ version: 1, scripts: [matching, disabled, excluded, unrelated] }),
        );
        userscriptsPlugin.register({ app, ipcMain, advancedSettings });

        const createWindow = (url) => {
            const injected = [];
            const webContents = new EventEmitter();
            webContents.getURL = () => url;
            webContents.executeJavaScript = (source, userGesture) => {
                injected.push({ source, userGesture });
                return Promise.resolve();
            };
            const win = { webContents, isDestroyed: () => false };
            app.emit('browser-window-created', {}, win);
            webContents.emit('dom-ready');
            return injected;
        };

        for (const page of ['index.html', 'child.html']) {
            const injected = createWindow('file:///app/pc-dist/' + page);
            assert.equal(
                injected.length,
                1,
                page + ' injects only the enabled script whose metadata matches Zalo',
            );
            assert.match(injected[0].source, /console\.log\("matching"\)/);
            assert.match(injected[0].source, /const GM_getValue/);
            assert.match(injected[0].source, /unsafeWindow = window/);
            assert.match(injected[0].source, /sourceURL=userscript:\/\/Matching-script\.user\.js/);
            assert.equal(injected[0].userGesture, true);
        }
        assert.equal(
            createWindow('https://attacker.example/pc-dist/index.html').length,
            0,
            'an external origin cannot receive Zalo-matching userscripts through a spoofed renderer path',
        );
        assert.equal(
            createWindow('file:///tmp/attacker/pc-dist/child.html').length,
            0,
            'a different local file with the same path suffix is not treated as an application renderer',
        );

        await handlers.get('userscripts:toggle')({}, matching.id, false);
        assert.equal(
            createWindow('file:///app/pc-dist/index.html').length,
            0,
            'the plugin reads the persisted enabled state on the next page load and stops injecting a disabled script',
        );
        assert.equal(
            createWindow('file:///app/other.html').length,
            0,
            'the Userscripts lifecycle ignores non-Zalo renderer pages',
        );
    } finally {
        fs.rmSync(userData, { recursive: true, force: true });
    }
});

test('native component discovery unwraps Zalo forwardRef controls and preserves the Userscripts manager', () => {
    const source = fs.readFileSync(
        path.join(ROOT, 'plugins/advanced-settings/inject-menu.ts'),
        'utf8',
    );
    const registrations = [];
    const window = {
        ZaloLanguage: { getLocale: () => 'vi' },
        ZaloPluginRegistry: {
            registerComponent: (spec) => {
                registrations.push(spec);
                return true;
            },
            registerSlot: () => true,
            updateSlot() {},
        },
        addEventListener() {},
        dispatchEvent() {},
    };
    class MutationObserver {
        observe() {}
        disconnect() {}
    }
    vm.runInNewContext(source, {
        window,
        document: { documentElement: {} },
        MutationObserver,
        CustomEvent: class {},
        console,
        setTimeout,
        clearTimeout,
    });

    const byId = Object.fromEntries(registrations.map((spec) => [spec.id, spec]));
    const factory = (signature) =>
        vm.runInNewContext(
            `(function randomizedWebpackFactory() { return ${JSON.stringify(signature)}; })`,
        );
    const inputSignature = 'data-translate-placeholder textKey trailerText inputRef placeholder:';
    const buttonSignature = 'z--btn--v2 postIcon textArguments icon-only loading onMouseDown';
    const toggleSignature =
        'z-toggle z-toggle toggle-checked toggle-unchecked preventToggleFromState';
    const headerSignature = 'setting-menu__header activeTitle onDefaultBack onDefaultClose compact';
    const scrollbarSignature =
        'renderThumbVertical renderTrackVertical noHScroll dom_v2 getScrollTop';
    const stackPageSignature = 'stack-page pageId ResizeObserver noHScroll dom_v2 autoHide';
    const sectionSignature =
        'setting-section-label setting-section-desc setting-section ri.SectionContent= setting-section-content';
    assert.equal(
        byId['advanced-settings-zalo-input'].moduleMatch(
            'random-input-module',
            factory(inputSignature),
        ),
        true,
    );
    assert.equal(
        byId['advanced-settings-zalo-button'].moduleMatch(
            'random-button-module',
            factory(buttonSignature),
        ),
        true,
    );
    assert.equal(
        byId['advanced-settings-zalo-toggle'].moduleMatch(
            'random-toggle-module',
            factory(toggleSignature),
        ),
        true,
    );
    assert.equal(
        byId['advanced-settings-zalo-settings-header'].moduleMatch(
            'random-header-module',
            factory(headerSignature),
        ),
        true,
        'the compact Settings header is discovered from its component contract, not its webpack ID',
    );
    assert.equal(
        byId['advanced-settings-zalo-scrollbar'].moduleMatch(
            'random-scrollbar-module',
            factory(scrollbarSignature),
        ),
        true,
        'the native scrollbar is discovered from its component contract, not its webpack ID',
    );
    assert.equal(
        byId['advanced-settings-zalo-stack-page'].moduleMatch(
            'random-stack-page-module',
            factory(stackPageSignature),
        ),
        true,
        'the native StackPage transition/scroll wrapper is discovered without its randomized webpack ID',
    );
    const nativeNavigationContext = { Provider: function Provider() {} };
    byId['advanced-settings-zalo-stack-page'].wrap(factory(stackPageSignature), {
        exports: { b: nativeNavigationContext },
    });
    assert.strictEqual(
        window.ZaloAdvancedSettingsNative.NavigationContext,
        nativeNavigationContext,
        'StackPage discovery captures the navigation context that owns goTo() and back()',
    );
    assert.equal(
        byId['advanced-settings-zalo-settings-section'].moduleMatch(
            'random-section-module',
            factory(sectionSignature),
        ),
        true,
        'the native Settings Section module is discovered together with its hidden SectionContent export',
    );
    assert.equal(
        byId['advanced-settings-zalo-settings-section'].match(
            factory('setting-section-label setting-section-desc setting-section'),
        ),
        false,
        'a lookalike Section without the native SectionContent subcomponent is rejected',
    );
    const nativeSectionComponent = factory(
        'setting-section-label setting-section-desc setting-section',
    );
    nativeSectionComponent.SectionContent = factory('setting-section-content');
    assert.equal(
        byId['advanced-settings-zalo-settings-section'].match(nativeSectionComponent),
        true,
        'the registered Section exposes the actual native SectionContent implementation',
    );
    const wrongSectionComponent = factory(
        'setting-section-label setting-section-desc setting-section',
    );
    wrongSectionComponent.SectionContent = factory('unrelated-content-wrapper');
    assert.equal(
        byId['advanced-settings-zalo-settings-section'].match(wrongSectionComponent),
        false,
        'a Section with an unrelated static child component is rejected',
    );
    for (const [key, signature, missingToken] of [
        ['Input', inputSignature, 'inputRef'],
        ['Button', buttonSignature, 'onMouseDown'],
        ['Toggle', toggleSignature, 'preventToggleFromState'],
        ['Header', headerSignature, 'onDefaultClose'],
        ['Scrollbar', scrollbarSignature, 'renderTrackVertical'],
        ['StackPage', stackPageSignature, 'ResizeObserver'],
    ]) {
        const registration =
            byId[
                'advanced-settings-zalo-' +
                    (key === 'Header'
                        ? 'settings-header'
                        : key === 'StackPage'
                          ? 'stack-page'
                          : key.toLowerCase())
            ];
        assert.equal(
            registration.match(factory(signature.replace(missingToken, 'unrelated-marker'))),
            false,
            key + ' rejects a near-match that lacks its distinguishing implementation marker',
        );
    }
    assert.equal(
        byId['advanced-settings-zalo-input'].moduleMatch('ambiguous-module', {
            default: factory('textKey placeholder generic input'),
            helper: factory(buttonSignature),
        }),
        false,
        'an export object with unrelated near-matches cannot capture the native Input',
    );
    assert.equal(
        byId['advanced-settings-zalo-input'].moduleMatch('ambiguous-module', {
            default: factory(inputSignature),
            secondary: factory('unrelated helper component'),
        }),
        true,
        'a mixed export object is accepted only because one exported component satisfies the complete Input contract',
    );
    assert.equal(
        byId['advanced-settings-zalo-input'].moduleMatch(
            'renamed-module',
            factory(buttonSignature),
        ),
        false,
        'Input registration rejects a different component even when its module ID is arbitrary',
    );
    assert.equal(
        byId['advanced-settings-zalo-button'].moduleMatch(
            'renamed-module',
            factory(inputSignature),
        ),
        false,
        'Button registration must not capture the native Input module',
    );
    assert.equal(
        byId['advanced-settings-zalo-input'].moduleMatch('cached-module', {
            default: factory(inputSignature),
        }),
        true,
        'cached module exports use the same structural matcher as uninitialized factories',
    );
    const forwardRefToggle = {
        $$typeof: Symbol.for('react.forward_ref'),
        render: factory(toggleSignature),
    };
    const memoForwardRefToggle = { $$typeof: Symbol.for('react.memo'), type: forwardRefToggle };
    const nestedMemoToggle = { $$typeof: Symbol.for('react.memo'), type: memoForwardRefToggle };
    const memoInput = { $$typeof: Symbol.for('react.memo'), type: factory(inputSignature) };
    const memoButton = { $$typeof: Symbol.for('react.memo'), type: factory(buttonSignature) };
    assert.equal(byId['advanced-settings-zalo-toggle'].match(forwardRefToggle), true);
    assert.equal(byId['advanced-settings-zalo-toggle'].match(memoForwardRefToggle), true);
    assert.equal(byId['advanced-settings-zalo-toggle'].match(nestedMemoToggle), true);
    assert.equal(byId['advanced-settings-zalo-input'].match(factory(inputSignature)), true);
    assert.equal(byId['advanced-settings-zalo-input'].match(memoInput), true);
    class NativeClassInput {
        render() {
            return 'data-translate-placeholder textKey trailerText inputRef placeholder:';
        }
    }
    assert.equal(
        byId['advanced-settings-zalo-input'].match(NativeClassInput),
        true,
        'native class controls must be inspected through prototype.render, not only the constructor',
    );
    assert.equal(byId['advanced-settings-zalo-button'].match(factory(buttonSignature)), true);
    assert.equal(byId['advanced-settings-zalo-button'].match(memoButton), true);
    assert.equal(
        byId['advanced-settings-zalo-settings-header'].match(factory(headerSignature)),
        true,
    );
    class NativeScrollbar {
        render() {
            return 'renderThumbVertical renderTrackVertical noHScroll dom_v2 getScrollTop';
        }
    }
    assert.equal(
        byId['advanced-settings-zalo-scrollbar'].match(NativeScrollbar),
        true,
        'native class components are inspected through render when registering the Zalo scrollbar',
    );
    assert.match(source, /onChange: async \(next\) =>/);
    const normalizeSource = source.match(/function normalizeDelay\(value\) \{[\s\S]*?\n\s*\}/)?.[0];
    assert.ok(normalizeSource, 'delay normalization must be a directly testable helper');
    const normalizeDelay = vm.runInNewContext(`(${normalizeSource})`);
    assert.equal(normalizeDelay(-12), '0');
    assert.equal(normalizeDelay(12000), '10000');
    assert.equal(normalizeDelay(2.6), '3');
    assert.equal(normalizeDelay(''), '0');
    assert.match(
        source,
        /const value = normalizeDelay\(event\.target\.value\);[\s\S]*?scheduleSave\(\s*statusKey,\s*\(nextValue\) => saveDelay\(kind, nextValue, statusKey\),\s*value,?\s*\)/,
    );
    assert.match(
        source,
        /flushSave\(statusKey\)/,
        'blur flushes the latest value held by the debounce entry, not a stale render closure',
    );
    assert.match(
        source,
        /const flushSave = \(key\) => \{[\s\S]*?return runScheduledSave\(key, scheduled\);[\s\S]*?return savePromises\.current\[key\]/,
        'flushSave must use the latest scheduled value and await a save already started by blur',
    );
    assert.match(
        source,
        /function runScheduledSave\(key, scheduled\) \{[\s\S]*?savePromises\.current\[key\] = promise/,
        'a timer or blur flush must publish the in-flight promise before another event can run',
    );
    assert.match(
        source,
        /await flushSave\(kind\)/,
        'opening the picker must await the pending sound save before showing the native dialog',
    );
    assert.match(
        source,
        /action\(\s*tr\('browse'\),\s*\(\) => browseSound\(kind\),\s*'medium',\s*!!pending\['browse-' \+ kind\],/,
        'Browse must remain enabled while blur-triggered autosave is pending; its RPC is serialized behind the save',
    );
    assert.match(source, /setSettings\(\(old\) => \(\{ \.\.\.old, \[kind\]: saved\[kind\] \}\)\)/);
    assert.match(
        source,
        /const key =\s*kind === 'withZalo' \? 'zcapDelayWithZalo' : 'zcapDelayWithoutZalo';[\s\S]*?setSettings\(\(old\) => \(\{ \.\.\.old, \[key\]: saved\[key\] \}\)\)/,
    );
    assert.match(
        source,
        /saveDelay\(kind, '', statusKey\)/,
        'reset must retain the backend default sentinel',
    );
    assert.match(source, /setting-section-content__item single/);
    assert.match(source, /fa fa-Chevron_Right_24_Line f24 undefined/);
    assert.match(source, /navigationRef\.current\.goTo\(USERSCRIPTS_PAGE_ID\)/);
    assert.match(source, /rpc\('userscripts:list'\)/);
    assert.match(source, /rpc\('userscripts:save'/);
    assert.match(source, /rpc\('userscripts:import-file'\)/);
    assert.match(source, /rpc\('userscripts:remove'/);
    assert.match(source, /rpc\('userscripts:toggle'/);
    assert.match(
        source,
        /'data-id': 'userscripts-line-numbers'[\s\S]*?code\.split\(\/\\r\\n\|\\r\|\\n\/\)\.map\([\s\S]*?'data-id': 'userscripts-source-editor'[\s\S]*?editorLineRows\.reduce\(\s*\(total, count\) => total \+ count,\s*0,?\s*\)/,
        'the gutter numbers actual source lines while textarea height includes all measured visual wrap rows',
    );
    assert.match(
        source,
        /inputRef: attachCodeInput[\s\S]*?style: \{\s*resize: 'none'/,
        'the native textarea ref synchronizes gutter scrolling and copies Zalo typography without allowing manual resize',
    );
    assert.match(
        source,
        /className:\s*'zl-input zl-input__textarea w-100 mt-8 mb-12'/,
        'the textarea uses Zalo’s native textarea typography, padding and width classes',
    );
    assert.match(
        source,
        /'data-id': 'userscripts-line-numbers'[\s\S]*?className: 'zl-input zl-input__textarea mt-8 mb-12'/,
        'the line-number gutter reuses Zalo’s textarea typography and spacing classes rather than the smaller description style',
    );
    assert.match(
        source,
        /role: 'group',\s*'aria-label': translateUserscripts\('managerEditorAria'\)[\s\S]*?onKeyDown: handleCodeKeyDown/,
        'keyboard shortcuts are handled by a wrapper because Zalo Input does not forward keydown props',
    );
    assert.match(
        source,
        /action\(\s*translateUserscripts\('delete'\),\s*remove,\s*'medium',\s*editorBusy,\s*false,\s*'danger',?\s*\)/,
    );
    assert.match(
        source,
        /action\(\s*translateUserscripts\('saveCode'\),\s*save,\s*'medium',\s*editorBusy,\s*false,\s*'primary',?\s*\)/,
        'the primary Save button stays width-stable while the RPC is pending',
    );
    assert.match(source, /'aria-label': tr\('userscriptsTitle'\)/);
    assert.doesNotMatch(
        source,
        /tr\('openManager'\)/,
        'the launcher does not render the redundant Open label',
    );
    assert.match(
        source,
        /setting-section-content__item__status/,
        'the manager retains native status labels for enabled and disabled scripts',
    );
    assert.match(
        source,
        /gap: 8, paddingBottom: 12/,
        'the ringtone row keeps native spacing below its input and action controls',
    );
    assert.match(
        source,
        /saveDelay\(kind, '', statusKey\)[\s\S]*?\},\s*'medium',\s*!!pending\[statusKey\],?\s*\)/,
        'Screenshot Delay reset buttons do not use the width-changing native loading spinner',
    );
    assert.match(source, /className: 'zl-group-input zl-group-input__lg'/);
    assert.match(source, /className: 'zl-input'/);
    assert.match(source, /create\(Input, \{/);
    assert.match(
        source,
        /moduleMatch: \(_moduleId, candidate\) => matchesModuleCandidate\(spec, candidate\)/,
        'native controls are discovered through their component contract instead of a webpack module ID',
    );
    assert.doesNotMatch(
        source,
        /moduleId\s*===\s*['"]|moduleId\s*===\s*\w+/,
        'native component discovery must not compare against a fixed webpack module ID',
    );
    assert.match(
        source,
        /Header\s*\?\s*create\(Header, \{\s*titleTextKey: title,\s*noSticky: true,\s*onBack:\s*pageId === 'advanced-settings'\s*\?\s*undefined\s*:\s*\(\) => navigationRef\.current\.back\(\),?/,
        'every native child page Header returns through StackNavigation.back()',
    );
    assert.match(
        source,
        /create\(\s*StackPage,\s*\{\s*pageId,\s*noFirstInAnimation: pageId === 'advanced-settings',\s*unmountOnExit: !keepMounted,?\s*\}/,
        'each userscript has its own native StackPage and the editor retains drafts while hidden',
    );
    assert.match(
        source,
        /editorPages\.map\(\(page\) => create\(editorType\.current, \{ key: page\.pageId, page \}\)\)/,
        'saved and draft userscripts each render a dedicated editor page',
    );
    assert.match(
        source,
        /components\.NavigationContext \|\| navigationContextFallback\.current/,
        'the page uses the actual navigation context exported by Zalo StackPage',
    );
    assert.match(
        source,
        /source\.includes\('stack-page'\).*?source\.includes\('ResizeObserver'\).*?source\.includes\('noHScroll'\)/s,
        'StackPage discovery is structural and captures Zalo’s own ResizeObserver/Scrollbar behavior',
    );
    assert.match(
        source,
        /native\.SectionContent = component\.SectionContent/,
        'the hidden SectionContent wrapper is captured from the native Section component',
    );
    assert.match(
        source,
        /create\(SectionContent, null, children\)/,
        'section contents use the native SectionContent component',
    );
    assert.match(
        source,
        /className: 'setting--bottom'/,
        'the scroll body uses the same outer page wrapper as native Settings',
    );
    assert.match(
        source,
        /description\s*\?\s*create\(\s*'span',\s*\{ className: 'setting-section-content__description' \},\s*description,?\s*\)/,
        'native row descriptions use the span element observed in Privacy and other Settings rows',
    );
    assert.doesNotMatch(
        source,
        /create\('div', \{ className: 'setting-section-content__description'/,
        'no row or section hint substitutes a div for Zalo’s native description span',
    );
    assert.match(
        source,
        /create\(\s*Section,\s*\{\s*titleKey: title,\s*descKey: description,\s*isFirstSection,?\s*\}/,
        'the native Section owns translated heading, badge, description and wrapper nesting',
    );
    assert.doesNotMatch(
        source,
        /advanced-settings-panel|advanced-settings-scrollbar|advanced-settings-content|advanced-settings-delay-with-zalo/,
        'the Settings surface has no plugin-specific layout or CSS hooks',
    );
    assert.match(
        source,
        /item && item\.error && item\.messageKey/,
        'only actionable errors should appear below settings, not successful save/toggle chatter',
    );
    assert.match(
        source,
        /flushSave\(kind\);\s*\/\/ Autosave must not disable a focused input[\s\S]*?\},\s*!!pending\['browse-' \+ kind\],?\s*\)/,
        'the audio Input remains enabled while autosave is pending so it retains focus',
    );
    assert.match(
        source,
        /flushSave\(statusKey\);[\s\S]*?\},\s*false,?\s*\)/,
        'both Screenshot Delay native Inputs remain enabled while debounce and autosave are pending',
    );
    assert.match(
        source,
        /kind === 'withZalo' \? \{ paddingBottom: 12 \} : null/,
        'Screenshot Delay adds bottom padding only to the first row when the native separator is omitted',
    );

    assert.match(source, /userscripts-manager/);
    assert.match(source, /managerDeleteConfirm/);
    assert.match(source, /managerWarning/);
    assert.doesNotMatch(
        fs.readFileSync(path.join(ROOT, 'plugins/advanced-settings/index.ts'), 'utf8'),
        /new BrowserWindow\(/,
        'the embedded Userscripts manager does not create a separate BrowserWindow',
    );
});

test(
    'native Settings stylesheet provides the expected section selectors',
    {
        skip: !findPcDistAsset(/^default-login-startup-main-startup\..+\.css$/)
            ? 'real Zalo pc-dist assets are not included in a clean source checkout'
            : false,
    },
    () => {
        const nativeCssName = findPcDistAsset(/^default-login-startup-main-startup\..+\.css$/);
        const nativeCss = fs.readFileSync(path.join(pcDistDirectory, nativeCssName), 'utf8');
        for (const selector of [
            '.setting-section-label{',
            '.setting-section-desc{',
            '.setting-section-content{',
            '.setting-section-content__item{',
            '.setting-section-content__item.first{',
            '.setting-section-content__item.last{',
            '.z-badge',
        ]) {
            assert.ok(
                nativeCss.includes(selector),
                'Zalo owns the native Settings selector ' + selector,
            );
        }
    },
);

test('Advanced Settings delegates compact and normal Header branches to the native Settings Header', (t) => {
    const bundleName = findPcDistAsset(/^compact-app-pc\..+\.js$/);
    if (!bundleName) {
        t.skip('real Zalo pc-dist bundles are not included in a clean source checkout');
        return;
    }
    const bundlePath = path.join(pcDistDirectory, bundleName);
    const bundle = fs.readFileSync(bundlePath, 'utf8');
    const headerStart = bundle.indexOf('"setting-menu__header"');
    assert.notEqual(
        headerStart,
        -1,
        'the bundled native Settings Header implementation must be present',
    );
    const header = bundle.slice(Math.max(0, headerStart - 1800), headerStart + 2600);
    for (const marker of [
        'activeTitle',
        'onDefaultBack',
        'onDefaultClose',
        'compact',
        'setting-menu__header',
    ]) {
        assert.ok(header.includes(marker), 'the native Header contract includes ' + marker);
    }
    assert.ok(
        header.includes('setting-right'),
        'the normal-width Header branch remains part of the native component',
    );

    const source = fs.readFileSync(
        path.join(ROOT, 'plugins/advanced-settings/inject-menu.ts'),
        'utf8',
    );
    assert.match(
        source,
        /Header\s*\?\s*create\(Header, \{\s*titleTextKey: title,\s*noSticky: true,\s*onBack:/,
    );
    assert.match(
        source,
        /create\(\s*StackPage,\s*\{\s*pageId,\s*noFirstInAnimation: pageId === 'advanced-settings',\s*unmountOnExit: !keepMounted,?\s*\}/,
    );
    assert.doesNotMatch(
        source,
        /advanced-settings-panel|advanced-settings-scrollbar|advanced-settings-content/,
        'the native Header and Scrollbar own the responsive Settings layout without local CSS',
    );
    assert.equal(
        fs.existsSync(path.join(__dirname, '../plugins/advanced-settings/settings.css')),
        false,
    );
});

test('native Settings Section exports its hidden SectionContent wrapper and owns the outer section shell', (t) => {
    const bundleName = findPcDistAsset(/^compact-app-pc\..+\.js$/);
    if (!bundleName) {
        t.skip('real Zalo pc-dist bundles are not included in a clean source checkout');
        return;
    }
    const bundle = fs.readFileSync(path.join(pcDistDirectory, bundleName), 'utf8');
    const sectionContent = bundle.indexOf('.SectionContent=');
    assert.notEqual(
        sectionContent,
        -1,
        'the native Settings Section implementation must be present',
    );
    const sectionName = [...bundle.slice(0, sectionContent).matchAll(/const ([\w$]+)=e=>\{/g)].at(
        -1,
    )?.[1];
    assert.ok(sectionName, 'the native Settings Section component must be declared');
    const sectionStart = bundle.lastIndexOf('const ' + sectionName + '=e=>', sectionContent);
    const sectionEnd = bundle.indexOf(';var ' + sectionName, sectionContent);
    assert.ok(
        new RegExp(';var [\\w$]+=' + sectionName + ';').test(
            bundle.slice(sectionContent, sectionContent + 2048),
        ),
        'the native Section export boundary must be present',
    );
    const implementation = bundle.slice(sectionStart, sectionEnd);
    for (const [marker, value] of [
        ['titleKey:', '""'],
        ['descKey:', '""'],
        ['isFirstSection:', '!1'],
    ]) {
        assert.match(
            implementation,
            new RegExp(marker + '[\\w$]+=' + value),
            'the native Section contract includes ' + marker,
        );
    }
    for (const marker of [
        'setting-section-label',
        'setting-section-desc',
        'setting-section-content',
    ]) {
        assert.ok(
            implementation.includes(marker),
            'the native Section contract includes ' + marker,
        );
    }
    assert.match(
        implementation,
        /\.SectionContent=\(\{children:[\w$]+,className:[\w$]+=""\}\)=>s\.a\.createElement\("div",\{className:"setting-section-content "\+[\w$]+\},[\w$]+\)/,
        'SectionContent is a static native subcomponent that renders the setting-section-content wrapper',
    );
    assert.ok(
        implementation.includes('"setting-section"'),
        'the native Section component itself owns the setting-section outer wrapper',
    );
});
