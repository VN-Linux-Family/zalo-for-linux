'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const test = require('node:test');
const vm = require('node:vm');

const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

function createHarness() {
  const messages = require('../plugins/advanced-settings/locale.json').messages;
  const settings = {
    ringtone: '', ringback: '', screenshotDelayWithZalo: 100,
    screenshotDelayWithoutZalo: 500, keepRecalled: false,
    devModeEnabled: true, devModeForced: false, locale: 'vi'
  };
  const calls = [];
  let locale = 'vi';
  let registeredSlot;
  let hookIndex = 0;
  const hookState = [];
  const effects = [];
  let pendingEffects = [];
  let audioPlayCount = 0;
  const audioInstances = [];
  let nextSoundSaveGate = null;
  let nextDelaySaveGate = null;
  let nextPickerGate = null;
  let nextPickerResult = '/tmp/advanced-settings-test.wav';
  let nextPreviewGate = null;
  let nextAudioPlayError = null;
  let nextAudioPlayGate = null;
  const nextRpcErrors = new Map();
  let rpcTimeoutSchedules = 0;
  let confirmCalls = 0;
  let confirmResult = true;
  let unmounted = false;
  let stateUpdatesAfterUnmount = 0;

  function dispatch(method, args) {
    calls.push({ method, args });
    if (nextRpcErrors.has(method)) {
      const error = nextRpcErrors.get(method);
      nextRpcErrors.delete(method);
      throw error;
    }
    switch (method) {
      case 'get': return { ...settings, locale };
      case 'saveScreenshotDelay': {
        const persist = () => {
          const key = args[0] === 'withZalo' ? 'screenshotDelayWithZalo' : 'screenshotDelayWithoutZalo';
          const fallback = args[0] === 'withZalo' ? 100 : 500;
          settings[key] = args[1] === '' ? fallback : Number(args[1]);
          return { ...settings };
        };
        if (nextDelaySaveGate) {
          const gate = nextDelaySaveGate;
          nextDelaySaveGate = null;
          return gate.then(persist);
        }
        return persist();
      }
      case 'saveSound': {
        const persist = () => { settings[args[0]] = args[1]; return { ...settings }; };
        if (nextSoundSaveGate) {
          const gate = nextSoundSaveGate;
          nextSoundSaveGate = null;
          return gate.then(persist);
        }
        return persist();
      }
      case 'pickSound': {
        const selected = nextPickerResult;
        nextPickerResult = '/tmp/advanced-settings-test.wav';
        if (nextPickerGate) {
          const gate = nextPickerGate;
          nextPickerGate = null;
          return gate.then(() => selected);
        }
        return selected;
      }
      case 'previewSound': {
        const url = args[1] ? 'file://' + args[1] : 'file:///default-sound.mp3';
        if (nextPreviewGate) {
          const gate = nextPreviewGate;
          nextPreviewGate = null;
          return gate.then(() => url);
        }
        return url;
      }
      case 'setKeepRecalled': settings.keepRecalled = args[0]; return { ...settings };
      case 'setDevMode': settings.devModeEnabled = args[0]; return { devModeEnabled: args[0], devModeForced: false };
      case 'openUserscripts': return true;
      default: throw new Error('Unexpected RPC method: ' + method);
    }
  }

  const window = {
    __zaloAdvancedSettingsMessages: messages,
    ZaloLanguage: {
      getLocale: () => locale,
      translate: (_plugin, key, selectedLocale) => messages['advanced-settings.' + key]?.[selectedLocale] || key,
      registerPlugin: () => () => {}
    },
    ZaloPluginRegistry: {
      registerComponent(spec) {
        function NativeSection({ titleKey = '', descKey = '', isFirstSection = false }) {
          return `setting-section-label ${titleKey} setting-section-desc ${descKey} setting-section ${isFirstSection}`;
        }
        function NativeSectionContent() { return 'setting-section-content'; }
        NativeSection.SectionContent = NativeSectionContent;
        const components = {
          Input: function NativeInput() { return 'data-translate-placeholder placeholder: textKey'; },
          Button: function NativeButton() { return 'z--btn--v2 postIcon textArguments icon-only'; },
          Toggle: function NativeToggle() { return 'z-toggle z-toggle toggle-checked'; },
          Header: function NativeSettingsHeader() { return 'setting-menu__header activeTitle onDefaultBack onDefaultClose'; },
          Scrollbar: class NativeScrollbar { render() { return 'scroll-vertical renderThumbVertical'; } },
          StackPage: function NativeStackPage() { return 'stack-page pageId ResizeObserver noHScroll dom_v2 autoHide'; },
          Section: NativeSection
        };
        const component = components[spec.id.endsWith('-input') ? 'Input'
          : spec.id.endsWith('-button') ? 'Button'
            : spec.id.endsWith('-toggle') ? 'Toggle'
              : spec.id.endsWith('-header') ? 'Header'
              : spec.id.endsWith('-settings-section') ? 'Section'
                : spec.id.endsWith('-stack-page') ? 'StackPage' : 'Scrollbar'];
        spec.wrap(component, { moduleId: 'test-module' });
        return true;
      },
      registerSlot(_slot, item) { registeredSlot = item; return true; },
      updateSlot() {}
    },
    addEventListener() {},
    removeEventListener() {},
    dispatchEvent() {},
    confirm: () => { confirmCalls += 1; return confirmResult; }
  };

  const document = { documentElement: {} };
  Object.defineProperty(document, 'title', {
    get() { return ''; },
    set(value) {
      if (!value.startsWith('LINUX_ADVANCED_SETTINGS_RPC:')) return;
      const request = JSON.parse(decodeURIComponent(value.slice('LINUX_ADVANCED_SETTINGS_RPC:'.length)));
      queueMicrotask(() => {
        try { window.__zaloAdvancedReceive({ id: request.id, result: dispatch(request.method, request.args) }); }
        catch (error) { window.__zaloAdvancedReceive({ id: request.id, error: { message: error.message } }); }
      });
    }
  });

  class AudioMock {
    constructor(url) { this.src = url; this.listeners = {}; this.paused = true; this.playCount = 0; this.pauseCount = 0; this.loadCount = 0; audioInstances.push(this); }
    addEventListener(name, callback) { this.listeners[name] = callback; }
    removeEventListener(name, callback) { if (this.listeners[name] === callback) delete this.listeners[name]; }
    play() {
      audioPlayCount += 1;
      this.playCount += 1;
      this.paused = false;
      if (nextAudioPlayError) {
        const error = nextAudioPlayError;
        nextAudioPlayError = null;
        return Promise.reject(error);
      }
      if (nextAudioPlayGate) {
        const gate = nextAudioPlayGate;
        nextAudioPlayGate = null;
        return gate.promise;
      }
      return Promise.resolve();
    }
    pause() { this.pauseCount += 1; this.paused = true; }
    removeAttribute(name) { if (name === 'src') this.src = ''; }
    load() { this.loadCount += 1; }
  }
  class MutationObserverMock { observe() {} disconnect() {} }
  function harnessSetTimeout(callback, delay, ...args) {
    if (delay === 15000) rpcTimeoutSchedules += 1;
    return setTimeout(callback, delay, ...args);
  }

  const React = {
    Fragment: Symbol('Fragment'),
    createElement(type, props, ...children) {
      return { type, props: { ...(props || {}), children: children.length ? children : props?.children } };
    },
    useState(initial) {
      const index = hookIndex++;
      if (!(index in hookState)) hookState[index] = typeof initial === 'function' ? initial() : initial;
      return [hookState[index], (next) => {
        if (unmounted) stateUpdatesAfterUnmount += 1;
        hookState[index] = typeof next === 'function' ? next(hookState[index]) : next;
      }];
    },
    useRef(initial) {
      const index = hookIndex++;
      if (!(index in hookState)) hookState[index] = { current: initial };
      return hookState[index];
    },
    useEffect(effect, dependencies) {
      const index = hookIndex++;
      const previous = effects[index];
      const changed = !previous || !dependencies || dependencies.some((value, i) => value !== previous.dependencies[i]);
      if (changed) pendingEffects.push(() => {
        previous?.cleanup?.();
        effects[index] = { dependencies, cleanup: effect() };
      });
    }
  };

  const menuSource = fs.readFileSync(path.join(__dirname, '../plugins/advanced-settings/inject-menu.js'), 'utf8')
    .replace('const pending = Object.create(null);', 'const pending = window.__testPending = Object.create(null);');
  vm.runInNewContext(menuSource, {
    window, document, MutationObserver: MutationObserverMock, CustomEvent: class {},
    Audio: AudioMock, console, setTimeout: harnessSetTimeout, clearTimeout, queueMicrotask
  });

  function render() {
    hookIndex = 0;
    pendingEffects = [];
    const slotElement = registeredSlot.render(React);
    const panelElement = slotElement.type(slotElement.props);
    const tree = panelElement.type(panelElement.props);
    pendingEffects.forEach((run) => run());
    return tree;
  }

  function findAll(tree, predicate, found = []) {
    if (Array.isArray(tree)) { for (const child of tree) findAll(child, predicate, found); return found; }
    if (!tree || typeof tree !== 'object') return found;
    if (predicate(tree)) found.push(tree);
    findAll(tree.props?.children, predicate, found);
    return found;
  }

  function unmount() { unmounted = true; for (const effect of effects) effect?.cleanup?.(); }

  return {
    React, settings, calls, window, render, findAll, unmount,
    holdNextSoundSave() {
      let release;
      nextSoundSaveGate = new Promise((resolve) => { release = resolve; });
      return release;
    },
    holdNextDelaySave() {
      let release;
      nextDelaySaveGate = new Promise((resolve) => { release = resolve; });
      return release;
    },
    holdNextPicker(result = '/tmp/advanced-settings-test.wav') {
      let release;
      nextPickerResult = result;
      nextPickerGate = new Promise((resolve) => { release = resolve; });
      return release;
    },
    holdNextPreview() {
      let release;
      nextPreviewGate = new Promise((resolve) => { release = resolve; });
      return release;
    },
    holdNextAudioPlay() {
      let resolve;
      let reject;
      const promise = new Promise((res, rej) => { resolve = res; reject = rej; });
      nextAudioPlayGate = { promise };
      return { resolve, reject };
    },
    rejectNextAudioPlay(error = new Error('Audio playback rejected')) { nextAudioPlayError = error; },
    rejectNextRpc(method, error = new Error('fixture IPC rejection')) { nextRpcErrors.set(method, error); },
    setConfirmResult(value) { confirmResult = value; },
    get confirmCalls() { return confirmCalls; },
    get stateUpdatesAfterUnmount() { return stateUpdatesAfterUnmount; },
    get audioPlayCount() { return audioPlayCount; },
    get audioInstances() { return audioInstances; },
    get rpcTimeoutSchedules() { return rpcTimeoutSchedules; },
    get pendingRpcIds() { return Object.keys(window.__testPending); }
  };
}

