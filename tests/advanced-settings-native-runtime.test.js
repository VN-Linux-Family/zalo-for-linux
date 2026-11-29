'use strict';

const assert = require('node:assert/strict');
const { EventEmitter } = require('node:events');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const test = require('node:test');
const vm = require('node:vm');
const { register } = require('../plugins/advanced-settings');
const userscriptsPlugin = require('../plugins/userscripts');

test('native Settings RPC attaches to the Zalo window after DOM ready', async () => {
  const userData = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-advanced-settings-'));
  const app = new EventEmitter();
  app.getPath = () => userData;
  const calls = [];
  const handlers = new Map();
  const ipcMain = { handle: (channel, handler) => handlers.set(channel, handler) };
  const webContents = new EventEmitter();
  webContents.mainFrame = {};
  webContents.getURL = () => 'file:///app/pc-dist/index.html';
  webContents.executeJavaScript = (source) => { calls.push(source); return Promise.resolve(); };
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
      this.loadFile = (file) => { this.loadedFile = file; return Promise.resolve(); };
      managerWindows.push(this);
    }
    show() {}
    focus() {}
    isMinimized() { return false; }
  }
  const plugin = register({
    app,
    ipcMain,
    BrowserWindow: MockBrowserWindow,
    dialog: {},
    devMode: { getStatus: () => ({ devModeEnabled: false, devModeForced: false }), setEnabled: async () => ({}) }
  });

  app.emit('browser-window-created', {}, win);
  webContents.emit('dom-ready');
  assert.equal(plugin.getWindow(), win);
  assert.ok(calls.some((source) => source.includes('__zaloAdvancedSettingsMessages')
    && source.includes('__zaloAdvancedMenuInstalled')),
  'the renderer receives only the localized native menu script; Zalo already owns its stylesheet');
  assert.equal(fs.existsSync(path.join(__dirname, '../plugins/advanced-settings/settings.css')), false,
    'Advanced Settings must not ship or inject a plugin-owned stylesheet');

  const request = encodeURIComponent(JSON.stringify({ id: '1', method: 'get', args: [] }));
  let prevented = false;
  win.emit('page-title-updated', { preventDefault: () => { prevented = true; } }, 'LINUX_ADVANCED_SETTINGS_RPC:' + request);
  await new Promise((resolve) => setImmediate(resolve));
  await new Promise((resolve) => setImmediate(resolve));

  assert.equal(prevented, true);
  const response = calls.find((source) => source.startsWith('window.__zaloAdvancedReceive &&'));
  assert.ok(response, 'main process should return the RPC result to the renderer');
  assert.match(response, /"id":"1"/);
  assert.match(response, /"screenshotDelayWithZalo":100/);
  assert.match(response, /"keepRecalled":false/);

  const openRequest = encodeURIComponent(JSON.stringify({ id: '2', method: 'openUserscripts', args: [] }));
  win.emit('page-title-updated', { preventDefault() {} }, 'LINUX_ADVANCED_SETTINGS_RPC:' + openRequest);
  await new Promise((resolve) => setImmediate(resolve));
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(managerWindows.length, 1);
  assert.equal(path.basename(managerWindows[0].loadedFile), 'manager.html');
  assert.equal(plugin.getWindow(), managerWindows[0]);
  const importFile = path.join(userData, 'imported.user.js');
  const importedCode = '// ==UserScript==\n// @name Imported fixture\n// @version 1.0\n// ==/UserScript==\nconsole.log("fixture");';
  fs.writeFileSync(importFile, importedCode);
  let importDialogCalls = 0;
  const importDialogResults = [
    { canceled: false, filePaths: [importFile] },
    { canceled: true, filePaths: [] }
  ];
  const importDialog = {
    showOpenDialog: async (parent, options) => {
      importDialogCalls += 1;
      assert.equal(parent, managerWindows[0], 'the manager import dialog is parented to its owning window');
      assert.deepEqual(options.properties, ['openFile']);
      return importDialogResults.shift();
    }
  };
  userscriptsPlugin.register({ app, ipcMain, advancedSettings: plugin, dialog: importDialog });
  assert.ok(handlers.has('linux-settings:get'));
  assert.equal(handlers.has('linux-settings:set-keep-recalled'), false, 'recalled messages owns its existing IPC channel');
  const managerContents = managerWindows[0].webContents;
  const mainEvent = { sender: webContents, senderFrame: webContents.mainFrame };
  const managerSettings = await handlers.get('linux-settings:get')({ sender: managerContents, senderFrame: managerContents.mainFrame });
  assert.deepEqual(managerSettings, { locale: 'vi' },
    'the Userscripts manager receives only the locale snapshot, not unrelated Advanced Settings values or Dev Mode status');
  const managerMainFrameEvent = { sender: managerContents, senderFrame: managerContents.mainFrame };
  for (const channel of [
    'linux-settings:save-sound', 'linux-settings:save-screenshot-delay',
    'linux-settings:set-dev-mode', 'linux-settings:pick-sound', 'linux-settings:preview-sound'
  ]) {
    assert.throws(() => handlers.get(channel)(managerMainFrameEvent), /Settings request was rejected/,
      channel + ' rejects the Userscripts manager even when the request originates from its main frame');
  }
  assert.throws(() => plugin.assertSender(managerMainFrameEvent), /Settings request was rejected/,
    'the recalled-messages IPC capability is restricted to the actual Zalo main window');
  assert.doesNotThrow(() => plugin.assertSender(mainEvent),
    'the authenticated Zalo main frame retains its recalled-messages capability');
  const advancedPreload = fs.readFileSync(path.join(__dirname, '../plugins/advanced-settings/preload.js'), 'utf8');
  assert.doesNotMatch(advancedPreload, /saveSound:|saveScreenshotDelay:|pickSound:|previewSound:|setDevMode:|setKeepRecalled:/,
    'the Userscripts manager preload exposes only its locale snapshot, not unrelated Settings mutations or file pickers');

  for (const channel of ['userscripts:list', 'userscripts:save', 'userscripts:remove', 'userscripts:toggle']) {
    const handler = handlers.get(channel);
    assert.equal(typeof handler, 'function', channel + ' is registered');
    assert.throws(() => handler({ sender: {}, senderFrame: {} }), /Settings request was rejected/,
      channel + ' rejects an untrusted sender');
    assert.throws(() => handler({ sender: managerContents, senderFrame: {} }), /Settings request was rejected/,
      channel + ' rejects a non-main-frame sender');
    assert.throws(() => handler(mainEvent), /Settings request was rejected/,
      channel + ' rejects the Zalo application main frame, which is not the Userscripts manager');
  }
  await assert.rejects(
    handlers.get('userscripts:import-file')({ sender: {}, senderFrame: {} }),
    /Settings request was rejected/,
    'userscripts:import-file rejects an untrusted sender before opening a dialog'
  );
  await assert.rejects(
    handlers.get('userscripts:import-file')({ sender: managerContents, senderFrame: {} }),
    /Settings request was rejected/,
    'userscripts:import-file rejects a non-main-frame sender before opening a dialog'
  );
  await assert.rejects(
    handlers.get('userscripts:import-file')(mainEvent),
    /Settings request was rejected/,
    'userscripts:import-file rejects the Zalo application main frame'
  );
  assert.deepEqual(
    handlers.get('userscripts:list')({ sender: managerContents, senderFrame: managerContents.mainFrame }),
    [],
    'the actual standalone manager main frame can access its own Userscripts API'
  );
  const managerEvent = managerMainFrameEvent;
  const imported = await handlers.get('userscripts:import-file')(managerEvent);
  assert.deepEqual(imported, { code: importedCode, suggestedName: 'Imported fixture' },
    'the authenticated manager main frame can import a bounded JavaScript fixture');
  assert.equal(await handlers.get('userscripts:import-file')(managerEvent), null,
    'cancelling the authenticated import dialog returns null without creating a record');
  assert.equal(importDialogCalls, 2, 'only authenticated import requests open the native dialog');
  assert.throws(() => handlers.get('userscripts:save')(managerEvent, { name: 'Empty', code: '' }),
    (error) => error.code === userscriptsPlugin.ERROR_CODES.EMPTY_SCRIPT,
    'save rejects an empty userscript with its stable validation error');
  assert.throws(() => handlers.get('userscripts:remove')(managerEvent, 'missing-script'),
    (error) => error.code === userscriptsPlugin.ERROR_CODES.SCRIPT_NOT_FOUND,
    'remove rejects an unknown script without changing the list');
  assert.throws(() => handlers.get('userscripts:toggle')(managerEvent, 'missing-script', false),
    (error) => error.code === userscriptsPlugin.ERROR_CODES.SCRIPT_NOT_FOUND,
    'toggle rejects an unknown script without changing the list');
  const savedScript = handlers.get('userscripts:save')(managerEvent, {
    name: 'Fixture script', code: imported.code
  });
  assert.equal(savedScript.name, 'Fixture script');
  assert.ok(savedScript.id, 'save returns the newly persisted script identity');
  assert.equal(handlers.get('userscripts:list')(managerEvent).length, 1,
    'the authenticated manager main frame can list its saved script');
  assert.throws(() => handlers.get('userscripts:toggle')(managerEvent, savedScript.id, 'false'),
    /enabled state must be a boolean/,
    'toggle rejects string booleans instead of coercing "false" to true');
  assert.equal(handlers.get('userscripts:list')(managerEvent)[0].enabled, true,
    'an invalid toggle value leaves the persisted enabled state unchanged');
  const toggledScript = handlers.get('userscripts:toggle')(managerEvent, savedScript.id, false);
  assert.equal(toggledScript.enabled, false, 'the authenticated manager main frame can toggle a script off');
  assert.equal(handlers.get('userscripts:list')(managerEvent)[0].enabled, false,
    'the toggle result is persisted for subsequent list calls');
  assert.equal(handlers.get('userscripts:remove')(managerEvent, savedScript.id), true,
    'the authenticated manager main frame can remove its script');
  assert.deepEqual(handlers.get('userscripts:list')(managerEvent), [],
    'remove persists an empty manager list');

  const userscriptsFile = path.join(userData, 'userscripts.json');
  fs.writeFileSync(userscriptsFile, '{broken json');
  assert.throws(() => handlers.get('userscripts:list')(managerEvent), /Cannot read Userscripts store/,
    'a corrupt Userscripts store is reported instead of appearing as an empty list');
  assert.throws(() => handlers.get('userscripts:save')(managerEvent, { name: 'Would overwrite', code: 'console.log(1)' }),
    /Cannot read Userscripts store/,
    'save refuses to replace a corrupt Userscripts store');
  assert.equal(fs.readFileSync(userscriptsFile, 'utf8'), '{broken json',
    'failed list/save operations preserve the original corrupt bytes for recovery');

  fs.writeFileSync(userscriptsFile, JSON.stringify({ version: 1, scripts: 'not-an-array' }));
  assert.throws(() => handlers.get('userscripts:save')(managerEvent, { name: 'Would overwrite', code: 'console.log(1)' }),
    /Invalid Userscripts store/,
    'save also refuses a structurally invalid Userscripts store');
  assert.deepEqual(JSON.parse(fs.readFileSync(userscriptsFile, 'utf8')), { version: 1, scripts: 'not-an-array' },
    'a structurally invalid store remains untouched');

  const getSettings = handlers.get('linux-settings:get');
  assert.throws(
    () => getSettings({ sender: {}, senderFrame: {} }),
    /Settings request was rejected/
  );
  assert.throws(
    () => getSettings({ sender: managerContents, senderFrame: {} }),
    /Settings request was rejected/
  );
  const mainSettings = await getSettings({ sender: webContents, senderFrame: webContents.mainFrame });
  assert.equal(mainSettings.screenshotDelayWithZalo, 100);

  plugin.setKeepRecalledHandler((enabled) => plugin.store.setKeepRecalled(enabled));
  for (const enabled of [true, false]) {
    const toggleRequest = encodeURIComponent(JSON.stringify({ id: 'keep-' + enabled, method: 'setKeepRecalled', args: [enabled] }));
    win.emit('page-title-updated', { preventDefault() {} }, 'LINUX_ADVANCED_SETTINGS_RPC:' + toggleRequest);
    await new Promise((resolve) => setImmediate(resolve));
    await new Promise((resolve) => setImmediate(resolve));
    assert.equal(plugin.store.read().keepRecalled, enabled,
      'the native Settings RPC delegates Keep recalled changes to the feature owner and persists them');
    const toggleResponse = calls.filter((source) => source.includes('"id":"keep-' + enabled + '"')).at(-1);
    assert.ok(toggleResponse, 'the native renderer receives the Keep recalled persistence response');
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
      { canceled: false, filePaths: [audioFile] }
    ];
    const dialogCalls = [];
    const dialog = {
      showOpenDialog: async (...args) => {
        dialogCalls.push(args);
        return dialogResults.shift();
      }
    };
    const plugin = register({
      app,
      ipcMain,
      BrowserWindow: class extends EventEmitter {},
      dialog,
      devMode: { getStatus: () => ({ devModeEnabled: false, devModeForced: false }), setEnabled: async () => ({}) }
    });
    app.emit('browser-window-created', {}, win);
    webContents.emit('dom-ready');

    const pickSound = handlers.get('linux-settings:pick-sound');
    const event = { sender: webContents, senderFrame: webContents.mainFrame };
    assert.equal(await pickSound(event, 'ringtone'), null,
      'cancelling the native chooser resolves the pending Browse request without a selection');
    assert.equal(plugin.store.read().ringtone, '', 'cancellation does not mutate persisted sound settings');

    assert.equal(await pickSound(event, 'ringtone'), audioFile,
      'a selected path is returned only after the main-process store validates it');
    const saved = await handlers.get('linux-settings:save-sound')(event, 'ringtone', audioFile);
    assert.equal(saved.ringtone, audioFile);
    assert.equal(plugin.store.read().ringtone, audioFile,
      'the returned selection can be persisted through the normal save IPC');
    assert.equal(dialogCalls.length, 2);
    assert.equal(dialogCalls[0][0], win, 'the native chooser is parented to the Zalo window');
    assert.deepEqual(dialogCalls[0][1].properties, ['openFile']);
    assert.throws(() => pickSound({ sender: {}, senderFrame: {} }, 'ringtone'), /Settings request was rejected/);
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
    const handlers = new Map();
    const ipcMain = { handle(channel, handler) { handlers.set(channel, handler); } };
    const winContents = new EventEmitter();
    winContents.getURL = () => 'file:///app/pc-dist/index.html';
    winContents.executeJavaScript = () => Promise.resolve();
    const win = { webContents: winContents, isDestroyed: () => false };
    const advancedSettings = {
      assertManagerSender() {},
      getWindow: () => win,
      getLocale: () => 'vi'
    };
    userscriptsPlugin.register({ app, ipcMain, advancedSettings });
    const store = path.join(userData, 'userscripts.json');
    fs.writeFileSync(store, '{broken json');
    app.emit('browser-window-created', {}, win);

    const errors = [];
    const originalError = console.error;
    console.error = (...args) => errors.push(args);
    try {
      assert.doesNotThrow(() => winContents.emit('dom-ready'),
        'an unreadable Userscripts store must not throw from Electron dom-ready');
      assert.equal(fs.readFileSync(store, 'utf8'), '{broken json',
        'skipping injection preserves the corrupt file for recovery');
      assert.equal(errors.length, 2,
        'the parser and injection boundary both report the store failure without crashing the lifecycle');
      assert.equal(errors[1][0], '[Userscripts] Skipping script injection because the store is unavailable:');

      const invalidStore = JSON.stringify({ version: 1, scripts: [null] });
      fs.writeFileSync(store, invalidStore);
      const managerEvent = { sender: {}, senderFrame: {} };
      assert.throws(() => handlers.get('userscripts:list')(managerEvent), /Invalid Userscripts store/,
        'a syntactically valid store with an invalid record is rejected before CRUD');
      assert.doesNotThrow(() => winContents.emit('dom-ready'),
        'an invalid record must also be contained at the renderer injection boundary');
      assert.equal(fs.readFileSync(store, 'utf8'), invalidStore,
        'invalid records remain untouched for recovery');
      assert.equal(errors.length, 3, 'the invalid record is reported once at the injection boundary');
    } finally {
      console.error = originalError;
    }
  } finally {
    fs.rmSync(userData, { recursive: true, force: true });
  }
});