test('Advanced Settings React controls persist on debounce, blur, unmount, reset, picker, preview and locale changes', async () => {
  const app = createHarness();
  const messages = require('../plugins/advanced-settings/locale.json').messages;
  app.render();
  await wait(10);
  let tree = app.render();
  assert.equal(tree.type.name, 'NativeStackPage', 'Advanced Settings uses Zalo’s native StackPage transition/scroll wrapper');
  assert.equal(tree.props.pageId, 'advanced-settings');
  assert.equal(tree.props.noFirstInAnimation, true);
  const nativeHeader = app.findAll(tree, (node) => node.type.name === 'NativeSettingsHeader')[0];
  const nativeSections = app.findAll(tree, (node) => node.type.name === 'NativeSection');
  const nativeSectionContents = app.findAll(tree, (node) => node.type.name === 'NativeSectionContent');
  assert.ok(nativeHeader,
    'Advanced Settings mounts the native Settings Header so its back/title/close bar appears in compact-width Settings');
  assert.equal(nativeHeader.props.titleTextKey, messages['advanced-settings.soundTitle'].vi,
    'the native Header owns the first section heading in normal-width Settings');
  assert.equal(nativeHeader.props.noSticky, true,
    'the normal-width Header uses the same non-sticky contract as the majority of native Settings pages');
  assert.equal(Object.hasOwn(nativeHeader.props, 'renderCompactSubtitle'), false,
    'the native Header keeps its default compact subtitle for the first section title');
  const pageContent = tree.props.children[0];
  assert.equal(pageContent.props.className, 'setting--bottom',
    'StackPage receives the native setting--bottom page body as its direct child');
  assert.equal(pageContent.props.children[0], nativeHeader,
    'the native Header is nested first inside setting--bottom, like native Settings pages');
  assert.equal(typeof app.window.ZaloAdvancedSettingsNative.Header, 'function',
    'the native Settings Header remains registered and available to the Settings host');
  assert.equal(nativeSections.length, 5, 'every Advanced Settings group uses Zalo native Section wrapper');
  assert.equal(nativeSectionContents.length, 5, 'every group uses the native SectionContent wrapper');
  assert.equal(nativeSections[0].props.titleKey, messages['advanced-settings.soundTitle'].vi);
  assert.equal(nativeSections[0].props.descKey, messages['advanced-settings.soundDescription'].vi);
  assert.equal(nativeSections[0].props.isFirstSection, true,
    'the first native Section delegates its normal-width title to Header and retains its compact title');
  assert.ok(nativeSections.slice(1).every((node) => node.props.isFirstSection === false
    && typeof node.props.titleKey === 'string' && node.props.titleKey.length > 0),
  'subsequent groups use native Section titles and do not create a second heading implementation');
  assert.ok(nativeSectionContents.every((node) => node.type === app.window.ZaloAdvancedSettingsNative.Section.SectionContent),
    'SectionContent is the actual hidden subcomponent attached to the registered native Section');
  assert.equal(pageContent.props.children[1].type, app.React.Fragment,
    'the native Sections follow Header inside the same setting--bottom wrapper');
  const nativeRowDescriptions = app.findAll(tree, (node) =>
    node.type === 'span' && node.props.className === 'setting-section-content__description');
  assert.ok(nativeRowDescriptions.length >= 6,
    'row descriptions and footnotes use Zalo’s native span element rather than a div');
  const nativeInputs = app.findAll(tree, (node) => node.type.name === 'NativeInput');
  assert.equal(nativeInputs.length, 4, 'all four settings fields are rendered through the registered native Zalo Input');
  for (const node of nativeInputs) {
    assert.equal(typeof node.props.onChange, 'function', 'native Input receives a controlled change callback');
    assert.equal(typeof node.props.onBlur, 'function', 'native Input receives a blur/flush callback');
    assert.equal(typeof node.props.value, 'string', 'native Input receives a controlled string value');
    assert.equal(node.props.className, 'zl-input', 'native Input receives Zalo input typography and control styling');
  }
  const defaultSoundPlaceholder = messages['advanced-settings.defaultZalo'].vi;
  for (const key of ['ringtone', 'ringback']) {
    const node = nativeInputs.find((item) => item.props['aria-label'] === messages['advanced-settings.' + key].vi);
    assert.equal(node.props.textKey, '', 'the native translator must not substitute a generic label for the sound placeholder');
    assert.equal(typeof node.props.inputRef, 'function', key + ' uses the native Input DOM ref for its translated placeholder');
    const domInput = { value: node.props.value, placeholder: ' ' };
    node.props.inputRef(domInput);
    assert.equal(domInput.placeholder, defaultSoundPlaceholder,
      key + ' displays the existing defaultZalo locale message as a real DOM placeholder');
    assert.equal(node.props.value, '', key + ' keeps the placeholder out of the controlled value');
  }
  const zaloInputWrappers = app.findAll(tree, (node) => node.type === 'div' && node.props.className === 'zl-group-input zl-group-input__lg');
  assert.equal(zaloInputWrappers.length, 4, 'each actual Zalo Input is nested in the native large input group wrapper');
  assert.ok(zaloInputWrappers.every((node) => node.props.children[0].type.name === 'NativeInput'),
    'native wrapper must contain the registered React Input rather than a hand-built HTML input');
  const delayWrappers = app.findAll(tree, (node) => node.type === 'div' && node.props?.style?.width === 120 && node.props?.style?.flex === '0 0 120px');
  assert.equal(delayWrappers.length, 2, 'both Screenshot Delay fields use the same compact width around the native Input');
  assert.deepEqual(delayWrappers.map((node) => node.props.style.width), [120, 120]);
  assert.deepEqual(delayWrappers.map((node) => node.props.style.flex), ['0 0 120px', '0 0 120px']);
  for (const wrapper of delayWrappers) {
    const zaloGroup = wrapper.props.children[0];
    assert.equal(zaloGroup.props.className, 'zl-group-input zl-group-input__lg');
    assert.equal(zaloGroup.props.children[0].type.name, 'NativeInput', 'delay wrapper must not replace Zalo Input');
    assert.equal(zaloGroup.props.children[0].props.className, 'zl-input',
      'the native Zalo stylesheet owns Input width and box sizing');
  }
  const userscriptsRow = app.findAll(tree, (node) => node.props?.className === 'flx flx-al-c flx-sp-btw setting-section-content__item single')[0];
  assert.ok(userscriptsRow, 'Userscripts launcher uses the native clickable Settings row pattern');
  assert.equal(userscriptsRow.props.role, 'button');
  assert.equal(userscriptsRow.props.tabIndex, 0);
  assert.equal(userscriptsRow.props['aria-label'], messages['advanced-settings.userscriptsTitle'].vi,
    'the launcher accessible name matches its visible action label');
  assert.deepEqual(userscriptsRow.props.children[0].props.children, [messages['advanced-settings.userscriptsTitle'].vi]);
  assert.equal(userscriptsRow.props.children[1].props.children[0].props.className, 'fa fa-Chevron_Right_24_Line f24 undefined');
  assert.equal(typeof userscriptsRow.props.onClick, 'function');
  assert.equal(typeof userscriptsRow.props.onKeyDown, 'function');
  const inputFor = (key) => app.findAll(tree, (node) => node.type.name === 'NativeInput' &&
    (node.props['aria-label'] === key || node.props['aria-label'] === messages['advanced-settings.' + key]?.vi))[0];
  const buttons = () => app.findAll(tree, (node) => node.type.name === 'NativeButton');

  const releasePendingSound = app.holdNextSoundSave();
  inputFor('ringtone').props.onChange({ target: { value: '/tmp/advanced-settings-focus-retention.wav' } });
  await wait(420);
  tree = app.render();
  assert.equal(inputFor('ringtone').props.disabled, false,
    'a pending debounced autosave must not disable and blur the focused native audio Input');
  releasePendingSound();
  await wait(10);

  await userscriptsRow.props.onClick();
  assert.ok(app.calls.some((call) => call.method === 'openUserscripts'), 'clicking the native Settings row opens the standalone Userscripts Manager');
  for (const key of ['Enter', ' ']) {
    let prevented = false;
    let clicked = false;
    userscriptsRow.props.onKeyDown({
      key,
      preventDefault() { prevented = true; },
      currentTarget: { click() { clicked = true; userscriptsRow.props.onClick(); } }
    });
    assert.equal(prevented, true, 'native launcher keyboard activation prevents page scrolling');
    assert.equal(clicked, true, 'native launcher forwards Enter and Space to its click action');
  }
  await wait(10);
  assert.equal(app.calls.filter((call) => call.method === 'openUserscripts').length, 3,
    'mouse, Enter and Space all request the standalone Userscripts Manager');

  const ringtoneRow = app.findAll(tree, (node) => node.props?.className === 'setting-section-content__item no-click flx flx-col first')[0];
  assert.equal(ringtoneRow.props.style.paddingBottom, 12,
    'the ringtone controls have the same native 12px bottom breathing room as the last grouped row');

  inputFor('screenshotDelayWithZalo').props.onChange({ target: { value: '321' } });
  await wait(450);
  assert.equal(app.settings.screenshotDelayWithZalo, 321, 'debounced onChange persists the new delay');

  tree = app.render();
  inputFor('ringtone').props.onChange({ target: { value: '/tmp/advanced-settings-ringtone.wav' } });
  await wait(450);
  assert.equal(app.settings.ringtone, '/tmp/advanced-settings-ringtone.wav', 'sound path debounce persists with its sound kind');

  tree = app.render();
  inputFor('screenshotDelayWithZalo').props.onChange({ target: { value: '654' } });
  inputFor('screenshotDelayWithZalo').props.onBlur({ target: { value: '999' } });
  await wait(10);
  assert.equal(app.settings.screenshotDelayWithZalo, 654, 'blur flushes a pending debounce immediately');

  tree = app.render();
  inputFor('ringtone').props.onChange({ target: { value: '/tmp/advanced-settings-unmount.wav' } });
  inputFor('screenshotDelayWithZalo').props.onChange({ target: { value: '777' } });
  app.unmount();
  await wait(10);
  assert.equal(app.settings.screenshotDelayWithZalo, 777, 'unmount flushes pending changes');
  assert.equal(app.settings.ringtone, '/tmp/advanced-settings-unmount.wav', 'unmount flushes pending sound paths with their kind');
  assert.equal(app.stateUpdatesAfterUnmount, 0, 'save completions must not update React state after unmount');

  // Remount from persisted values and exercise the native reset button.
  const remounted = createHarness();
  remounted.settings.screenshotDelayWithZalo = 777;
  remounted.render();
  await wait(10);
  let resetTree = remounted.render();
  const resetButtons = remounted.findAll(resetTree, (node) => node.type.name === 'NativeButton' && node.props.text === messagesForTest().reset);
  assert.ok(resetButtons.length >= 3, 'sound and delay reset buttons are native Button elements');
  await resetButtons[0].props.onClick();
  await wait(10);
  assert.equal(remounted.settings.ringtone, '', 'sound reset persists the empty default sentinel');
  await resetButtons[2].props.onClick();
  await wait(10);
  assert.equal(remounted.settings.screenshotDelayWithZalo, 100, 'reset sends the default sentinel to persistence');

  const beforePendingReset = remounted.calls.length;
  const pendingResetInput = remounted.findAll(resetTree, (node) => node.type.name === 'NativeInput' && node.props['aria-label'] === messagesForTest().ringtone)[0];
  pendingResetInput.props.onChange({ target: { value: '/tmp/advanced-settings-reset-race.wav' } });
  await resetButtons[0].props.onClick();
  await wait(450);
  const resetRaceCalls = remounted.calls.slice(beforePendingReset).filter((call) => call.method === 'saveSound' && call.args[0] === 'ringtone');
  assert.deepEqual(resetRaceCalls.map((call) => call.args[1]), [''],
    'reset cancels the pending debounce so an older value cannot be written after reset');
  assert.equal(remounted.calls.some((call) => call.method === 'saveSound' &&
    String(call.args[1]).includes(messages['advanced-settings.defaultZalo'].vi)), false,
  'the translated placeholder is never sent to persistence');

  resetTree = remounted.render();
  const ringtoneInput = remounted.findAll(resetTree, (node) => node.type.name === 'NativeInput' && node.props['aria-label'] === messagesForTest().ringtone)[0];
  const browse = remounted.findAll(resetTree, (node) => node.type.name === 'NativeButton' && node.props.text === messagesForTest().browse)[0];
  ringtoneInput.props.onChange({ target: { value: '/tmp/advanced-settings-pending.wav' } });
  // Reproduce a click before React commits a new render: both callbacks come
  // from the same render closure, while the debounce already holds a newer value.
  ringtoneInput.props.onChange({ target: { value: '/tmp/advanced-settings-newest.wav' } });
  const releasePendingSave = remounted.holdNextSoundSave();
  const browsePromise = browse.props.onClick();
  await wait(10);
  assert.equal(remounted.calls.some((call) => call.method === 'pickSound'), false,
    'Browse must wait for the in-flight pending autosave before opening the native picker');
  releasePendingSave();
  await browsePromise;
  await wait(10);
  assert.equal(remounted.settings.ringtone, '/tmp/advanced-settings-test.wav', 'picker result is persisted through saveSound');
  const pendingSaveIndex = remounted.calls.findIndex((call) => call.method === 'saveSound' && call.args[0] === 'ringtone' && call.args[1] === '/tmp/advanced-settings-newest.wav');
  const pickerIndex = remounted.calls.findIndex((call) => call.method === 'pickSound' && call.args[0] === 'ringtone');
  const selectedSaveIndex = remounted.calls.findIndex((call) => call.method === 'saveSound' && call.args[0] === 'ringtone' && call.args[1] === '/tmp/advanced-settings-test.wav');
  assert.ok(pendingSaveIndex >= 0,
    'Browse flushes the latest pending sound edit even when its handler comes from a stale render');
  assert.ok(pickerIndex > pendingSaveIndex,
    'the pending autosave must complete before the native file picker request');
  assert.ok(selectedSaveIndex > pickerIndex,
    'the selected file is saved after the native picker returns');
  assert.equal(remounted.calls.some((call) => call.method === 'saveSound' && call.args[0] === 'ringtone' && call.args[1] === '/tmp/advanced-settings-pending.wav'), false,
    'an older keystroke must not be saved over the latest pending value');
  assert.ok(remounted.calls.some((call) => call.method === 'saveSound' && call.args[0] === 'ringtone' && call.args[1] === '/tmp/advanced-settings-test.wav'),
    'the selected file is saved after the pending edit is flushed');
  const preview = remounted.findAll(resetTree, (node) => node.type.name === 'NativeButton' && node.props.text === messagesForTest().preview)[0];
  await preview.props.onClick();
  await wait(10);
  assert.equal(remounted.audioPlayCount, 1, 'preview action plays the selected audio URL');

  const toggles = remounted.findAll(resetTree, (node) => node.type.name === 'NativeToggle');
  await toggles[1].props.onChange(false);
  assert.equal(remounted.settings.devModeEnabled, false, 'Developer Mode toggle persists its disabled state');
  await toggles[1].props.onChange(true);
  assert.equal(remounted.settings.devModeEnabled, true, 'Developer Mode can be restored');

  remounted.window.__zaloAdvancedSetLocale('en');
  const englishTree = remounted.render();
  for (const key of ['ringtone', 'ringback']) {
    const node = remounted.findAll(englishTree, (item) => item.type.name === 'NativeInput'
      && item.props['aria-label'] === messages['advanced-settings.' + key].en)[0];
    const domInput = { value: node.props.value, placeholder: ' ' };
    node.props.inputRef(domInput);
    assert.equal(domInput.placeholder, messages['advanced-settings.defaultZalo'].en,
      key + ' placeholder follows the active English locale after rerender');
    assert.equal(node.props.value, key === 'ringtone' ? '/tmp/advanced-settings-test.wav' : '',
      key + ' retains its actual controlled value after locale change');
    assert.equal(domInput.value !== '', node.props.value !== '',
      key + ' visibility is governed by the real input value, not by storing placeholder text');
  }
  const englishSections = remounted.findAll(englishTree, (node) => node.type.name === 'NativeSection');
  assert.equal(englishSections[0].props.titleKey, messages['advanced-settings.soundTitle'].en,
    'the native Section title follows the English locale');
  assert.equal(englishSections[0].props.descKey, messages['advanced-settings.soundDescription'].en,
    'the native Section description follows the English locale');
  assert.deepEqual(remounted.findAll(englishTree, (node) => node.props?.className === 'flx flx-al-c flx-sp-btw setting-section-content__item single')[0].props.children[0].props.children,
    [messages['advanced-settings.userscriptsTitle'].en], 'Userscripts row label follows English locale');
  remounted.window.__zaloAdvancedSetLocale('vi');
  const vietnameseTree = remounted.render();
  const vietnameseSections = remounted.findAll(vietnameseTree, (node) => node.type.name === 'NativeSection');
  assert.equal(vietnameseSections[0].props.titleKey, messages['advanced-settings.soundTitle'].vi,
    'the native Section title can be restored to Vietnamese');
  for (const key of ['ringtone', 'ringback']) {
    const node = remounted.findAll(vietnameseTree, (item) => item.type.name === 'NativeInput'
      && item.props['aria-label'] === messages['advanced-settings.' + key].vi)[0];
    const domInput = { value: node.props.value, placeholder: ' ' };
    node.props.inputRef(domInput);
    assert.equal(domInput.placeholder, messages['advanced-settings.defaultZalo'].vi,
      key + ' placeholder returns to Vietnamese after locale change');
  }
  const deleteRingtone = remounted.findAll(vietnameseTree, (item) => item.type.name === 'NativeInput'
    && item.props['aria-label'] === messages['advanced-settings.ringtone'].vi)[0];
  deleteRingtone.props.onChange({ target: { value: '' } });
  await wait(450);
  const afterDeleteTree = remounted.render();
  const deletedRingtone = remounted.findAll(afterDeleteTree, (item) => item.type.name === 'NativeInput'
    && item.props['aria-label'] === messages['advanced-settings.ringtone'].vi)[0];
  const deletedDomInput = { value: deletedRingtone.props.value, placeholder: ' ' };
  deletedRingtone.props.inputRef(deletedDomInput);
  assert.equal(remounted.settings.ringtone, '', 'deleting the ringtone path persists the empty sentinel');
  assert.equal(deletedDomInput.placeholder, messages['advanced-settings.defaultZalo'].vi,
    'the native placeholder reappears after delete and autosave');
  remounted.unmount();
});

test('all native Default buttons stay spinner-free and width-stable while persistence is pending', async () => {
  const app = createHarness();
  const messages = require('../plugins/advanced-settings/locale.json').messages;
  app.render();
  await wait(10);
  let tree = app.render();
  const resetLabel = messages['advanced-settings.reset'].vi;
  const defaults = () => app.findAll(tree, (node) => node.type.name === 'NativeButton' && node.props.text === resetLabel);

  assert.equal(defaults().length, 4, 'both sound and both Screenshot Delay defaults use native Button controls');
  for (const [index, kind] of [[0, 'ringtone'], [1, 'ringback']]) {
    const release = app.holdNextSoundSave();
    const before = defaults()[index];
    assert.equal(before.props.loading, false, kind + ' Default starts without a spinner');
    const resetPromise = before.props.onClick();
    tree = app.render();
    const during = defaults()[index];
    assert.equal(during.type, before.type, kind + ' remains the same native Button component');
    assert.equal(during.props.disabled, true, kind + ' remains protected against duplicate reset writes');
    assert.equal(during.props.loading, false, kind + ' never renders a pending spinner or changes its intrinsic width');
    release();
    await resetPromise;
    tree = app.render();
  }

  for (const [index, key] of [[2, 'withZalo'], [3, 'withoutZalo']]) {
    const release = app.holdNextDelaySave();
    const before = defaults()[index];
    assert.equal(before.props.loading, false, key + ' Screenshot Delay Default starts without a spinner');
    const resetPromise = before.props.onClick();
    tree = app.render();
    const during = defaults()[index];
    assert.equal(during.type, before.type, key + ' remains the same native Button component');
    assert.equal(during.props.disabled, true, key + ' remains protected against duplicate reset writes');
    assert.equal(during.props.loading, false, key + ' never renders a pending spinner or changes its intrinsic width');
    release();
    await resetPromise;
    tree = app.render();
  }
  app.unmount();
});