test('native component discovery unwraps Zalo forwardRef controls and preserves the Userscripts manager', () => {
  const source = fs.readFileSync(path.join(__dirname, '../plugins/advanced-settings/inject-menu.js'), 'utf8');
  const registrations = [];
  const window = {
    ZaloLanguage: { getLocale: () => 'vi' },
    ZaloPluginRegistry: {
      registerComponent: (spec) => { registrations.push(spec); return true; },
      registerSlot: () => true,
      updateSlot() {}
    },
    addEventListener() {},
    dispatchEvent() {}
  };
  class MutationObserver { observe() {} disconnect() {} }
  vm.runInNewContext(source, {
    window,
    document: { documentElement: {} },
    MutationObserver,
    CustomEvent: class {},
    console,
    setTimeout,
    clearTimeout
  });

  const byId = Object.fromEntries(registrations.map((spec) => [spec.id, spec]));
  const factory = (signature) => vm.runInNewContext(
    `(function randomizedWebpackFactory() { return ${JSON.stringify(signature)}; })`
  );
  const inputSignature = 'data-translate-placeholder textKey trailerText inputRef placeholder:';
  const buttonSignature = 'z--btn--v2 postIcon textArguments icon-only loading onMouseDown';
  const toggleSignature = 'z-toggle z-toggle toggle-checked toggle-unchecked preventToggleFromState';
  const headerSignature = 'setting-menu__header activeTitle onDefaultBack onDefaultClose compact';
  const scrollbarSignature = 'renderThumbVertical renderTrackVertical noHScroll dom_v2 getScrollTop';
  const stackPageSignature = 'stack-page pageId ResizeObserver noHScroll dom_v2 autoHide';
  const sectionSignature = 'setting-section-label setting-section-desc setting-section ri.SectionContent= setting-section-content';
  assert.equal(byId['advanced-settings-zalo-input'].moduleMatch('random-input-module', factory(inputSignature)), true);
  assert.equal(byId['advanced-settings-zalo-button'].moduleMatch('random-button-module', factory(buttonSignature)), true);
  assert.equal(byId['advanced-settings-zalo-toggle'].moduleMatch('random-toggle-module', factory(toggleSignature)), true);
  assert.equal(byId['advanced-settings-zalo-settings-header'].moduleMatch('random-header-module', factory(headerSignature)), true,
    'the compact Settings header is discovered from its component contract, not its webpack ID');
  assert.equal(byId['advanced-settings-zalo-scrollbar'].moduleMatch('random-scrollbar-module', factory(scrollbarSignature)), true,
    'the native scrollbar is discovered from its component contract, not its webpack ID');
  assert.equal(byId['advanced-settings-zalo-stack-page'].moduleMatch('random-stack-page-module', factory(stackPageSignature)), true,
    'the native StackPage transition/scroll wrapper is discovered without its randomized webpack ID');
  assert.equal(byId['advanced-settings-zalo-settings-section'].moduleMatch('random-section-module', factory(sectionSignature)), true,
    'the native Settings Section module is discovered together with its hidden SectionContent export');
  assert.equal(byId['advanced-settings-zalo-settings-section'].match(factory('setting-section-label setting-section-desc setting-section')), false,
    'a lookalike Section without the native SectionContent subcomponent is rejected');
  const nativeSectionComponent = factory('setting-section-label setting-section-desc setting-section');
  nativeSectionComponent.SectionContent = factory('setting-section-content');
  assert.equal(byId['advanced-settings-zalo-settings-section'].match(nativeSectionComponent), true,
    'the registered Section exposes the actual native SectionContent implementation');
  const wrongSectionComponent = factory('setting-section-label setting-section-desc setting-section');
  wrongSectionComponent.SectionContent = factory('unrelated-content-wrapper');
  assert.equal(byId['advanced-settings-zalo-settings-section'].match(wrongSectionComponent), false,
    'a Section with an unrelated static child component is rejected');
  for (const [key, signature, missingToken] of [
    ['Input', inputSignature, 'inputRef'],
    ['Button', buttonSignature, 'onMouseDown'],
    ['Toggle', toggleSignature, 'preventToggleFromState'],
    ['Header', headerSignature, 'onDefaultClose'],
    ['Scrollbar', scrollbarSignature, 'renderTrackVertical'],
    ['StackPage', stackPageSignature, 'ResizeObserver']
  ]) {
    const registration = byId['advanced-settings-zalo-' + (key === 'Header' ? 'settings-header' : key === 'StackPage' ? 'stack-page' : key.toLowerCase())];
    assert.equal(registration.match(factory(signature.replace(missingToken, 'unrelated-marker'))), false,
      key + ' rejects a near-match that lacks its distinguishing implementation marker');
  }
  assert.equal(byId['advanced-settings-zalo-input'].moduleMatch('ambiguous-module', {
    default: factory('textKey placeholder generic input'),
    helper: factory(buttonSignature)
  }), false, 'an export object with unrelated near-matches cannot capture the native Input');
  assert.equal(byId['advanced-settings-zalo-input'].moduleMatch('ambiguous-module', {
    default: factory(inputSignature),
    secondary: factory('unrelated helper component')
  }), true, 'a mixed export object is accepted only because one exported component satisfies the complete Input contract');
  assert.equal(byId['advanced-settings-zalo-input'].moduleMatch('renamed-module', factory(buttonSignature)), false,
    'Input registration rejects a different component even when its module ID is arbitrary');
  assert.equal(byId['advanced-settings-zalo-button'].moduleMatch('renamed-module', factory(inputSignature)), false,
    'Button registration must not capture the native Input module');
  assert.equal(byId['advanced-settings-zalo-input'].moduleMatch('cached-module', {
    default: factory(inputSignature)
  }), true, 'cached module exports use the same structural matcher as uninitialized factories');
  const forwardRefToggle = { $$typeof: Symbol.for('react.forward_ref'), render: factory(toggleSignature) };
  const memoForwardRefToggle = { $$typeof: Symbol.for('react.memo'), type: forwardRefToggle };
  const nestedMemoToggle = { $$typeof: Symbol.for('react.memo'), type: memoForwardRefToggle };
  const memoInput = { $$typeof: Symbol.for('react.memo'), type: factory(inputSignature) };
  const memoButton = { $$typeof: Symbol.for('react.memo'), type: factory(buttonSignature) };
  assert.equal(byId['advanced-settings-zalo-toggle'].match(forwardRefToggle), true);
  assert.equal(byId['advanced-settings-zalo-toggle'].match(memoForwardRefToggle), true);
  assert.equal(byId['advanced-settings-zalo-toggle'].match(nestedMemoToggle), true);
  assert.equal(byId['advanced-settings-zalo-input'].match(factory(inputSignature)), true);
  assert.equal(byId['advanced-settings-zalo-input'].match(memoInput), true);
  class NativeClassInput { render() { return 'data-translate-placeholder textKey trailerText inputRef placeholder:'; } }
  assert.equal(byId['advanced-settings-zalo-input'].match(NativeClassInput), true,
    'native class controls must be inspected through prototype.render, not only the constructor');
  assert.equal(byId['advanced-settings-zalo-button'].match(factory(buttonSignature)), true);
  assert.equal(byId['advanced-settings-zalo-button'].match(memoButton), true);
  assert.equal(byId['advanced-settings-zalo-settings-header'].match(factory(headerSignature)), true);
  class NativeScrollbar { render() { return 'renderThumbVertical renderTrackVertical noHScroll dom_v2 getScrollTop'; } }
  assert.equal(byId['advanced-settings-zalo-scrollbar'].match(NativeScrollbar), true,
    'native class components are inspected through render when registering the Zalo scrollbar');
  assert.match(source, /onChange: async \(next\) =>/);
  const normalizeSource = source.match(/function normalizeDelay\(value\) \{[\s\S]*?\n  \}/)?.[0];
  assert.ok(normalizeSource, 'delay normalization must be a directly testable helper');
  const normalizeDelay = vm.runInNewContext(`(${normalizeSource})`);
  assert.equal(normalizeDelay(-12), '0');
  assert.equal(normalizeDelay(12000), '10000');
  assert.equal(normalizeDelay(2.6), '3');
  assert.equal(normalizeDelay(''), '0');
  assert.match(source, /const value = normalizeDelay\(event\.target\.value\);[\s\S]*?scheduleSave\(statusKey, \(nextValue\) => saveDelay\(kind, nextValue, statusKey\), value\)/);
  assert.match(source, /flushSave\(statusKey\)/,
    'blur flushes the latest value held by the debounce entry, not a stale render closure');
  assert.match(source, /const flushSave = \(key\) => \{[\s\S]*?return runScheduledSave\(key, scheduled\);[\s\S]*?return savePromises\.current\[key\]/,
    'flushSave must use the latest scheduled value and await a save already started by blur');
  assert.match(source, /function runScheduledSave\(key, scheduled\) \{[\s\S]*?savePromises\.current\[key\] = promise/,
    'a timer or blur flush must publish the in-flight promise before another event can run');
  assert.match(source, /await flushSave\(kind\)/,
    'opening the picker must await the pending sound save before showing the native dialog');
  assert.match(source, /action\(tr\('browse'\), \(\) => browseSound\(kind\), 'medium', !!pending\['browse-' \+ kind\],/,
    'Browse must remain enabled while blur-triggered autosave is pending; its RPC is serialized behind the save');
  assert.match(source, /setSettings\(\(old\) => \(\{ \.\.\.old, \[kind\]: saved\[kind\] \}\)\)/);
  assert.match(source, /const key = kind === 'withZalo' \? 'screenshotDelayWithZalo' : 'screenshotDelayWithoutZalo';[\s\S]*?setSettings\(\(old\) => \(\{ \.\.\.old, \[key\]: saved\[key\] \}\)\)/);
  assert.match(source, /saveDelay\(kind, '', statusKey\)/, 'reset must retain the backend default sentinel');
  assert.match(source, /setting-section-content__item single/);
  assert.match(source, /fa fa-Chevron_Right_24_Line f24 undefined/);
  assert.match(source, /rpc\('openUserscripts'\)/);
  assert.match(source, /onKeyDown: \(event\) => \{/);
  assert.match(source, /'aria-label': tr\('userscriptsOpenLabel'\)/);
  assert.doesNotMatch(source, /tr\('openManager'\)|setting-section-content__item__status/,
    'the launcher does not render the redundant Open label');
  assert.match(source, /gap: 8, paddingBottom: 12/,
    'the ringtone row keeps native spacing below its input and action controls');
  assert.match(source, /saveDelay\(kind, '', statusKey\)[\s\S]*?\}, 'medium', !!pending\[statusKey\]\)\)/,
    'Screenshot Delay reset buttons do not use the width-changing native loading spinner');
  assert.match(source, /className: 'zl-group-input zl-group-input__lg'/);
  assert.match(source, /className: 'zl-input'/);
  assert.match(source, /create\(Input, \{/);
  assert.match(source, /moduleMatch: \(_moduleId, candidate\) => matchesModuleCandidate\(spec, candidate\)/,
    'native controls are discovered through their component contract instead of a webpack module ID');
  assert.doesNotMatch(source, /moduleId\s*===\s*['"]|moduleId\s*===\s*\w+/,
    'native component discovery must not compare against a fixed webpack module ID');
  assert.match(source, /create\(Header, \{ titleTextKey: tr\('soundTitle'\), noSticky: true \}\)/,
    'the native Header matches normal-width Settings positioning while retaining its compact subtitle');
  assert.doesNotMatch(source, /titleTextKey: tr\('menu\.open'\)/);
  assert.match(source, /create\(StackPage, \{ pageId: 'advanced-settings', noFirstInAnimation: true \}/,
    'Advanced Settings uses the native StackPage that owns its transition and correctly-sized Scrollbar');
  assert.match(source, /source\.includes\('stack-page'\).*?source\.includes\('ResizeObserver'\).*?source\.includes\('noHScroll'\)/s,
    'StackPage discovery is structural and captures Zalo’s own ResizeObserver/Scrollbar behavior');
  assert.match(source, /native\.SectionContent = component\.SectionContent/,
    'the hidden SectionContent wrapper is captured from the native Section component');
  assert.match(source, /create\(SectionContent, null, children\)/,
    'section contents use the native SectionContent component');
  assert.match(source, /className: 'setting--bottom'/,
    'the scroll body uses the same outer page wrapper as native Settings');
  assert.match(source, /description \? create\('span', \{ className: 'setting-section-content__description' \}, description\)/,
    'native row descriptions use the span element observed in Privacy and other Settings rows');
  assert.doesNotMatch(source, /create\('div', \{ className: 'setting-section-content__description'/,
    'no row or section hint substitutes a div for Zalo’s native description span');
  assert.match(source, /create\(Section, \{\s*titleKey: title, descKey: description, isFirstSection\s*\}/,
    'the native Section owns translated heading, badge, description and wrapper nesting');
  assert.doesNotMatch(source, /advanced-settings-panel|advanced-settings-scrollbar|advanced-settings-content|advanced-settings-delay-with-zalo/,
    'the Settings surface has no plugin-specific layout or CSS hooks');
  assert.match(source, /item && item\.error && item\.messageKey/,
    'only actionable errors should appear below settings, not successful save/toggle chatter');
  assert.match(source, /flushSave\(kind\);\s*\/\/ Autosave must not disable a focused input[\s\S]*?\}, !!pending\['browse-' \+ kind\]\)/,
    'the audio Input remains enabled while autosave is pending so it retains focus');
  assert.match(source, /flushSave\(statusKey\);[\s\S]*?\}, false\)\)/,
    'both Screenshot Delay native Inputs remain enabled while debounce and autosave are pending');
  assert.match(source, /kind === 'withZalo' \? \{ paddingBottom: 12 \} : null/,
    'Screenshot Delay adds bottom padding only to the first row when the native separator is omitted');

  const cssDirectory = path.join(__dirname, '../app/pc-dist');
  const nativeCssName = fs.readdirSync(cssDirectory).find((name) => /^default-login-startup-main-startup\..+\.css$/.test(name));
  assert.ok(nativeCssName, 'the native Settings startup stylesheet is resolved by stable asset prefix, not its hash');
  const nativeCss = fs.readFileSync(path.join(cssDirectory, nativeCssName), 'utf8');
  for (const selector of ['.setting-section-label{', '.setting-section-desc{', '.setting-section-content{', '.setting-section-content__item{', '.setting-section-content__item.first{', '.setting-section-content__item.last{', '.z-badge']) {
    assert.ok(nativeCss.includes(selector), 'Zalo owns the native Settings selector ' + selector);
  }

  const html = fs.readFileSync(path.join(__dirname, '../plugins/userscripts/manager.html'), 'utf8');
  assert.match(html, /id="script-list"/);
  assert.match(html, /id="script-code"/);
  assert.match(html, /src="manager-standalone\.js"/);
});

test('Advanced Settings delegates compact and normal Header branches to the native Settings Header', () => {
  const bundleDirectory = path.join(__dirname, '../app/pc-dist');
  const bundleName = fs.readdirSync(bundleDirectory).find((name) => /^compact-app-pc\..+\.js$/.test(name));
  assert.ok(bundleName, 'the current compact-app-pc bundle must be available for native Header contract verification');
  const bundlePath = path.join(bundleDirectory, bundleName);
  const bundle = fs.readFileSync(bundlePath, 'utf8');
  const headerStart = bundle.indexOf('"setting-menu__header"');
  assert.notEqual(headerStart, -1, 'the bundled native Settings Header implementation must be present');
  const header = bundle.slice(Math.max(0, headerStart - 1800), headerStart + 2600);
  for (const marker of ['activeTitle', 'onDefaultBack', 'onDefaultClose', 'compact', 'setting-menu__header']) {
    assert.ok(header.includes(marker), 'the native Header contract includes ' + marker);
  }
  assert.ok(header.includes('setting-right'), 'the normal-width Header branch remains part of the native component');

  const source = fs.readFileSync(path.join(__dirname, '../plugins/advanced-settings/inject-menu.js'), 'utf8');
  assert.match(source, /create\(Header, \{ titleTextKey: tr\('soundTitle'\) \}\)/);
  assert.match(source, /create\(StackPage, \{ pageId: 'advanced-settings', noFirstInAnimation: true \}/);
  assert.doesNotMatch(source, /advanced-settings-panel|advanced-settings-scrollbar|advanced-settings-content/,
    'the native Header and Scrollbar own the responsive Settings layout without local CSS');
  assert.equal(fs.existsSync(path.join(__dirname, '../plugins/advanced-settings/settings.css')), false);
});

test('native Settings Section exports its hidden SectionContent wrapper and owns the outer section shell', () => {
  const bundleDirectory = path.join(__dirname, '../app/pc-dist');
  const bundleName = fs.readdirSync(bundleDirectory).find((name) => /^compact-app-pc\..+\.js$/.test(name));
  assert.ok(bundleName, 'the current compact-app-pc bundle must be available for native Section contract verification');
  const bundle = fs.readFileSync(path.join(bundleDirectory, bundleName), 'utf8');
  const sectionStart = bundle.indexOf('const ri=e=>');
  assert.notEqual(sectionStart, -1, 'the native Settings Section implementation must be present');
  const sectionEnd = bundle.indexOf(';var si=ri', sectionStart);
  assert.notEqual(sectionEnd, -1, 'the native Section export boundary must be present');
  const implementation = bundle.slice(sectionStart, sectionEnd);
  for (const marker of ['titleKey:t=""', 'descKey:i=""', 'isFirstSection:l=!1', 'setting-section-label', 'setting-section-desc', 'setting-section-content']) {
    assert.ok(implementation.includes(marker), 'the native Section contract includes ' + marker);
  }
  assert.ok(implementation.includes('ri.SectionContent=({children:e,className:t=""})=>s.a.createElement("div",{className:"setting-section-content "+t},e)'),
    'SectionContent is a static native subcomponent that renders the setting-section-content wrapper');
  assert.ok(implementation.includes('s.a.createElement("div",{className:Object(o.a)("setting-section"'),
    'the native Section component itself owns the setting-section outer wrapper');
});