test('both Screenshot Delay native Inputs stay enabled through overlapping debounce saves and blur', async () => {
  for (const scenario of [
    { key: 'screenshotDelayWithZalo', kind: 'withZalo', first: '101', latest: '1012' },
    { key: 'screenshotDelayWithoutZalo', kind: 'withoutZalo', first: '499', latest: '4998' }
  ]) {
    const app = createHarness();
    app.render();
    await wait(10);
    let tree = app.render();
    const findInput = () => app.findAll(tree, (node) => node.type.name === 'NativeInput'
      && node.props['aria-label'] === scenario.key)[0];
    const initial = findInput();
    assert.equal(initial.props.type, 'number', scenario.key + ' retains native numeric input behavior');
    assert.equal(initial.props.disabled, false);

    const releaseFirstSave = app.holdNextDelaySave();
    initial.props.onChange({ target: { value: scenario.first } });
    await wait(420);
    tree = app.render();
    const whileFirstSavePending = findInput();
    assert.equal(whileFirstSavePending.type, initial.type,
      scenario.key + ' keeps the same native React Input component type across state updates');
    assert.equal(whileFirstSavePending.props.disabled, false,
      scenario.key + ' must not be disabled when debounce starts its first save');

    whileFirstSavePending.props.onChange({ target: { value: scenario.latest } });
    tree = app.render();
    const afterFurtherTyping = findInput();
    assert.equal(afterFurtherTyping.props.value, scenario.latest,
      scenario.key + ' accepts additional digits while an earlier save remains in flight');
    assert.equal(afterFurtherTyping.props.disabled, false,
      scenario.key + ' remains enabled while the newer value is pending');
    afterFurtherTyping.props.onBlur({ target: { value: scenario.latest } });
    releaseFirstSave();
    await wait(20);

    assert.equal(app.settings[scenario.key], Number(scenario.latest),
      scenario.key + ' persists the newest value after the older in-flight save completes');
    const saves = app.calls.filter((call) => call.method === 'saveScreenshotDelay' && call.args[0] === scenario.kind);
    assert.deepEqual(saves.map((call) => call.args[1]), [scenario.first, scenario.latest],
      scenario.key + ' flushes the newest blur value after the older debounced save');
    app.unmount();
  }
});

test('Screenshot Delay Default buttons stay width-stable while their save is pending', async () => {
  const app = createHarness();
  app.render();
  await wait(10);
  let tree = app.render();
  const resetButtons = () => app.findAll(tree, (node) => node.type.name === 'NativeButton'
    && node.props.text === messagesForTest().reset);
  const initial = resetButtons().slice(2);
  assert.equal(initial.length, 2, 'both Screenshot Delay rows expose native Default buttons');
  assert.ok(initial.every((button) => button.props.loading === false),
    'idle Default buttons do not reserve a spinner state');

  const releaseSave = app.holdNextDelaySave();
  initial[0].props.onClick();
  await wait(10);
  tree = app.render();
  const pending = resetButtons().slice(2);
  assert.equal(pending[0].props.disabled, true,
    'the active Default action remains disabled to prevent duplicate saves');
  assert.equal(pending[0].props.loading, false,
    'the active Default action must not inject a width-changing native spinner');
  assert.equal(pending[1].props.loading, false,
    'the other Default button also remains spinner-free');
  releaseSave();
  await wait(10);
  app.unmount();
});

test('Browse stays enabled when blur has already started a pending sound autosave', async () => {
  const app = createHarness();
  app.render();
  await wait(10);
  let tree = app.render();
  const ringtone = app.findAll(tree, (node) => node.type.name === 'NativeInput' && node.props['aria-label'] === messagesForTest().ringtone)[0];
  const releaseSave = app.holdNextSoundSave();

  ringtone.props.onChange({ target: { value: '/tmp/advanced-settings-blur-pending.wav' } });
  ringtone.props.onBlur({ target: { value: '/tmp/advanced-settings-blur-pending.wav' } });
  await wait(10);

  tree = app.render();
  const browse = app.findAll(tree, (node) => node.type.name === 'NativeButton' && node.props.text === messagesForTest().browse)[0];
  assert.equal(browse.props.disabled, false,
    'the pending autosave must not disable Browse after blur begins the save');

  const browsePromise = browse.props.onClick();
  await wait(10);
  assert.equal(app.calls.some((call) => call.method === 'pickSound'), false,
    'the picker request remains queued until the blur-triggered autosave finishes');
  releaseSave();
  await browsePromise;

  const pendingSaveIndex = app.calls.findIndex((call) => call.method === 'saveSound' && call.args[1] === '/tmp/advanced-settings-blur-pending.wav');
  const pickerIndex = app.calls.findIndex((call) => call.method === 'pickSound');
  const selectedSaveIndex = app.calls.findIndex((call) => call.method === 'saveSound' && call.args[1] === '/tmp/advanced-settings-test.wav');
  assert.ok(pendingSaveIndex >= 0 && pickerIndex > pendingSaveIndex && selectedSaveIndex > pickerIndex,
    'blur autosave, picker and selected-file save execute in order');
  app.unmount();
});

test('native Browse RPC remains pending until the user closes the file chooser', async () => {
  const app = createHarness();
  app.render();
  await wait(10);
  const tree = app.render();
  const browse = app.findAll(tree, (node) => node.type.name === 'NativeButton' && node.props.text === messagesForTest().browse)[0];
  const initialTimeoutSchedules = app.rpcTimeoutSchedules;
  const releasePicker = app.holdNextPicker();

  const browsePromise = browse.props.onClick();
  await wait(10);
  assert.equal(app.calls.filter((call) => call.method === 'pickSound').length, 1,
    'Browse opens one native file chooser request');
  assert.equal(app.rpcTimeoutSchedules, initialTimeoutSchedules,
    'a user-controlled native dialog must not receive the generic 15-second RPC timeout');

  releasePicker();
  await browsePromise;
  assert.equal(app.settings.ringtone, '/tmp/advanced-settings-test.wav',
    'the selected path is still saved when the dialog eventually returns');
  app.unmount();
});

test('cancelling Browse releases the RPC queue and operation lock for the next selection', async () => {
  const app = createHarness();
  app.render();
  await wait(10);

  const firstTree = app.render();
  const firstBrowse = app.findAll(firstTree, (node) => node.type.name === 'NativeButton' && node.props.text === messagesForTest().browse)[0];
  const cancelPicker = app.holdNextPicker(null);
  const cancelled = firstBrowse.props.onClick();
  await wait(10);
  assert.equal(app.calls.filter((call) => call.method === 'pickSound').length, 1);
  cancelPicker();
  await cancelled;
  assert.equal(app.settings.ringtone, '', 'cancellation leaves the persisted sound unchanged');
  assert.deepEqual(app.pendingRpcIds, [], 'the completed cancellation response removes its pending RPC callback');

  const secondTree = app.render();
  const secondBrowse = app.findAll(secondTree, (node) => node.type.name === 'NativeButton' && node.props.text === messagesForTest().browse)[0];
  await secondBrowse.props.onClick();
  assert.deepEqual(app.pendingRpcIds, [], 'the selected-file response also removes its pending RPC callback');
  assert.equal(app.calls.filter((call) => call.method === 'pickSound').length, 2,
    'a new Browse request can run after the cancelled RPC has settled and cleaned up');
  assert.equal(app.settings.ringtone, '/tmp/advanced-settings-test.wav',
    'the subsequent selection is persisted normally');
  app.unmount();
});

test('audio preview buttons switch playback exclusively and toggling the active preview stops it', async () => {
  const app = createHarness();
  const messages = require('../plugins/advanced-settings/locale.json').messages;
  const previewLabel = messages['advanced-settings.preview'].vi;
  const stopLabel = messages['advanced-settings.stopPreview'].vi;
  app.render();
  await wait(10);

  let tree = app.render();
  const previewButton = (label) => app.findAll(tree, (node) => node.type.name === 'NativeButton' && node.props.text === label);
  await previewButton(previewLabel)[0].props.onClick();
  assert.equal(app.audioInstances.length, 1, 'the first preview creates one ringtone audio instance');
  assert.equal(app.audioInstances[0].paused, false, 'ringtone starts playing');

  tree = app.render();
  await previewButton(previewLabel)[0].props.onClick();
  assert.equal(app.audioInstances.length, 2, 'switching preview creates the ringback audio instance');
  assert.equal(app.audioInstances[0].paused, true, 'starting ringback pauses the currently playing ringtone');
  assert.equal(app.audioInstances[0].pauseCount, 1, 'the previous preview is stopped exactly once');
  assert.equal(app.audioInstances[1].paused, false, 'ringback starts after ringtone is stopped');
  assert.deepEqual(app.audioInstances.filter((audio) => !audio.paused), [app.audioInstances[1]],
    'at most one preview audio instance can be playing');

  tree = app.render();
  assert.equal(previewButton(stopLabel).length, 1, 'only the active ringback button changes to Stop preview');
  await previewButton(previewLabel)[0].props.onClick();
  assert.equal(app.audioInstances.length, 3, 'switching back creates a fresh ringtone preview');
  assert.equal(app.audioInstances[1].paused, true, 'switching back pauses ringback');
  assert.equal(app.audioInstances[2].paused, false, 'the newly selected ringtone preview plays');

  tree = app.render();
  await previewButton(stopLabel)[0].props.onClick();
  assert.equal(app.audioInstances[2].paused, true, 'clicking the active preview button stops playback');
  assert.deepEqual(app.audioInstances.filter((audio) => !audio.paused), [], 'no preview remains playing after Stop preview');
  app.unmount();
});

test('switching preview while the previous source is still loading only starts the latest selection', async () => {
  const app = createHarness();
  const messages = require('../plugins/advanced-settings/locale.json').messages;
  const previewLabel = messages['advanced-settings.preview'].vi;
  app.render();
  await wait(10);
  const tree = app.render();
  const buttons = app.findAll(tree, (node) => node.type.name === 'NativeButton' && node.props.text === previewLabel);
  const releaseFirstSource = app.holdNextPreview();

  const ringtoneRequest = buttons[0].props.onClick();
  await wait(5);
  const ringbackRequest = buttons[1].props.onClick();
  releaseFirstSource();
  await Promise.all([ringtoneRequest, ringbackRequest]);

  assert.equal(app.audioInstances.length, 1, 'the superseded ringtone response never constructs an Audio instance');
  assert.match(app.audioInstances[0].src, /default-sound\.mp3$/, 'only the latest ringback preview source is played');
  assert.equal(app.audioPlayCount, 1, 'only the latest preview starts playback');
  app.unmount();
});

test('a late play rejection from a switched preview cannot affect the newer playback', async () => {
  const app = createHarness();
  const previewLabel = require('../plugins/advanced-settings/locale.json').messages['advanced-settings.preview'].vi;
  app.render();
  await wait(10);
  const tree = app.render();
  const buttons = app.findAll(tree, (node) => node.type.name === 'NativeButton' && node.props.text === previewLabel);
  const playGate = app.holdNextAudioPlay();

  const ringtoneRequest = buttons[0].props.onClick();
  await wait(10);
  const ringtone = app.audioInstances[0];
  assert.equal(ringtone.paused, false, 'the first preview has entered its pending play operation');

  const ringbackRequest = buttons[1].props.onClick();
  await wait(10);
  const ringback = app.audioInstances[1];
  assert.equal(ringtone.paused, true, 'switching previews pauses the audio whose play promise is pending');
  assert.equal(ringtone.src, '', 'switching previews releases the pending audio source');
  assert.equal(ringback.paused, false, 'the new preview starts while the old play promise is pending');

  playGate.reject(Object.assign(new Error('play interrupted by source replacement'), { name: 'AbortError' }));
  await Promise.all([ringtoneRequest, ringbackRequest]);

  assert.equal(ringback.paused, false, 'the stale play rejection cannot stop the newer preview');
  assert.equal(ringback.src, 'file:///default-sound.mp3', 'the newer preview retains its source');
  assert.equal(app.findAll(app.render(), (node) => node.props?.role === 'alert').length, 0,
    'the stale rejection cannot publish an error on either preview row');
  app.unmount();
});

test('toggling the active preview stops audio while its play promise is pending', async () => {
  const app = createHarness();
  const messages = require('../plugins/advanced-settings/locale.json').messages;
  const previewLabel = messages['advanced-settings.preview'].vi;
  const stopLabel = messages['advanced-settings.stopPreview'].vi;
  app.render();
  await wait(10);
  const tree = app.render();
  const preview = app.findAll(tree, (node) => node.type.name === 'NativeButton' && node.props.text === previewLabel)[0];
  const playGate = app.holdNextAudioPlay();

  const previewRequest = preview.props.onClick();
  await wait(10);
  const audio = app.audioInstances[0];
  const stop = app.findAll(app.render(), (node) => node.type.name === 'NativeButton' && node.props.text === stopLabel)[0];
  assert.ok(stop, 'the pending preview is already exposed as an active toggle');
  await stop.props.onClick();
  assert.equal(audio.paused, true, 'toggling the active preview pauses it before play settles');
  assert.equal(audio.src, '', 'Stop releases the pending audio source');

  playGate.reject(Object.assign(new Error('play interrupted by Stop'), { name: 'AbortError' }));
  await previewRequest;
  assert.equal(audio.paused, true, 'the late play rejection cannot revive the stopped preview');
  assert.equal(app.findAll(app.render(), (node) => node.props?.role === 'alert').length, 0,
    'stopping a pending preview does not surface a stale playback error');
  app.unmount();
});

test('preview switching and unmount release audio resources and ignore stale callbacks', async () => {
  const app = createHarness();
  const previewLabel = require('../plugins/advanced-settings/locale.json').messages['advanced-settings.preview'].vi;
  app.render();
  await wait(10);
  let tree = app.render();
  const previewButtons = () => app.findAll(tree, (node) => node.type.name === 'NativeButton' && node.props.text === previewLabel);
  await previewButtons()[0].props.onClick();
  const ringtone = app.audioInstances[0];
  const staleError = ringtone.listeners.error;

  tree = app.render();
  await previewButtons()[0].props.onClick();
  assert.equal(ringtone.paused, true, 'switching preview pauses the previous Audio instance');
  assert.equal(ringtone.src, '', 'switching preview releases the previous media source');
  assert.equal(ringtone.loadCount, 1, 'switching preview resets the previous media resource');
  assert.deepEqual(Object.keys(ringtone.listeners), [], 'switching preview detaches old event listeners');

  staleError();
  const ringback = app.audioInstances[1];
  assert.equal(ringback.paused, false, 'a stale callback cannot stop the newer preview');
  app.unmount();
  assert.equal(ringback.paused, true, 'unmount pauses the active preview');
  assert.equal(ringback.src, '', 'unmount releases the active media source');
  assert.equal(ringback.loadCount, 1, 'unmount resets the active media resource');
  assert.deepEqual(Object.keys(ringback.listeners), [], 'unmount detaches active event listeners');
});

test('audio ended cleanup ignores a stale error event', async () => {
  const app = createHarness();
  const previewLabel = require('../plugins/advanced-settings/locale.json').messages['advanced-settings.preview'].vi;
  app.render();
  await wait(10);
  const tree = app.render();
  const preview = app.findAll(tree, (node) => node.type.name === 'NativeButton' && node.props.text === previewLabel)[0];
  await preview.props.onClick();
  const audio = app.audioInstances[0];
  const ended = audio.listeners.ended;
  const staleError = audio.listeners.error;

  ended();
  staleError();
  assert.equal(audio.paused, true, 'ended releases and pauses the completed preview');
  assert.equal(audio.src, '', 'ended releases the media source');
  assert.equal(audio.loadCount, 1, 'ended resets the media resource exactly once');
  assert.deepEqual(Object.keys(audio.listeners), [], 'ended detaches both listeners before a later error can fire');
  const afterEnded = app.render();
  assert.equal(app.findAll(afterEnded, (node) => node.props?.role === 'alert').length, 0,
    'a late error callback after ended does not publish a stale preview error');
  app.unmount();
});

test('an active audio error releases its media resource and reports the preview error', async () => {
  const app = createHarness();
  const messages = require('../plugins/advanced-settings/locale.json').messages;
  const previewLabel = messages['advanced-settings.preview'].vi;
  app.render();
  await wait(10);
  const tree = app.render();
  const preview = app.findAll(tree, (node) => node.type.name === 'NativeButton' && node.props.text === previewLabel)[0];
  await preview.props.onClick();
  const audio = app.audioInstances[0];

  audio.listeners.error();
  assert.equal(audio.paused, true, 'an active media error pauses the failed preview');
  assert.equal(audio.src, '', 'an active media error releases the source');
  assert.equal(audio.loadCount, 1, 'an active media error resets the resource');
  const afterError = app.render();
  const alert = app.findAll(afterError, (node) => node.props?.role === 'alert')[0];
  assert.equal(alert.type, 'span', 'inline row errors use the native description span element');
  assert.equal(alert.props.children[0], messages['advanced-settings.previewError'].vi,
    'an active media error is surfaced in the ringtone row');
  app.unmount();
});

test('a rejected audio play promise releases the preview and reports its error', async () => {
  const app = createHarness();
  const messages = require('../plugins/advanced-settings/locale.json').messages;
  const previewLabel = messages['advanced-settings.preview'].vi;
  app.render();
  await wait(10);
  const tree = app.render();
  const preview = app.findAll(tree, (node) => node.type.name === 'NativeButton' && node.props.text === previewLabel)[0];
  app.rejectNextAudioPlay(new Error('NotAllowedError'));

  await preview.props.onClick();
  const audio = app.audioInstances[0];
  assert.equal(audio.paused, true, 'a rejected play promise pauses the preview');
  assert.equal(audio.src, '', 'a rejected play promise releases the source');
  assert.equal(audio.loadCount, 1, 'a rejected play promise resets the resource');
  const afterReject = app.render();
  const alert = app.findAll(afterReject, (node) => node.props?.role === 'alert')[0];
  assert.equal(alert.props.children[0], messages['advanced-settings.errorGeneric'].vi,
    'a rejected play promise is reported through the existing error mapping');
  app.unmount();
});

test('Keep recalled and Developer Mode roll back rejected RPCs and release their operation locks', async () => {
  const app = createHarness();
  app.render();
  await wait(10);

  let tree = app.render();
  let toggles = app.findAll(tree, (node) => node.type.name === 'NativeToggle');
  assert.equal(toggles.length, 2);

  app.rejectNextRpc('setKeepRecalled', Object.assign(new Error('recalled write rejected'), { code: 'ADVANCED_SETTINGS_INVALID_VALUE' }));
  await toggles[0].props.onChange(true);
  assert.equal(app.settings.keepRecalled, false, 'a rejected Keep recalled write restores the previous persisted value');
  tree = app.render();
  toggles = app.findAll(tree, (node) => node.type.name === 'NativeToggle');
  assert.equal(toggles[0].props.checked, false, 'the controlled Keep recalled Toggle reflects the rollback');
  assert.equal(toggles[0].props.disabled, false, 'the Keep recalled operation lock is released after rejection');
  await toggles[0].props.onChange(true);
  assert.equal(app.settings.keepRecalled, true, 'a retry succeeds after the failed Keep recalled RPC');

  tree = app.render();
  toggles = app.findAll(tree, (node) => node.type.name === 'NativeToggle');
  app.rejectNextRpc('setDevMode', new Error('Dev Mode write rejected'));
  await toggles[1].props.onChange(false);
  assert.equal(app.settings.devModeEnabled, true, 'a rejected Developer Mode write restores the previous value');
  tree = app.render();
  toggles = app.findAll(tree, (node) => node.type.name === 'NativeToggle');
  assert.equal(toggles[1].props.checked, true, 'the controlled Developer Mode Toggle reflects the rollback');
  assert.equal(toggles[1].props.disabled, false, 'the Developer Mode operation lock is released after rejection');
  await toggles[1].props.onChange(false);
  assert.equal(app.settings.devModeEnabled, false, 'a retry succeeds after the failed Developer Mode RPC');

  assert.equal(app.calls.filter((call) => call.method === 'setKeepRecalled').length, 2);
  assert.equal(app.calls.filter((call) => call.method === 'setDevMode').length, 2);
  assert.deepEqual(app.pendingRpcIds, [], 'all successful and rejected RPC responses clean up their callbacks');
  app.unmount();
});

test('Keep recalled native Toggle persists both states without a confirmation popup', async () => {
  const app = createHarness();
  app.render();
  await wait(10);
  let tree = app.render();
  let toggles = app.findAll(tree, (node) => node.type.name === 'NativeToggle');

  assert.equal(toggles.length, 2, 'both settings use the registered native Zalo Toggle');
  assert.equal(toggles[0].props.checked, false, 'Keep recalled starts from the persisted off value');
  await toggles[0].props.onChange(true);
  assert.equal(app.settings.keepRecalled, true, 'enabling Keep recalled persists true');
  assert.deepEqual(app.calls.filter((call) => call.method === 'setKeepRecalled').map((call) => call.args), [[true]]);
  assert.equal(app.confirmCalls, 0, 'enabling does not show the destructive disable confirmation');

  tree = app.render();
  toggles = app.findAll(tree, (node) => node.type.name === 'NativeToggle');
  assert.equal(toggles[0].props.checked, true, 'controlled Toggle reflects the saved enabled value');
  await toggles[0].props.onChange(false);
  assert.equal(app.settings.keepRecalled, false, 'disabling Keep recalled persists false');
  assert.deepEqual(app.calls.filter((call) => call.method === 'setKeepRecalled').map((call) => call.args), [[true], [false]]);
  assert.equal(app.confirmCalls, 0, 'disabling does not show a confirmation popup');

  tree = app.render();
  toggles = app.findAll(tree, (node) => node.type.name === 'NativeToggle');
  assert.equal(toggles[0].props.checked, false, 'controlled Toggle reflects the restored off value');
  app.unmount();
});

test('repeated Browse activations share one pending save and open only one picker', async () => {
  const app = createHarness();
  app.render();
  await wait(10);
  const tree = app.render();
  const ringtone = app.findAll(tree, (node) => node.type.name === 'NativeInput' && node.props['aria-label'] === messagesForTest().ringtone)[0];
  const browse = app.findAll(tree, (node) => node.type.name === 'NativeButton' && node.props.text === messagesForTest().browse)[0];
  const releaseSave = app.holdNextSoundSave();

  ringtone.props.onChange({ target: { value: '/tmp/advanced-settings-double-browse.wav' } });
  const firstBrowse = browse.props.onClick();
  const secondBrowse = browse.props.onClick();
  await wait(10);
  assert.equal(app.calls.filter((call) => call.method === 'pickSound').length, 0,
    'neither picker may open before the shared pending autosave completes');

  releaseSave();
  await Promise.all([firstBrowse, secondBrowse]);
  assert.equal(app.calls.filter((call) => call.method === 'pickSound').length, 1,
    'rapid repeated Browse activations must not open multiple native dialogs');
  assert.equal(app.calls.filter((call) => call.method === 'saveSound' && call.args[0] === 'ringtone').length, 2,
    'the pending value and the single selected file are persisted once each');
  app.unmount();
});

test('unmount during a pending Browse flush persists the edit without opening a stale picker', async () => {
  const app = createHarness();
  app.render();
  await wait(10);
  const tree = app.render();
  const ringtone = app.findAll(tree, (node) => node.type.name === 'NativeInput' && node.props['aria-label'] === messagesForTest().ringtone)[0];
  const browse = app.findAll(tree, (node) => node.type.name === 'NativeButton' && node.props.text === messagesForTest().browse)[0];
  const releaseSave = app.holdNextSoundSave();

  ringtone.props.onChange({ target: { value: '/tmp/advanced-settings-unmount-browse.wav' } });
  const browsePromise = browse.props.onClick();
  await wait(10);
  app.unmount();
  releaseSave();
  await browsePromise;

  assert.equal(app.settings.ringtone, '/tmp/advanced-settings-unmount-browse.wav',
    'unmount must not discard the pending sound edit');
  assert.equal(app.calls.filter((call) => call.method === 'pickSound').length, 0,
    'the native picker must not open after the Settings panel has unmounted');
});

test('unmount invalidates an audio preview request that is still awaiting IPC', async () => {
  const app = createHarness();
  app.render();
  await wait(10);
  const tree = app.render();
  const preview = app.findAll(tree, (node) => node.type.name === 'NativeButton' && node.props.text === messagesForTest().preview)[0];
  const releasePreview = app.holdNextPreview();

  const previewPromise = preview.props.onClick();
  await wait(10);
  app.unmount();
  releasePreview();
  await previewPromise;

  assert.equal(app.audioPlayCount, 0, 'a late preview response must not start audio after unmount');
  assert.equal(app.stateUpdatesAfterUnmount, 0, 'a late preview response must not update React state after unmount');
});

test('editing a sound invalidates an older preview request still awaiting IPC', async () => {
  const app = createHarness();
  app.render();
  await wait(10);
  const tree = app.render();
  const ringtone = app.findAll(tree, (node) => node.type.name === 'NativeInput' && node.props['aria-label'] === messagesForTest().ringtone)[0];
  const preview = app.findAll(tree, (node) => node.type.name === 'NativeButton' && node.props.text === messagesForTest().preview)[0];
  const releasePreview = app.holdNextPreview();

  const previewPromise = preview.props.onClick();
  await wait(10);
  ringtone.props.onChange({ target: { value: '/tmp/advanced-settings-new-sound.wav' } });
  releasePreview();
  await previewPromise;

  assert.equal(app.audioPlayCount, 0, 'an old preview response must not play after the sound path changes');
  app.unmount();
  await wait(10);
});

function messagesForTest() {
  const messages = require('../plugins/advanced-settings/locale.json').messages;
  return Object.fromEntries(['reset', 'browse', 'preview', 'ringtone'].map((key) => [key, messages['advanced-settings.' + key].vi]));
}
