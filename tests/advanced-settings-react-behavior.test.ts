// @ts-nocheck
'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const test = require('node:test');
const vm = require('node:vm');
const { ROOT } = require('../scripts/utils/paths');

const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

function createHarness({ confirmManagerAvailable = true } = {}) {
    const messages = {
        ...require('../plugins/advanced-settings/locale.json').messages,
        ...require('../plugins/userscripts/locale.json').messages,
    };
    const settings = {
        ringtone: '',
        ringback: '',
        zcapDelayWithZalo: 0,
        zcapDelayWithoutZalo: 0,
        keepRecalled: false,
        cameraBackend: 'auto',
        audioBackend: 'auto',
        devModeEnabled: true,
        devModeForced: false,
        locale: 'vi',
    };
    const calls = [];
    const titleWrites = [];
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
    const userscripts = [];
    let importedUserscript = null;
    let nextUserscriptsListGate = null;
    const navigationCalls = [];
    const navigationContext = {
        _currentValue: {
            currentPage: 'advanced-settings',
            backable: false,
            goTo(pageId) {
                navigationCalls.push({ method: 'goTo', pageId });
                this.currentPage = pageId;
                this.backable = true;
            },
            back() {
                navigationCalls.push({ method: 'back' });
                this.currentPage = 'advanced-settings';
                this.backable = false;
            },
        },
    };
    let rpcTimeoutSchedules = 0;
    let confirmCalls = 0;
    let confirmResult = true;
    let autoResolveConfirm = true;
    let activeConfirm = null;
    let confirmConfig = null;
    let confirmCloseCalls = 0;
    let confirmAddCalls = 0;
    let confirmDeleteCalls = 0;
    const confirmRegistrations = new Set();
    const confirmListeners = new Map();
    let heldConfirm = null;
    let nativeConfirmCalls = 0;
    const confirmKey = ({ windowId, name }) => String(windowId) + ':' + name;
    const sharedConfirmIdentity = { windowId: '1', name: 'confirm_modal' };
    confirmRegistrations.add(confirmKey(sharedConfirmIdentity));
    const confirmManager = {
        on(event, identity, callback) {
            if (event !== 'beforeClose')
                throw new Error('Unexpected ConfirmManagerV2 event: ' + event);
            const key = confirmKey(identity);
            confirmListeners.set(key, [...(confirmListeners.get(key) || []), callback]);
        },
        openConfirm(options) {
            if (!confirmRegistrations.has(confirmKey(options))) return;
            confirmCalls += 1;
            confirmConfig = options;
            activeConfirm = options;
            if (autoResolveConfirm)
                queueMicrotask(() => {
                    const callback = confirmResult ? options.params.onOk : options.params.onCancel;
                    if (typeof callback === 'function') callback();
                    if (activeConfirm === options) this.closeConfirm(options);
                });
            else heldConfirm = options;
        },
        isVisible(identity) {
            return activeConfirm !== null && confirmKey(activeConfirm) === confirmKey(identity);
        },
        closeConfirm(identity) {
            if (!this.isVisible(identity)) return;
            confirmCloseCalls += 1;
            for (const listener of confirmListeners.get(confirmKey(identity)) || []) listener();
            activeConfirm = null;
        },
    };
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
            case 'get':
                return { ...settings, locale };
            case 'saveDeviceBackends': {
                settings.cameraBackend = args[0];
                settings.audioBackend = args[1];
                return {
                    cameraBackend: settings.cameraBackend,
                    audioBackend: settings.audioBackend,
                };
            }
            case 'saveScreenshotDelay': {
                const persist = () => {
                    const key =
                        args[0] === 'withZalo' ? 'zcapDelayWithZalo' : 'zcapDelayWithoutZalo';
                    const fallback = args[0] === 'withZalo' ? 0 : 0;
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
                const persist = () => {
                    settings[args[0]] = args[1];
                    return { ...settings };
                };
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
            case 'setKeepRecalled':
                settings.keepRecalled = args[0];
                return { ...settings };
            case 'setDevMode':
                settings.devModeEnabled = args[0];
                return { devModeEnabled: args[0], devModeForced: false };
            case 'userscripts:list': {
                const result = userscripts.map((script) => ({ ...script }));
                if (nextUserscriptsListGate) {
                    const gate = nextUserscriptsListGate;
                    nextUserscriptsListGate = null;
                    return gate.then(() => result);
                }
                return result;
            }
            case 'userscripts:save': {
                const input = args[0];
                const saved = {
                    ...input,
                    id: input.id || 'userscript-' + (userscripts.length + 1),
                    description: '',
                    version: '',
                };
                const index = userscripts.findIndex((script) => script.id === saved.id);
                if (index >= 0) userscripts[index] = saved;
                else userscripts.unshift(saved);
                const result = { ...saved };
                delete result.code;
                return result;
            }
            case 'userscripts:toggle': {
                const script = userscripts.find((item) => item.id === args[0]);
                if (!script)
                    throw Object.assign(new Error('Userscript not found'), {
                        code: 'USERSCRIPTS_SCRIPT_NOT_FOUND',
                    });
                script.enabled = args[1];
                return { ...script };
            }
            case 'userscripts:remove': {
                const index = userscripts.findIndex((script) => script.id === args[0]);
                if (index < 0)
                    throw Object.assign(new Error('Userscript not found'), {
                        code: 'USERSCRIPTS_SCRIPT_NOT_FOUND',
                    });
                userscripts.splice(index, 1);
                return true;
            }
            case 'userscripts:import-file': {
                const result = importedUserscript;
                importedUserscript = null;
                return result;
            }
            default:
                throw new Error('Unexpected RPC method: ' + method);
        }
    }

    const window = {
        __zaloAdvancedSettingsMessages: messages,
        ZaloLanguage: {
            getLocale: () => locale,
            translate: (_plugin, key, selectedLocale) =>
                messages['advanced-settings.' + key]?.[selectedLocale] || key,
            registerPlugin: () => () => {},
        },
        ZaloPluginRegistry: {
            registerModuleHook(spec) {
                if (confirmManagerAvailable)
                    spec.transform({ exports: { ConfirmManagerV2: confirmManager } });
                return true;
            },
            registerComponent(spec) {
                function NativeSection({ titleKey = '', descKey = '', isFirstSection = false }) {
                    return `setting-section-label ${titleKey} setting-section-desc ${descKey} setting-section ${isFirstSection}`;
                }
                function NativeSectionContent() {
                    return 'setting-section-content';
                }
                NativeSection.SectionContent = NativeSectionContent;
                const components = {
                    Input: function NativeInput() {
                        return 'data-translate-placeholder placeholder: textKey';
                    },
                    Button: function NativeButton() {
                        return 'z--btn--v2 postIcon textArguments icon-only';
                    },
                    Toggle: function NativeToggle() {
                        return 'z-toggle z-toggle toggle-checked';
                    },
                    Select: function NativeSelect() {
                        return 'z-dropdown-preview popoverProps autoJumpToActive onClickPreview options checked';
                    },
                    Header: function NativeSettingsHeader() {
                        return 'setting-menu__header activeTitle onDefaultBack onDefaultClose';
                    },
                    Scrollbar: class NativeScrollbar {
                        render() {
                            return 'scroll-vertical renderThumbVertical';
                        }
                    },
                    StackPage: function NativeStackPage() {
                        return 'stack-page pageId ResizeObserver noHScroll dom_v2 autoHide';
                    },
                    Section: NativeSection,
                };
                const component =
                    components[
                        spec.id.endsWith('-input')
                            ? 'Input'
                            : spec.id.endsWith('-button')
                              ? 'Button'
                              : spec.id.endsWith('-toggle')
                                ? 'Toggle'
                                : spec.id.endsWith('-select')
                                  ? 'Select'
                                  : spec.id.endsWith('-header')
                                    ? 'Header'
                                    : spec.id.endsWith('-settings-section')
                                      ? 'Section'
                                      : spec.id.endsWith('-stack-page')
                                        ? 'StackPage'
                                        : 'Scrollbar'
                    ];
                if (spec.id.endsWith('-select')) {
                    assert.equal(
                        spec.match(component),
                        true,
                        'the native Select registration matches Zalo’s Popover V3 / zmenu React component signature',
                    );
                }
                spec.wrap(component, {
                    moduleId: 'test-module',
                    exports: spec.id.endsWith('-stack-page') ? { b: navigationContext } : {},
                });
                return true;
            },
            registerSlot(_slot, item) {
                registeredSlot = item;
                return true;
            },
            updateSlot() {},
        },
        addEventListener() {},
        removeEventListener() {},
        dispatchEvent() {},
        confirm: () => {
            nativeConfirmCalls += 1;
            throw new Error('Userscripts must use Zalo ConfirmManagerV2');
        },
    };

    const document = { documentElement: {} };
    Object.defineProperty(document, 'title', {
        get() {
            return '';
        },
        set(value) {
            titleWrites.push(value);
            if (!value.startsWith('LINUX_ADVANCED_SETTINGS_RPC:')) return;
            const requestId = value.slice('LINUX_ADVANCED_SETTINGS_RPC:'.length);
            const request = window.__zaloAdvancedTakeRequest(requestId);
            queueMicrotask(() => {
                if (!request) {
                    window.__zaloAdvancedReceive({
                        id: requestId,
                        error: { message: 'Invalid or expired request' },
                    });
                    return;
                }
                try {
                    window.__zaloAdvancedReceive({
                        id: request.id,
                        result: dispatch(request.method, request.args),
                    });
                } catch (error) {
                    window.__zaloAdvancedReceive({
                        id: request.id,
                        error: { message: error.message },
                    });
                }
            });
        },
    });

    class AudioMock {
        constructor(url) {
            this.src = url;
            this.listeners = {};
            this.paused = true;
            this.playCount = 0;
            this.pauseCount = 0;
            this.loadCount = 0;
            audioInstances.push(this);
        }
        addEventListener(name, callback) {
            this.listeners[name] = callback;
        }
        removeEventListener(name, callback) {
            if (this.listeners[name] === callback) delete this.listeners[name];
        }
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
        pause() {
            this.pauseCount += 1;
            this.paused = true;
        }
        removeAttribute(name) {
            if (name === 'src') this.src = '';
        }
        load() {
            this.loadCount += 1;
        }
    }
    class MutationObserverMock {
        observe() {}
        disconnect() {}
    }
    function harnessSetTimeout(callback, delay, ...args) {
        if (delay === 15000) rpcTimeoutSchedules += 1;
        return setTimeout(callback, delay, ...args);
    }

    const React = {
        Fragment: Symbol('Fragment'),
        createElement(type, props, ...children) {
            return {
                type,
                props: { ...props, children: children.length ? children : props?.children },
            };
        },
        createContext(defaultValue) {
            return { _currentValue: defaultValue };
        },
        useContext(context) {
            hookIndex++;
            return context._currentValue;
        },
        useState(initial) {
            const index = hookIndex++;
            if (!(index in hookState))
                hookState[index] = typeof initial === 'function' ? initial() : initial;
            return [
                hookState[index],
                (next) => {
                    if (unmounted) stateUpdatesAfterUnmount += 1;
                    hookState[index] = typeof next === 'function' ? next(hookState[index]) : next;
                },
            ];
        },
        useRef(initial) {
            const index = hookIndex++;
            if (!(index in hookState)) hookState[index] = { current: initial };
            return hookState[index];
        },
        useEffect(effect, dependencies) {
            const index = hookIndex++;
            const previous = effects[index];
            const changed =
                !previous ||
                !dependencies ||
                dependencies.some((value, i) => value !== previous.dependencies[i]);
            if (changed)
                pendingEffects.push(() => {
                    previous?.cleanup?.();
                    effects[index] = { dependencies, cleanup: effect() };
                });
        },
    };

    const menuSource = fs
        .readFileSync(path.join(__dirname, '../plugins/advanced-settings/inject-menu.js'), 'utf8')
        .replace(
            'const pending = Object.create(null);',
            'const pending = window.__testPending = Object.create(null);',
        );
    vm.runInNewContext(menuSource, {
        window,
        document,
        MutationObserver: MutationObserverMock,
        CustomEvent: class {},
        Audio: AudioMock,
        console,
        setTimeout: harnessSetTimeout,
        clearTimeout,
        queueMicrotask,
    });

    let lastTree = null;
    let parentHookCount = 0;
    let managerHookCount = 0;
    let lastManagerTree = null;
    const editorHookStarts = new Map();
    function render() {
        hookIndex = 0;
        pendingEffects = [];
        const slotElement = registeredSlot.render(React);
        const panelElement = slotElement.type(slotElement.props);
        const tree = panelElement.type(panelElement.props);
        lastTree = tree;
        parentHookCount = hookIndex;
        pendingEffects.forEach((run) => run());
        return (
            findAll(
                tree,
                (node) =>
                    node.type.name === 'NativeStackPage' &&
                    node.props.pageId === 'advanced-settings',
            )[0] || tree
        );
    }

    function findAll(tree, predicate, found = []) {
        if (Array.isArray(tree)) {
            for (const child of tree) findAll(child, predicate, found);
            return found;
        }
        if (!tree || typeof tree !== 'object') return found;
        if (predicate(tree)) found.push(tree);
        findAll(tree.props?.children, predicate, found);
        return found;
    }

    function unmount() {
        unmounted = true;
        for (const effect of effects) effect?.cleanup?.();
    }

    function renderManager() {
        const element = findAll(lastTree, (node) => node.type.name === 'UserscriptsManager')[0];
        if (!element) return null;
        hookIndex = parentHookCount;
        pendingEffects = [];
        const tree = element.type(element.props);
        managerHookCount = hookIndex;
        lastManagerTree = tree;
        pendingEffects.forEach((run) => run());
        return tree;
    }

    function renderEditor(pageId) {
        const element = findAll(
            lastManagerTree,
            (node) => node.type.name === 'ScriptEditor' && node.props.page.pageId === pageId,
        )[0];
        if (!element) return null;
        if (!editorHookStarts.has(pageId))
            editorHookStarts.set(pageId, managerHookCount + (editorHookStarts.size + 1) * 32);
        hookIndex = editorHookStarts.get(pageId);
        pendingEffects = [];
        const tree = element.type(element.props);
        pendingEffects.forEach((run) => run());
        return tree;
    }

    return {
        React,
        settings,
        calls,
        titleWrites,
        window,
        render,
        findAll,
        renderManager,
        renderEditor,
        unmount,
        navigationCalls,
        userscripts,
        setImportedUserscript(value) {
            importedUserscript = value;
        },
        holdNextUserscriptsList() {
            let release;
            nextUserscriptsListGate = new Promise((resolve) => {
                release = resolve;
            });
            return release;
        },
        holdNextSoundSave() {
            let release;
            nextSoundSaveGate = new Promise((resolve) => {
                release = resolve;
            });
            return release;
        },
        holdNextDelaySave() {
            let release;
            nextDelaySaveGate = new Promise((resolve) => {
                release = resolve;
            });
            return release;
        },
        holdNextPicker(result = '/tmp/advanced-settings-test.wav') {
            let release;
            nextPickerResult = result;
            nextPickerGate = new Promise((resolve) => {
                release = resolve;
            });
            return release;
        },
        holdNextPreview() {
            let release;
            nextPreviewGate = new Promise((resolve) => {
                release = resolve;
            });
            return release;
        },
        holdNextAudioPlay() {
            let resolve;
            let reject;
            const promise = new Promise((res, rej) => {
                resolve = res;
                reject = rej;
            });
            nextAudioPlayGate = { promise };
            return { resolve, reject };
        },
        rejectNextAudioPlay(error = new Error('Audio playback rejected')) {
            nextAudioPlayError = error;
        },
        rejectNextRpc(method, error = new Error('fixture IPC rejection')) {
            nextRpcErrors.set(method, error);
        },
        setConfirmResult(value) {
            confirmResult = value;
        },
        holdNextConfirm() {
            autoResolveConfirm = false;
        },
        navigateTo(pageId) {
            navigationContext._currentValue.currentPage = pageId;
            navigationContext._currentValue.backable = pageId !== 'advanced-settings';
        },
        get confirmCalls() {
            return confirmCalls;
        },
        get confirmConfig() {
            return confirmConfig;
        },
        get confirmCloseCalls() {
            return confirmCloseCalls;
        },
        get confirmAddCalls() {
            return confirmAddCalls;
        },
        get confirmDeleteCalls() {
            return confirmDeleteCalls;
        },
        get confirmRegisteredCount() {
            return confirmRegistrations.size;
        },
        get confirmListenerCount() {
            return confirmListeners.get(confirmKey(sharedConfirmIdentity))?.length || 0;
        },
        interruptConfirm() {
            if (activeConfirm) confirmManager.closeConfirm(activeConfirm);
        },
        resolveHeldConfirm(accepted) {
            const held = heldConfirm;
            heldConfirm = null;
            if (!held) return false;
            const callback = accepted ? held.params.onOk : held.params.onCancel;
            if (typeof callback === 'function') callback();
            return true;
        },
        get nativeConfirmCalls() {
            return nativeConfirmCalls;
        },
        get stateUpdatesAfterUnmount() {
            return stateUpdatesAfterUnmount;
        },
        get audioPlayCount() {
            return audioPlayCount;
        },
        get audioInstances() {
            return audioInstances;
        },
        get rpcTimeoutSchedules() {
            return rpcTimeoutSchedules;
        },
        get pendingRpcIds() {
            return Object.keys(window.__testPending);
        },
    };
}

test('Advanced Settings React controls persist on debounce, blur, unmount, reset, picker, preview and locale changes', async () => {
    const app = createHarness();
    const messages = require('../plugins/advanced-settings/locale.json').messages;
    app.render();
    await wait(10);
    let tree = app.render();
    assert.equal(
        tree.type.name,
        'NativeStackPage',
        'Advanced Settings uses Zalo’s native StackPage transition/scroll wrapper',
    );
    assert.equal(tree.props.pageId, 'advanced-settings');
    assert.equal(tree.props.noFirstInAnimation, true);
    const nativeHeader = app.findAll(tree, (node) => node.type.name === 'NativeSettingsHeader')[0];
    const nativeSections = app.findAll(tree, (node) => node.type.name === 'NativeSection');
    const nativeSectionContents = app.findAll(
        tree,
        (node) => node.type.name === 'NativeSectionContent',
    );
    assert.ok(
        nativeHeader,
        'Advanced Settings mounts the native Settings Header so its back/title/close bar appears in compact-width Settings',
    );
    assert.equal(
        nativeHeader.props.titleTextKey,
        messages['advanced-settings.soundTitle'].vi,
        'the native Header displays the first Advanced Settings section title',
    );
    assert.equal(
        nativeHeader.props.noSticky,
        true,
        'the normal-width Header uses the same non-sticky contract as the majority of native Settings pages',
    );
    assert.equal(
        Object.hasOwn(nativeHeader.props, 'renderCompactSubtitle'),
        false,
        'the native Header keeps its default compact subtitle for the first section title',
    );
    const pageContent = tree.props.children[0];
    assert.equal(
        pageContent.props.className,
        'setting--bottom',
        'StackPage receives the native setting--bottom page body as its direct child',
    );
    assert.equal(
        pageContent.props.children[0],
        nativeHeader,
        'the native Header is nested first inside setting--bottom, like native Settings pages',
    );
    assert.equal(
        typeof app.window.ZaloAdvancedSettingsNative.Header,
        'function',
        'the native Settings Header remains registered and available to the Settings host',
    );
    assert.equal(
        typeof app.window.ZaloAdvancedSettingsNative.Select,
        'function',
        'backend selectors use Zalo’s native Select component backed by Popover V3 and zmenu',
    );
    assert.equal(
        typeof app.window.ZaloAdvancedSettingsNative.ConfirmManagerV2.openConfirm,
        'function',
        'the Userscripts confirmation uses the real Zalo ConfirmManagerV2 module discovered through the plugin registry',
    );
    assert.equal(
        nativeSections.length,
        6,
        'every Advanced Settings group uses Zalo native Section wrapper',
    );
    assert.equal(
        nativeSectionContents.length,
        6,
        'every group uses the native SectionContent wrapper',
    );
    assert.equal(nativeSections[0].props.titleKey, messages['advanced-settings.soundTitle'].vi);
    assert.equal(
        nativeSections[0].props.descKey,
        messages['advanced-settings.soundDescription'].vi,
    );
    assert.equal(
        nativeSections[1].props.titleKey,
        messages['advanced-settings.mediaBackendsTitle'].vi,
        'camera/audio backend controls are placed immediately after the Call Sound section',
    );
    assert.equal(
        nativeSections[2].props.titleKey,
        messages['advanced-settings.screenshotTitle'].vi,
        'Screenshot Delay follows the backend section rather than separating it from Call Sound',
    );
    assert.equal(
        nativeSections[0].props.isFirstSection,
        true,
        'the first native Section delegates its normal-width title to Header and retains its compact title',
    );
    assert.ok(
        nativeSections
            .slice(1)
            .every(
                (node) =>
                    node.props.isFirstSection === false &&
                    typeof node.props.titleKey === 'string' &&
                    node.props.titleKey.length > 0,
            ),
        'subsequent groups use native Section titles and do not create a second heading implementation',
    );
    assert.ok(
        nativeSectionContents.every(
            (node) => node.type === app.window.ZaloAdvancedSettingsNative.Section.SectionContent,
        ),
        'SectionContent is the actual hidden subcomponent attached to the registered native Section',
    );
    assert.equal(
        pageContent.props.children[1].type,
        app.React.Fragment,
        'the native Sections follow Header inside the same setting--bottom wrapper',
    );
    const nativeRowDescriptions = app.findAll(
        tree,
        (node) =>
            node.type === 'span' && node.props.className === 'setting-section-content__description',
    );
    assert.ok(
        nativeRowDescriptions.length >= 6,
        'row descriptions and footnotes use Zalo’s native span element rather than a div',
    );
    const nativeInputs = app.findAll(tree, (node) => node.type.name === 'NativeInput');
    assert.equal(
        nativeInputs.length,
        4,
        'all four settings fields are rendered through the registered native Zalo Input',
    );
    for (const node of nativeInputs) {
        assert.equal(
            typeof node.props.onChange,
            'function',
            'native Input receives a controlled change callback',
        );
        assert.equal(
            typeof node.props.onBlur,
            'function',
            'native Input receives a blur/flush callback',
        );
        assert.equal(
            typeof node.props.value,
            'string',
            'native Input receives a controlled string value',
        );
        assert.equal(
            node.props.className,
            'zl-input',
            'native Input receives Zalo input typography and control styling',
        );
    }
    const defaultSoundPlaceholder = messages['advanced-settings.defaultZalo'].vi;
    for (const key of ['ringtone', 'ringback']) {
        const node = nativeInputs.find(
            (item) => item.props['aria-label'] === messages['advanced-settings.' + key].vi,
        );
        assert.equal(
            node.props.textKey,
            '',
            'the native translator must not substitute a generic label for the sound placeholder',
        );
        assert.equal(
            typeof node.props.inputRef,
            'function',
            key + ' uses the native Input DOM ref for its translated placeholder',
        );
        const domInput = { value: node.props.value, placeholder: ' ' };
        node.props.inputRef(domInput);
        assert.equal(
            domInput.placeholder,
            defaultSoundPlaceholder,
            key + ' displays the existing defaultZalo locale message as a real DOM placeholder',
        );
        assert.equal(
            node.props.value,
            '',
            key + ' keeps the placeholder out of the controlled value',
        );
    }
    const zaloInputWrappers = app.findAll(
        tree,
        (node) =>
            node.type === 'div' && node.props.className === 'zl-group-input zl-group-input__lg',
    );
    assert.equal(
        zaloInputWrappers.length,
        4,
        'the four text/number fields use the native large input group wrapper; Select renders its own native preview and zmenu',
    );
    assert.ok(
        zaloInputWrappers
            .slice(0, 4)
            .every((node) => node.props.children[0].type.name === 'NativeInput'),
        'text and number wrappers must contain the registered React Input rather than a hand-built HTML input',
    );
    const delayWrappers = app.findAll(
        tree,
        (node) =>
            node.type === 'div' &&
            node.props?.style?.width === 120 &&
            node.props?.style?.flex === '0 0 120px',
    );
    assert.equal(
        delayWrappers.length,
        2,
        'both Screenshot Delay fields use the same compact width around the native Input',
    );
    assert.deepEqual(
        delayWrappers.map((node) => node.props.style.width),
        [120, 120],
    );
    assert.deepEqual(
        delayWrappers.map((node) => node.props.style.flex),
        ['0 0 120px', '0 0 120px'],
    );
    for (const wrapper of delayWrappers) {
        const zaloGroup = wrapper.props.children[0];
        assert.equal(zaloGroup.props.className, 'zl-group-input zl-group-input__lg');
        assert.equal(
            zaloGroup.props.children[0].type.name,
            'NativeInput',
            'delay wrapper must not replace Zalo Input',
        );
        assert.equal(
            zaloGroup.props.children[0].props.className,
            'zl-input',
            'the native Zalo stylesheet owns Input width and box sizing',
        );
    }
    const userscriptsRow = app.findAll(
        tree,
        (node) =>
            node.props?.className ===
            'flx flx-al-c flx-sp-btw setting-section-content__item single',
    )[0];
    assert.ok(
        userscriptsRow,
        'Userscripts launcher uses the native clickable Settings row pattern',
    );
    assert.equal(userscriptsRow.props.role, 'button');
    assert.equal(userscriptsRow.props.tabIndex, 0);
    assert.equal(
        userscriptsRow.props['aria-label'],
        messages['advanced-settings.userscriptsTitle'].vi,
        'the launcher accessible name matches its visible action label',
    );
    assert.deepEqual(userscriptsRow.props.children[0].props.children, [
        messages['advanced-settings.userscriptsTitle'].vi,
    ]);
    assert.equal(
        userscriptsRow.props.children[1].props.children[1].props.className,
        'fa fa-Chevron_Right_24_Line f24 undefined',
    );
    assert.equal(typeof userscriptsRow.props.onClick, 'function');
    assert.equal(typeof userscriptsRow.props.onKeyDown, 'function');
    const inputFor = (key) =>
        app.findAll(
            tree,
            (node) =>
                node.type.name === 'NativeInput' &&
                (node.props['aria-label'] === key ||
                    node.props['aria-label'] === messages['advanced-settings.' + key]?.vi),
        )[0];

    const releasePendingSound = app.holdNextSoundSave();
    inputFor('ringtone').props.onChange({
        target: { value: '/tmp/advanced-settings-focus-retention.wav' },
    });
    await wait(420);
    tree = app.render();
    assert.equal(
        inputFor('ringtone').props.disabled,
        false,
        'a pending debounced autosave must not disable and blur the focused native audio Input',
    );
    releasePendingSound();
    await wait(10);

    for (const key of ['Enter', ' ']) {
        let prevented = false;
        let clicked = false;
        userscriptsRow.props.onKeyDown({
            key,
            preventDefault() {
                prevented = true;
            },
            currentTarget: {
                click() {
                    clicked = true;
                },
            },
        });
        assert.equal(
            prevented,
            true,
            'native launcher keyboard activation prevents page scrolling',
        );
        assert.equal(clicked, true, 'native launcher forwards Enter and Space to its click action');
    }
    userscriptsRow.props.onClick();
    assert.deepEqual(
        app.navigationCalls[0],
        { method: 'goTo', pageId: 'advanced-settings-userscripts-manager' },
        'the launcher pushes the Userscripts page onto Zalo StackNavigation',
    );
    const userscriptsTree = app.renderManager();
    const userscriptsPage = app.findAll(
        userscriptsTree,
        (node) =>
            node.type.name === 'NativeStackPage' &&
            node.props.pageId === 'advanced-settings-userscripts-manager',
    )[0];
    assert.equal(
        userscriptsPage.props.noFirstInAnimation,
        false,
        'the Userscripts subpage keeps Zalo native forward/back transition animation',
    );
    const userscriptsHeader = app.findAll(
        userscriptsPage,
        (node) => node.type.name === 'NativeSettingsHeader',
    )[0];
    assert.equal(
        userscriptsHeader.props.titleTextKey,
        require('../plugins/userscripts/locale.json').messages['userscripts.managerNavTitle'].vi,
    );
    assert.equal(
        typeof userscriptsHeader.props.onBack,
        'function',
        'the native Header receives the StackNavigation back action',
    );
    assert.equal(
        app.findAll(userscriptsPage, (node) => node.type.name === 'NativeSection').length,
        1,
        'the Userscripts list uses its own native Section; editor sections live on separate pages',
    );
    userscriptsHeader.props.onBack();
    assert.deepEqual(
        app.navigationCalls[1],
        { method: 'back' },
        'the native Header returns through StackNavigation.back()',
    );
    const ringtoneRow = app.findAll(
        tree,
        (node) =>
            node.props?.className === 'setting-section-content__item no-click flx flx-col first',
    )[0];
    assert.equal(
        ringtoneRow.props.style.paddingBottom,
        12,
        'the ringtone controls have the same native 12px bottom breathing room as the last grouped row',
    );

    inputFor('zcapDelayWithZalo').props.onChange({ target: { value: '321' } });
    await wait(450);
    assert.equal(app.settings.zcapDelayWithZalo, 321, 'debounced onChange persists the new delay');

    tree = app.render();
    inputFor('ringtone').props.onChange({
        target: { value: '/tmp/advanced-settings-ringtone.wav' },
    });
    await wait(450);
    assert.equal(
        app.settings.ringtone,
        '/tmp/advanced-settings-ringtone.wav',
        'sound path debounce persists with its sound kind',
    );

    tree = app.render();
    inputFor('zcapDelayWithZalo').props.onChange({ target: { value: '654' } });
    inputFor('zcapDelayWithZalo').props.onBlur({ target: { value: '999' } });
    await wait(10);
    assert.equal(
        app.settings.zcapDelayWithZalo,
        654,
        'blur flushes a pending debounce immediately',
    );

    tree = app.render();
    inputFor('ringtone').props.onChange({
        target: { value: '/tmp/advanced-settings-unmount.wav' },
    });
    inputFor('zcapDelayWithZalo').props.onChange({ target: { value: '777' } });
    app.unmount();
    await wait(10);
    assert.equal(app.settings.zcapDelayWithZalo, 777, 'unmount flushes pending changes');
    assert.equal(
        app.settings.ringtone,
        '/tmp/advanced-settings-unmount.wav',
        'unmount flushes pending sound paths with their kind',
    );
    assert.equal(
        app.stateUpdatesAfterUnmount,
        0,
        'save completions must not update React state after unmount',
    );

    // Remount from persisted values and exercise the native reset button.
    const remounted = createHarness();
    remounted.settings.zcapDelayWithZalo = 777;
    remounted.render();
    await wait(10);
    let resetTree = remounted.render();
    const resetButtons = remounted.findAll(
        resetTree,
        (node) => node.type.name === 'NativeButton' && node.props.text === messagesForTest().reset,
    );
    assert.ok(resetButtons.length >= 3, 'sound and delay reset buttons are native Button elements');
    await resetButtons[0].props.onClick();
    await wait(10);
    assert.equal(
        remounted.settings.ringtone,
        '',
        'sound reset persists the empty default sentinel',
    );
    await resetButtons[2].props.onClick();
    await wait(10);
    assert.equal(
        remounted.settings.zcapDelayWithZalo,
        0,
        'reset sends the default sentinel to persistence',
    );

    const beforePendingReset = remounted.calls.length;
    const pendingResetInput = remounted.findAll(
        resetTree,
        (node) =>
            node.type.name === 'NativeInput' &&
            node.props['aria-label'] === messagesForTest().ringtone,
    )[0];
    pendingResetInput.props.onChange({
        target: { value: '/tmp/advanced-settings-reset-race.wav' },
    });
    await resetButtons[0].props.onClick();
    await wait(450);
    const resetRaceCalls = remounted.calls
        .slice(beforePendingReset)
        .filter((call) => call.method === 'saveSound' && call.args[0] === 'ringtone');
    assert.deepEqual(
        resetRaceCalls.map((call) => call.args[1]),
        [''],
        'reset cancels the pending debounce so an older value cannot be written after reset',
    );
    assert.equal(
        remounted.calls.some(
            (call) =>
                call.method === 'saveSound' &&
                String(call.args[1]).includes(messages['advanced-settings.defaultZalo'].vi),
        ),
        false,
        'the translated placeholder is never sent to persistence',
    );

    resetTree = remounted.render();
    const ringtoneInput = remounted.findAll(
        resetTree,
        (node) =>
            node.type.name === 'NativeInput' &&
            node.props['aria-label'] === messagesForTest().ringtone,
    )[0];
    const browse = remounted.findAll(
        resetTree,
        (node) => node.type.name === 'NativeButton' && node.props.text === messagesForTest().browse,
    )[0];
    ringtoneInput.props.onChange({ target: { value: '/tmp/advanced-settings-pending.wav' } });
    // Reproduce a click before React commits a new render: both callbacks come
    // from the same render closure, while the debounce already holds a newer value.
    ringtoneInput.props.onChange({ target: { value: '/tmp/advanced-settings-newest.wav' } });
    const releasePendingSave = remounted.holdNextSoundSave();
    const browsePromise = browse.props.onClick();
    await wait(10);
    assert.equal(
        remounted.calls.some((call) => call.method === 'pickSound'),
        false,
        'Browse must wait for the in-flight pending autosave before opening the native picker',
    );
    releasePendingSave();
    await browsePromise;
    await wait(10);
    assert.equal(
        remounted.settings.ringtone,
        '/tmp/advanced-settings-test.wav',
        'picker result is persisted through saveSound',
    );
    const pendingSaveIndex = remounted.calls.findIndex(
        (call) =>
            call.method === 'saveSound' &&
            call.args[0] === 'ringtone' &&
            call.args[1] === '/tmp/advanced-settings-newest.wav',
    );
    const pickerIndex = remounted.calls.findIndex(
        (call) => call.method === 'pickSound' && call.args[0] === 'ringtone',
    );
    const selectedSaveIndex = remounted.calls.findIndex(
        (call) =>
            call.method === 'saveSound' &&
            call.args[0] === 'ringtone' &&
            call.args[1] === '/tmp/advanced-settings-test.wav',
    );
    assert.ok(
        pendingSaveIndex >= 0,
        'Browse flushes the latest pending sound edit even when its handler comes from a stale render',
    );
    assert.ok(
        pickerIndex > pendingSaveIndex,
        'the pending autosave must complete before the native file picker request',
    );
    assert.ok(
        selectedSaveIndex > pickerIndex,
        'the selected file is saved after the native picker returns',
    );
    assert.equal(
        remounted.calls.some(
            (call) =>
                call.method === 'saveSound' &&
                call.args[0] === 'ringtone' &&
                call.args[1] === '/tmp/advanced-settings-pending.wav',
        ),
        false,
        'an older keystroke must not be saved over the latest pending value',
    );
    assert.ok(
        remounted.calls.some(
            (call) =>
                call.method === 'saveSound' &&
                call.args[0] === 'ringtone' &&
                call.args[1] === '/tmp/advanced-settings-test.wav',
        ),
        'the selected file is saved after the pending edit is flushed',
    );
    const preview = remounted.findAll(
        resetTree,
        (node) =>
            node.type.name === 'NativeButton' && node.props.text === messagesForTest().preview,
    )[0];
    await preview.props.onClick();
    await wait(10);
    assert.equal(remounted.audioPlayCount, 1, 'preview action plays the selected audio URL');

    const toggles = remounted.findAll(resetTree, (node) => node.type.name === 'NativeToggle');
    await toggles[1].props.onChange(false);
    assert.equal(
        remounted.settings.devModeEnabled,
        false,
        'Developer Mode toggle persists its disabled state',
    );
    await toggles[1].props.onChange(true);
    assert.equal(remounted.settings.devModeEnabled, true, 'Developer Mode can be restored');

    remounted.window.__zaloAdvancedSetLocale('en');
    const englishTree = remounted.render();
    for (const key of ['ringtone', 'ringback']) {
        const node = remounted.findAll(
            englishTree,
            (item) =>
                item.type.name === 'NativeInput' &&
                item.props['aria-label'] === messages['advanced-settings.' + key].en,
        )[0];
        const domInput = { value: node.props.value, placeholder: ' ' };
        node.props.inputRef(domInput);
        assert.equal(
            domInput.placeholder,
            messages['advanced-settings.defaultZalo'].en,
            key + ' placeholder follows the active English locale after rerender',
        );
        assert.equal(
            node.props.value,
            key === 'ringtone' ? '/tmp/advanced-settings-test.wav' : '',
            key + ' retains its actual controlled value after locale change',
        );
        assert.equal(
            domInput.value !== '',
            node.props.value !== '',
            key +
                ' visibility is governed by the real input value, not by storing placeholder text',
        );
    }
    const englishSections = remounted.findAll(
        englishTree,
        (node) => node.type.name === 'NativeSection',
    );
    assert.equal(
        englishSections[0].props.titleKey,
        messages['advanced-settings.soundTitle'].en,
        'the native Section title follows the English locale',
    );
    assert.equal(
        englishSections[0].props.descKey,
        messages['advanced-settings.soundDescription'].en,
        'the native Section description follows the English locale',
    );
    assert.deepEqual(
        remounted.findAll(
            englishTree,
            (node) =>
                node.props?.className ===
                'flx flx-al-c flx-sp-btw setting-section-content__item single',
        )[0].props.children[0].props.children,
        [messages['advanced-settings.userscriptsTitle'].en],
        'Userscripts row label follows English locale',
    );
    remounted.window.__zaloAdvancedSetLocale('vi');
    const vietnameseTree = remounted.render();
    const vietnameseSections = remounted.findAll(
        vietnameseTree,
        (node) => node.type.name === 'NativeSection',
    );
    assert.equal(
        vietnameseSections[0].props.titleKey,
        messages['advanced-settings.soundTitle'].vi,
        'the native Section title can be restored to Vietnamese',
    );
    for (const key of ['ringtone', 'ringback']) {
        const node = remounted.findAll(
            vietnameseTree,
            (item) =>
                item.type.name === 'NativeInput' &&
                item.props['aria-label'] === messages['advanced-settings.' + key].vi,
        )[0];
        const domInput = { value: node.props.value, placeholder: ' ' };
        node.props.inputRef(domInput);
        assert.equal(
            domInput.placeholder,
            messages['advanced-settings.defaultZalo'].vi,
            key + ' placeholder returns to Vietnamese after locale change',
        );
    }
    const deleteRingtone = remounted.findAll(
        vietnameseTree,
        (item) =>
            item.type.name === 'NativeInput' &&
            item.props['aria-label'] === messages['advanced-settings.ringtone'].vi,
    )[0];
    deleteRingtone.props.onChange({ target: { value: '' } });
    await wait(450);
    const afterDeleteTree = remounted.render();
    const deletedRingtone = remounted.findAll(
        afterDeleteTree,
        (item) =>
            item.type.name === 'NativeInput' &&
            item.props['aria-label'] === messages['advanced-settings.ringtone'].vi,
    )[0];
    const deletedDomInput = { value: deletedRingtone.props.value, placeholder: ' ' };
    deletedRingtone.props.inputRef(deletedDomInput);
    assert.equal(
        remounted.settings.ringtone,
        '',
        'deleting the ringtone path persists the empty sentinel',
    );
    assert.equal(
        deletedDomInput.placeholder,
        messages['advanced-settings.defaultZalo'].vi,
        'the native placeholder reappears after delete and autosave',
    );
    remounted.unmount();
});

test('Userscripts Manager opens each script in its own native StackPage and uses Zalo textarea/button conventions', async () => {
    const app = createHarness();
    const messages = require('../plugins/userscripts/locale.json').messages;
    app.render();
    await wait(10);
    const mainPage = app.render();
    const launcher = app.findAll(
        mainPage,
        (node) =>
            node.props?.['aria-label'] ===
            require('../plugins/advanced-settings/locale.json').messages[
                'advanced-settings.userscriptsTitle'
            ].vi,
    )[0];
    launcher.props.onClick();
    let tree = app.renderManager();
    await wait(10);
    tree = app.renderManager();
    const page = (pageId) =>
        app.findAll(
            tree,
            (node) => node.type.name === 'NativeStackPage' && node.props.pageId === pageId,
        )[0];
    const managerPageId = 'advanced-settings-userscripts-manager';
    assert.ok(page(managerPageId), 'the Userscripts list is a native StackPage');
    assert.equal(
        page(managerPageId).props.noFirstInAnimation,
        false,
        'the Userscripts manager keeps Zalo native forward/back transition animation',
    );
    const managerHeader = app.findAll(
        page(managerPageId),
        (node) => node.type.name === 'NativeSettingsHeader',
    )[0];
    assert.equal(managerHeader.props.titleTextKey, messages['userscripts.managerNavTitle'].vi);
    assert.equal(typeof managerHeader.props.onBack, 'function');
    assert.equal(
        app.findAll(page(managerPageId), (node) => node.type.name === 'NativeSection').length,
        1,
        'the list page contains only its own native Section, not an inline editor section',
    );
    const managerSection = app.findAll(
        page(managerPageId),
        (node) => node.type.name === 'NativeSection',
    )[0];
    assert.equal(
        managerSection.props.descKey,
        messages['userscripts.injectScripts'].vi,
        'the manager keeps the native Section description as its first description line',
    );
    const managerWarning = app.findAll(
        page(managerPageId),
        (node) => node.props?.className === 'setting-section-desc',
    )[0];
    assert.ok(
        managerWarning,
        'the trust warning uses the same native setting-section-desc wrapper as the Section description',
    );
    assert.equal(
        managerWarning.props.children[0].props['data-translate-inner'],
        messages['userscripts.managerWarning'].vi,
        'the trust warning is translated inside the native description wrapper',
    );
    const managerSectionContent = app.findAll(
        page(managerPageId),
        (node) => node.type === app.window.ZaloAdvancedSettingsNative.Section.SectionContent,
    )[0];
    assert.ok(
        managerSectionContent,
        'the warning is followed by the native SectionContent wrapper',
    );
    const managerPageNodes = app.findAll(page(managerPageId), () => true);
    assert.ok(
        managerPageNodes.indexOf(managerWarning) < managerPageNodes.indexOf(managerSectionContent),
        'the trust warning is rendered immediately before SectionContent, directly under the native Section description',
    );
    assert.equal(
        app.findAll(
            page(managerPageId),
            (node) =>
                node.props?.role === 'note' &&
                node.props?.className === 'setting-section-content__description',
        ).length,
        0,
        'the warning no longer uses a content-row description span',
    );
    assert.equal(messages['userscripts.injectScripts'].en, 'Inject scripts into Zalo');
    assert.equal(
        messages['userscripts.managerWarning'].en,
        'Userscripts have full access to Zalo content. Only run code you trust.',
    );
    assert.equal(app.window.__zaloAdvancedSetLocale('en'), true);
    app.render();
    tree = app.renderManager();
    const englishManagerPage = () =>
        app.findAll(
            tree,
            (node) => node.type.name === 'NativeStackPage' && node.props.pageId === managerPageId,
        )[0];
    const englishSection = app.findAll(
        englishManagerPage(),
        (node) => node.type.name === 'NativeSection',
    )[0];
    const englishWarning = app.findAll(
        englishManagerPage(),
        (node) => node.props?.className === 'setting-section-desc',
    )[0];
    assert.equal(
        englishSection.props.descKey,
        'Inject scripts into Zalo',
        'the native Section description follows the active English locale',
    );
    assert.equal(
        englishWarning.props.children[0].props['data-translate-inner'],
        'Userscripts have full access to Zalo content. Only run code you trust.',
        'the native warning follows the active English locale without changing its wrapper or position',
    );
    assert.equal(app.window.__zaloAdvancedSetLocale('vi'), true);
    app.render();
    tree = app.renderManager();
    assert.equal(
        app.findAll(
            page(managerPageId),
            (node) => node.type.name === 'NativeInput' && node.props.tagName === 'textarea',
        ).length,
        0,
        'the code editor is not rendered inside the list page',
    );
    const button = (label) =>
        app.findAll(
            page(managerPageId),
            (node) => node.type.name === 'NativeButton' && node.props.text === label,
        )[0];
    const input = (textKey) =>
        app.findAll(
            page(managerPageId),
            (node) => node.type.name === 'NativeInput' && node.props.textKey === textKey,
        )[0];
    const searchInput = input(messages['userscripts.search'].vi);
    assert.ok(searchInput, 'search uses the native Zalo Input textKey contract');
    assert.equal(searchInput.props.placeholder, undefined);

    button(messages['userscripts.create'].vi).props.onClick();
    tree = app.renderManager();
    const draftPageId = app.findAll(
        tree,
        (node) => node.type.name === 'ScriptEditor' && node.props.page.pageId.includes('-new-'),
    )[0].props.page.pageId;
    assert.deepEqual(
        app.navigationCalls.at(-1),
        { method: 'goTo', pageId: draftPageId },
        'creating a script pushes its own native editor page after the StackPage is mounted',
    );
    let editorTree = app.renderEditor(draftPageId);
    const editorPage = () =>
        app.findAll(
            editorTree,
            (node) => node.type.name === 'NativeStackPage' && node.props.pageId === draftPageId,
        )[0];
    const editorButton = (label) =>
        app.findAll(
            editorPage(),
            (node) => node.type.name === 'NativeButton' && node.props.text === label,
        )[0];
    const editorInput = (textKey) =>
        app.findAll(
            editorPage(),
            (node) => node.type.name === 'NativeInput' && node.props.textKey === textKey,
        )[0];
    const userscriptCode =
        '// ==UserScript==\n// @name Fixture script\n// @version 1.0\n// @match https://chat.zalo.me/*\n// ==/UserScript==\nconsole.log("fixture");';
    assert.equal(
        editorPage().props.unmountOnExit,
        false,
        'editor StackPages remain mounted so unsaved drafts survive navigation',
    );
    assert.equal(
        editorPage().props.noFirstInAnimation,
        false,
        'opening an editor uses the same native first-entry transition as opening the Userscripts manager',
    );
    assert.equal(app.findAll(editorPage(), (node) => node.type.name === 'NativeSection').length, 1);
    const editorHeader = app.findAll(
        editorPage(),
        (node) => node.type.name === 'NativeSettingsHeader',
    )[0];
    assert.equal(
        editorHeader.props.titleTextKey,
        messages['userscripts.defaultScriptName'].vi,
        'a new editor retains the existing default userscript name',
    );
    assert.equal(
        typeof editorHeader.props.onBack,
        'function',
        'the editor Header navigates back through StackNavigation',
    );
    const nameInput = editorInput(messages['userscripts.managerScriptNamePlaceholder'].vi);
    assert.equal(
        nameInput.props.value,
        messages['userscripts.defaultScriptName'].vi,
        'a new script retains the existing default name in the Input',
    );
    assert.match(
        app.findAll(
            editorPage(),
            (node) => node.type.name === 'NativeInput' && node.props.tagName === 'textarea',
        )[0].props.value,
        new RegExp('^// @name\\s+' + messages['userscripts.defaultScriptName'].vi + '$', 'm'),
        'the starter metadata retains the existing default @name',
    );
    assert.equal(nameInput.props.placeholder, undefined);
    assert.equal(
        nameInput.props.inputRef,
        undefined,
        'the editor does not force focus during the native StackNavigation transition',
    );
    nameInput.props.onChange({ target: { value: 'Fixture script' } });
    editorTree = app.renderEditor(draftPageId);
    assert.match(
        app.findAll(
            editorPage(),
            (node) => node.type.name === 'NativeInput' && node.props.tagName === 'textarea',
        )[0].props.value,
        /^\/\/ ==UserScript==\n\/\/ @name\s+Fixture script$/m,
        'editing the name input updates the @name metadata in the source',
    );
    const editor = app.findAll(
        editorPage(),
        (node) => node.type.name === 'NativeInput' && node.props.tagName === 'textarea',
    )[0];
    assert.ok(
        editor,
        'the editor uses Zalo’s native React Input component with its supported textarea tagName',
    );
    assert.equal(editor.props['data-id'], 'userscripts-source-editor');
    assert.equal(
        editor.props.textKey,
        '',
        'the source textarea explicitly disables native placeholder translation instead of rendering an undefined label',
    );
    assert.equal(editor.props.rows, 17);
    assert.equal(
        editor.props.style.resize,
        'none',
        'users cannot drag the source editor to resize it',
    );
    assert.match(editor.props.className, /zl-input__textarea w-100 mt-8 mb-12/);
    const lineNumbers = app.findAll(
        editorPage(),
        (node) => node.props['data-id'] === 'userscripts-line-numbers',
    )[0];
    assert.ok(lineNumbers, 'the editor renders a dedicated native-styled line-number gutter');
    assert.equal(
        lineNumbers.props.className,
        'zl-input zl-input__textarea mt-8 mb-12',
        'the gutter uses the exact same Zalo textarea typography and vertical spacing classes as the source editor',
    );
    assert.equal(
        lineNumbers.props.style.fontSize,
        undefined,
        'the gutter does not override Zalo typography with a separate description font',
    );
    assert.equal(
        JSON.stringify(
            lineNumbers.props.children[0].props.children[0].map((line) => line.props.children[0]),
        ),
        JSON.stringify(
            Array.from({ length: editor.props.value.split(/\r\n|\r|\n/).length }, (_line, index) =>
                String(index + 1),
            ),
        ),
        'the gutter numbers actual source lines while reserving measured height for visual soft wraps',
    );
    assert.match(
        fs.readFileSync(path.join(ROOT, 'plugins/advanced-settings/inject-menu.ts'), 'utf8'),
        /measureEditorLines[\s\S]*?getComputedStyle\(element\)[\s\S]*?element\.clientWidth[\s\S]*?whiteSpace: computed\.whiteSpace \|\| 'pre-wrap'[\s\S]*?overflowWrap: computed\.overflowWrap \|\| 'break-word'[\s\S]*?getBoundingClientRect\(\)\.height[\s\S]*?new view\.ResizeObserver/,
        'wrapped line heights are measured using the live Zalo textarea typography and width, and recalculated on resize',
    );
    const editorSource = fs.readFileSync(
        path.join(ROOT, 'plugins/advanced-settings/inject-menu.ts'),
        'utf8',
    );
    assert.match(
        editorSource,
        /const attachCodeInputRef = React\.useRef\(null\);\s*if \(!attachCodeInputRef\.current\) attachCodeInputRef\.current = attachCodeInput/,
        'the textarea ref callback stays stable across editor rerenders instead of disconnecting and remeasuring on every Create render',
    );
    assert.match(
        editorSource,
        /const lineNodes = lines\.map\([\s\S]*?mirror\.appendChild\(node\)[\s\S]*?const rows = lineNodes\.map\(/,
        'all wrapped-line measurement nodes are written before layout is read, avoiding one forced reflow per source line',
    );
    assert.match(
        editorSource,
        /rows: Math\.max\(\s*17,\s*code\.split\(\/\\r\\n\|\\r\|\\n\/\)\.length,\s*editorLineRows\.reduce\(\s*\(total, count\) => total \+ count,\s*0,?\s*\),?\s*\)/,
        'textarea expansion counts measured soft-wrap rows as well as actual source lines',
    );
    assert.equal(
        typeof editor.props.inputRef,
        'function',
        'the native textarea ref tracks its actual Zalo typography and scroll position',
    );
    const editorKeyBoundary = app.findAll(
        editorPage(),
        (node) =>
            node.props?.role === 'group' &&
            node.props?.['aria-label'] === messages['userscripts.managerEditorAria'].vi,
    )[0];
    for (const key of ['PageUp', 'PageDown']) {
        let stopped = false;
        let prevented = false;
        editorKeyBoundary.props.onKeyDown({
            key,
            stopPropagation() {
                stopped = true;
            },
            preventDefault() {
                prevented = true;
            },
        });
        assert.equal(
            stopped,
            true,
            key +
                ' is kept inside the focused editor instead of reaching Zalo StackPage/Scrollbar handlers',
        );
        assert.equal(
            prevented,
            false,
            key + ' retains native textarea caret and scrolling behavior',
        );
    }
    const expandedSource = Array.from(
        { length: 22 },
        (_, index) => 'source line ' + (index + 1),
    ).join('\n');
    editor.props.onChange({ target: { value: expandedSource } });
    editorTree = app.renderEditor(draftPageId);
    const expandedEditor = app.findAll(
        editorPage(),
        (node) => node.type.name === 'NativeInput' && node.props.tagName === 'textarea',
    )[0];
    assert.equal(
        expandedEditor.props.rows,
        22,
        'the source editor grows automatically when the source exceeds its initial 17 lines',
    );
    const expandedLineNumbers = app.findAll(
        editorPage(),
        (node) => node.props['data-id'] === 'userscripts-line-numbers',
    )[0];
    assert.equal(
        expandedLineNumbers.props.children[0].props.children[0].length,
        22,
        'the gutter adds one number for each actual source line, not each wrapped display row',
    );
    editor.props.onChange({ target: { value: userscriptCode } });
    await wait(5);
    editorTree = app.renderEditor(draftPageId);
    assert.equal(
        editorButton(messages['userscripts.saveCode'].vi).props.type,
        'primary',
        'Save uses Zalo’s native blue primary Button theme',
    );
    assert.equal(
        editorButton(messages['userscripts.saveCode'].vi).props.loading,
        false,
        'Save keeps a stable button width instead of replacing its label with a spinner',
    );
    editorButton(messages['userscripts.saveCode'].vi).props.onClick();
    await wait(20);
    tree = app.renderManager();
    editorTree = app.renderEditor(draftPageId);
    assert.deepEqual(
        app.navigationCalls.at(-1),
        { method: 'back' },
        'a successful Save returns from the editor to the Userscripts manager through native StackNavigation',
    );
    assert.equal(
        app.findAll(
            editorPage(),
            (node) => node.props?.role === 'status' || node.props?.['aria-live'] === 'polite',
        ).length,
        0,
        'a successful Save does not render an inline Saved status message',
    );
    assert.equal(app.userscripts.length, 1);
    assert.equal(app.userscripts[0].name, 'Fixture script');
    assert.equal(
        app.userscripts[0].code,
        userscriptCode,
        'the full metadata block and source survive the native editor',
    );
    assert.equal(
        app.findAll(editorPage(), (node) => node.type.name === 'NativeSettingsHeader')[0].props
            .titleTextKey,
        'Fixture script',
        'saving updates the native navigation title to the saved userscript name',
    );
    app.findAll(
        editorPage(),
        (node) =>
            node.type.name === 'NativeInput' &&
            node.props.textKey === messages['userscripts.managerScriptNamePlaceholder'].vi,
    )[0].props.onChange({ target: { value: 'Renamed script' } });
    editorTree = app.renderEditor(draftPageId);
    assert.equal(
        app.findAll(editorPage(), (node) => node.type.name === 'NativeSettingsHeader')[0].props
            .titleTextKey,
        'Renamed script',
        'the native subpage title tracks the current script name while it is edited',
    );
    assert.match(
        app.findAll(
            editorPage(),
            (node) => node.type.name === 'NativeInput' && node.props.tagName === 'textarea',
        )[0].props.value,
        /^\/\/ @name\s+Renamed script$/m,
        'renaming a script also updates its @name metadata',
    );
    const metadataRenamedCode = app
        .findAll(
            editorPage(),
            (node) => node.type.name === 'NativeInput' && node.props.tagName === 'textarea',
        )[0]
        .props.value.replace(/^\/\/ @name\s+.*$/m, '// @name Metadata renamed');
    app.findAll(
        editorPage(),
        (node) => node.type.name === 'NativeInput' && node.props.tagName === 'textarea',
    )[0].props.onChange({ target: { value: metadataRenamedCode } });
    editorTree = app.renderEditor(draftPageId);
    assert.equal(
        app.findAll(
            editorPage(),
            (node) => node.type.name === 'NativeInput' && node.props.value === 'Metadata renamed',
        ).length,
        1,
        'editing @name in the source updates the name Input',
    );
    app.findAll(
        editorPage(),
        (node) =>
            node.type.name === 'NativeInput' &&
            node.props.textKey === messages['userscripts.managerScriptNamePlaceholder'].vi,
    )[0].props.onChange({ target: { value: 'Renamed script' } });
    editorTree = app.renderEditor(draftPageId);
    editorButton(messages['userscripts.saveCode'].vi).props.onClick();
    await wait(20);
    tree = app.renderManager();
    editorTree = app.renderEditor(draftPageId);
    assert.equal(
        app.userscripts[0].name,
        'Renamed script',
        'renaming persists through the Userscripts plugin',
    );
    const editedCode =
        app.findAll(
            editorPage(),
            (node) => node.type.name === 'NativeInput' && node.props.tagName === 'textarea',
        )[0].props.value + '\nconsole.log("unsaved edit");';
    app.findAll(
        editorPage(),
        (node) => node.type.name === 'NativeInput' && node.props.tagName === 'textarea',
    )[0].props.onChange({ target: { value: editedCode } });
    editorTree = app.renderEditor(draftPageId);
    assert.equal(
        app.findAll(
            editorPage(),
            (node) => node.type.name === 'NativeInput' && node.props.value === 'Renamed script',
        ).length,
        1,
        'editing source while retaining @name keeps the name input synchronized',
    );
    app.findAll(editorPage(), (node) => node.type.name === 'NativeToggle')[0].props.onChange(false);
    await wait(15);
    tree = app.renderManager();
    editorTree = app.renderEditor(draftPageId);
    assert.equal(
        app.findAll(
            editorPage(),
            (node) => node.type.name === 'NativeInput' && node.props.tagName === 'textarea',
        )[0].props.value,
        editedCode,
        'toggling persistence does not overwrite unsaved source edits with the previous stored script',
    );
    editorButton(messages['userscripts.saveCode'].vi).props.onClick();
    await wait(20);
    tree = app.renderManager();
    editorTree = app.renderEditor(draftPageId);
    assert.equal(
        app.userscripts[0].code,
        editedCode,
        'the preserved unsaved source can still be saved after a toggle',
    );

    const listInput = () =>
        app.findAll(
            page(managerPageId),
            (node) =>
                node.type.name === 'NativeInput' &&
                node.props.textKey === messages['userscripts.search'].vi,
        )[0];
    listInput().props.onChange({ target: { value: '   ' } });
    tree = app.renderManager();
    assert.equal(
        app.findAll(
            page(managerPageId),
            (node) =>
                node.props?.role === 'button' && node.props['aria-label'] === 'Renamed script',
        ).length,
        1,
        'search trims whitespace like the original manager',
    );
    listInput().props.onChange({ target: { value: 'no-such-script' } });
    tree = app.renderManager();
    assert.ok(
        app.findAll(page(managerPageId), (node) =>
            node.props?.children?.includes(messages['userscripts.managerNoSearchResults'].vi),
        ).length,
        'a non-matching search has an explicit empty-result state',
    );
    listInput().props.onChange({ target: { value: '' } });
    tree = app.renderManager();
    const scriptRow = app.findAll(
        page(managerPageId),
        (node) => node.props?.role === 'button' && node.props['aria-label'] === 'Renamed script',
    )[0];
    scriptRow.props.onClick();
    assert.deepEqual(
        app.navigationCalls.at(-1),
        { method: 'goTo', pageId: draftPageId },
        'each saved userscript row opens its own native editor page',
    );
    editorTree = app.renderEditor(draftPageId);
    assert.equal(
        editorPage().props.noFirstInAnimation,
        false,
        'reopening an existing editor retains the native StackNavigation transition contract',
    );
    const editorHeaderOnReopen = app.findAll(
        editorPage(),
        (node) => node.type.name === 'NativeSettingsHeader',
    )[0];
    assert.equal(
        editorHeaderOnReopen.props.titleTextKey,
        'Renamed script',
        'reopening the editor restores the persisted userscript name',
    );
    editorHeaderOnReopen.props.onBack();
    assert.deepEqual(
        app.navigationCalls.at(-1),
        { method: 'back' },
        'the editor returns through the native StackNavigation back action',
    );
    scriptRow.props.onClick();
    assert.deepEqual(
        app.navigationCalls.at(-1),
        { method: 'goTo', pageId: draftPageId },
        'opening the same script again reuses its native editor page',
    );
    editorTree = app.renderEditor(draftPageId);
    const toggle = app.findAll(editorPage(), (node) => node.type.name === 'NativeToggle')[0];
    toggle.props.onChange(false);
    await wait(15);
    tree = app.renderManager();
    editorTree = app.renderEditor(draftPageId);
    assert.equal(
        app.userscripts[0].enabled,
        false,
        'the native Toggle persists the selected script enabled state',
    );
    assert.equal(
        app.findAll(
            editorPage(),
            (node) => node.props?.role === 'status' || node.props?.['aria-live'] === 'polite',
        ).length,
        0,
        'toggling a userscript does not show an enabled/disabled success notification',
    );

    const importedCode =
        '// ==UserScript==\n// @name Imported fixture\n// @match https://chat.zalo.me/*\n// ==/UserScript==\nconsole.log("imported");';
    app.setImportedUserscript({ code: importedCode, suggestedName: 'Imported fixture' });
    button(messages['userscripts.import'].vi).props.onClick();
    await wait(15);
    tree = app.renderManager();
    const importPageId = app
        .findAll(
            tree,
            (node) => node.type.name === 'ScriptEditor' && node.props.page.pageId.includes('-new-'),
        )
        .map((node) => node.props.page.pageId)
        .find((id) => id !== draftPageId);
    assert.ok(importPageId, 'import creates a dedicated native editor subpage');
    let importTree = app.renderEditor(importPageId);
    const importPage = () =>
        app.findAll(
            importTree,
            (node) => node.type.name === 'NativeStackPage' && node.props.pageId === importPageId,
        )[0];
    const importButton = (label) =>
        app.findAll(
            importPage(),
            (node) => node.type.name === 'NativeButton' && node.props.text === label,
        )[0];
    assert.equal(
        app.findAll(
            importPage(),
            (node) => node.type.name === 'NativeInput' && node.props.value === 'Imported fixture',
        ).length,
        1,
    );
    let prevented = false;
    const codeWrapper = app.findAll(
        importPage(),
        (node) =>
            node.props?.role === 'group' &&
            node.props['aria-label'] === messages['userscripts.managerEditorAria'].vi,
    )[0];
    codeWrapper.props.onKeyDown({
        key: 's',
        ctrlKey: true,
        metaKey: false,
        preventDefault() {
            prevented = true;
        },
    });
    assert.equal(
        prevented,
        true,
        'Ctrl+S saves from the wrapper because Zalo Input does not forward keydown props',
    );
    await wait(20);
    tree = app.renderManager();
    importTree = app.renderEditor(importPageId);
    assert.equal(app.userscripts.length, 2);
    assert.equal(app.userscripts[0].code, importedCode, 'import preserves the file contents');
    app.findAll(
        page(managerPageId),
        (node) => node.props?.role === 'button' && node.props['aria-label'] === 'Imported fixture',
    )[0].props.onClick();
    importTree = app.renderEditor(importPageId);

    app.setConfirmResult(false);
    const removeCallsBeforeCancel = app.calls.filter(
        (call) => call.method === 'userscripts:remove',
    ).length;
    importButton(messages['userscripts.delete'].vi).props.onClick();
    await wait(15);
    assert.equal(app.confirmCalls, 1, 'Delete opens Zalo ConfirmManagerV2 before issuing its RPC');
    assert.equal(app.confirmConfig.windowId, '1');
    assert.equal(
        app.confirmConfig.name,
        'confirm_modal',
        "Delete uses the exact shared identity rendered by Zalo's native ConfirmManagerV2 host",
    );
    assert.equal(app.confirmConfig.params.title, messages['userscripts.managerDeleteTitle'].vi);
    assert.equal(
        app.confirmConfig.params.message,
        messages['userscripts.managerDeleteConfirm'].vi.replace('{name}', 'Imported fixture'),
    );
    assert.equal(app.confirmConfig.params.okText, messages['userscripts.delete'].vi);
    assert.equal(app.confirmConfig.params.okType, 'danger');
    assert.equal(app.confirmConfig.params.cancelText, messages['userscripts.cancel'].vi);
    assert.equal(app.confirmConfig.params.cancelType, 'neutral');
    assert.equal(app.nativeConfirmCalls, 0, 'Delete never invokes Chromium window.confirm');
    assert.equal(
        app.confirmAddCalls,
        0,
        "Delete does not replace the host's shared confirmation registration",
    );
    assert.equal(
        app.confirmDeleteCalls,
        0,
        "Delete never unregisters Zalo's shared confirmation identity",
    );
    assert.equal(
        app.confirmRegisteredCount,
        1,
        "the host's shared confirmation identity remains registered after Cancel",
    );
    assert.equal(
        app.confirmListenerCount,
        1,
        "one shared beforeClose listener observes interruption without replacing Zalo's trigger",
    );
    assert.equal(
        app.calls.filter((call) => call.method === 'userscripts:remove').length,
        removeCallsBeforeCancel,
        'cancelling Delete never sends a remove request to the Userscripts plugin',
    );
    assert.equal(
        app.userscripts.length,
        2,
        'cancelling the native confirmation preserves the selected script',
    );
    assert.ok(
        app.findAll(
            app.renderEditor(importPageId),
            (node) => node.type.name === 'NativeInput' && node.props.tagName === 'textarea',
        ).length,
        'cancelling Delete keeps the native editor page active and usable',
    );
    assert.equal(
        importButton(messages['userscripts.delete'].vi).props.type,
        'danger',
        'Delete uses Zalo’s native red danger Button theme',
    );

    app.setConfirmResult(true);
    const removeCallsBeforeAccept = app.calls.filter(
        (call) => call.method === 'userscripts:remove',
    ).length;
    importButton(messages['userscripts.delete'].vi).props.onClick();
    await wait(20);
    tree = app.renderManager();
    assert.equal(app.userscripts.length, 1, 'Delete removes the selected imported userscript');
    assert.equal(
        app.calls.filter((call) => call.method === 'userscripts:remove').length,
        removeCallsBeforeAccept + 1,
        'one genuine Accept callback sends exactly one userscripts:remove RPC',
    );
    assert.equal(
        app.navigationCalls.at(-1).method,
        'back',
        'successful Delete returns to the Userscripts list through StackNavigation',
    );
    assert.equal(
        app.findAll(
            page(managerPageId),
            (node) => node.props?.role === 'status' || node.props?.['aria-live'] === 'polite',
        ).length,
        0,
        'a successful Delete returns to the Userscripts manager without a Userscripts deleted status message',
    );
    const remainingRow = app.findAll(
        page(managerPageId),
        (node) => node.props?.role === 'button' && node.props['aria-label'] === 'Renamed script',
    )[0];
    remainingRow.props.onClick();
    editorTree = app.renderEditor(draftPageId);
    app.setConfirmResult(true);
    editorButton(messages['userscripts.delete'].vi).props.onClick();
    await wait(20);
    tree = app.renderManager();
    assert.equal(app.userscripts.length, 0, 'Delete also removes an existing saved userscript');
    assert.equal(
        app.findAll(
            tree,
            (node) =>
                node.type.name === 'NativeStackPage' &&
                node.props.pageId.startsWith(managerPageId + '-script-'),
        ).length,
        0,
        'deleted userscripts no longer leave stale native editor pages in the StackNavigation tree',
    );

    button(messages['userscripts.create'].vi).props.onClick();
    tree = app.renderManager();
    const cancelledDraftId = app.findAll(
        tree,
        (node) => node.type.name === 'ScriptEditor' && node.props.page.pageId.includes('-new-'),
    )[0].props.page.pageId;
    const cancelledDraftTree = app.renderEditor(cancelledDraftId);
    const cancelButton = app.findAll(
        cancelledDraftTree,
        (node) =>
            node.type.name === 'NativeButton' &&
            node.props.text === messages['userscripts.cancel'].vi,
    )[0];
    cancelButton.props.onClick();
    tree = app.renderManager();
    assert.equal(
        app.userscripts.length,
        0,
        'Cancel closes a new unsaved editor without creating a record',
    );
    assert.equal(
        app.findAll(
            tree,
            (node) =>
                node.type.name === 'ScriptEditor' && node.props.page.pageId === cancelledDraftId,
        ).length,
        0,
        'cancelling a new draft removes its native StackPage',
    );

    button(messages['userscripts.create'].vi).props.onClick();
    tree = app.renderManager();
    const blankDraftId = app.findAll(
        tree,
        (node) => node.type.name === 'ScriptEditor' && node.props.page.pageId.includes('-new-'),
    )[0].props.page.pageId;
    let blankDraftTree = app.renderEditor(blankDraftId);
    const blankDraftPage = () =>
        app.findAll(
            blankDraftTree,
            (node) => node.type.name === 'NativeStackPage' && node.props.pageId === blankDraftId,
        )[0];
    app.findAll(
        blankDraftPage(),
        (node) =>
            node.type.name === 'NativeInput' &&
            node.props.textKey === messages['userscripts.managerScriptNamePlaceholder'].vi,
    )[0].props.onChange({ target: { value: '' } });
    assert.equal(app.window.__zaloAdvancedSetLocale('en'), true);
    app.render();
    tree = app.renderManager();
    blankDraftTree = app.renderEditor(blankDraftId);
    assert.equal(
        app.findAll(blankDraftPage(), (node) => node.type.name === 'NativeSettingsHeader')[0].props
            .titleTextKey,
        messages['userscripts.managerScriptNamePlaceholder'].en,
        'clearing the name makes the editor navigation title follow the active-locale Input placeholder',
    );
    const blankDraftSave = () =>
        app.findAll(
            blankDraftPage(),
            (node) =>
                node.type.name === 'NativeButton' &&
                node.props.text === messages['userscripts.saveCode'].en,
        )[0];
    blankDraftSave().props.onClick();
    await wait(20);
    tree = app.renderManager();
    blankDraftTree = app.renderEditor(blankDraftId);
    const localeFallbackName = messages['userscripts.managerScriptNamePlaceholder'].en;
    const savedBlankDraft = app.userscripts.find((script) => script.name === localeFallbackName);
    assert.ok(
        savedBlankDraft,
        'an empty name is saved using the Input placeholder translated at Save time',
    );
    assert.match(
        savedBlankDraft.code,
        new RegExp('^// @name\\s+' + localeFallbackName + '$', 'm'),
        'the locale fallback is also written into @name metadata',
    );
    assert.equal(
        app.findAll(
            blankDraftPage(),
            (node) => node.type.name === 'NativeInput' && node.props.value === localeFallbackName,
        ).length,
        1,
        'after saving, the chosen name is filled into the editor Input value',
    );
    assert.equal(app.window.__zaloAdvancedSetLocale('vi'), true);
    app.render();
    tree = app.renderManager();
    blankDraftTree = app.renderEditor(blankDraftId);
    assert.equal(
        app.findAll(
            blankDraftPage(),
            (node) => node.type.name === 'NativeInput' && node.props.value === localeFallbackName,
        ).length,
        1,
        'changing locale after Save does not translate or replace the persisted script name',
    );
    assert.equal(
        app.findAll(blankDraftPage(), (node) => node.type.name === 'NativeSettingsHeader')[0].props
            .titleTextKey,
        localeFallbackName,
        'the editor navigation title remains the persisted name after locale changes',
    );
    app.unmount();
});

test('Userscripts launcher shows the live count of enabled scripts', async () => {
    const app = createHarness();
    app.userscripts.push(
        { id: 'enabled-one', name: 'Enabled one', enabled: true, code: 'console.log(1)' },
        { id: 'enabled-two', name: 'Enabled two', enabled: true, code: 'console.log(2)' },
        { id: 'disabled-one', name: 'Disabled one', enabled: false, code: 'console.log(3)' },
    );
    app.render();
    await wait(10);
    app.render();
    app.renderManager();
    await wait(10);
    app.renderManager();
    let mainPage = app.render();
    const advancedMessages = require('../plugins/advanced-settings/locale.json').messages;
    const launcherLabel = advancedMessages['advanced-settings.userscriptsTitle'].vi;
    let count = app.findAll(
        mainPage,
        (node) => node.props?.['aria-label'] === launcherLabel + ': 2 đã kích hoạt',
    )[0];
    assert.ok(count, 'the launcher shows two enabled scripts and excludes disabled scripts');
    assert.deepEqual(
        count.props.children,
        ['2 đã kích hoạt'],
        'the visible count explains that the number represents enabled scripts',
    );
    assert.equal(
        count.props.className,
        'mr-4 setting-section-content__item__status',
        'the enabled count uses Zalo’s native setting status typography',
    );
    assert.equal(
        count.props.className,
        'mr-4 setting-section-content__item__status',
        'the enabled count uses Zalo’s native, larger status typography instead of the small description style',
    );

    app.findAll(
        mainPage,
        (node) => node.props?.['aria-label'] === launcherLabel,
    )[0].props.onClick();
    let managerTree = app.renderManager();
    const enabledRow = app.findAll(
        managerTree,
        (node) => node.props?.role === 'button' && node.props['aria-label'] === 'Enabled one',
    )[0];
    const rowStatus = app.findAll(
        enabledRow,
        (node) => node.props?.className === 'mr-4 setting-section-content__item__status',
    )[0];
    assert.ok(
        rowStatus,
        'each script enabled/disabled label uses Zalo’s native setting status typography',
    );
    assert.deepEqual(
        rowStatus.props.children,
        ['Đã kích hoạt'],
        'enabled scripts use the requested Kích hoạt wording',
    );
    const disabledRow = app.findAll(
        managerTree,
        (node) => node.props?.role === 'button' && node.props['aria-label'] === 'Disabled one',
    )[0];
    const disabledStatus = app.findAll(
        disabledRow,
        (node) => node.props?.className === 'mr-4 setting-section-content__item__status',
    )[0];
    assert.deepEqual(
        disabledStatus.props.children,
        ['Đã tắt'],
        'disabled scripts retain the existing Đã tắt wording',
    );
    enabledRow.props.onClick();
    managerTree = app.renderManager();
    const editorPage = app.findAll(
        managerTree,
        (node) => node.type.name === 'ScriptEditor' && node.props.page.script?.id === 'enabled-one',
    )[0];
    const editorTree = app.renderEditor(editorPage.props.page.pageId);
    const editorToggleLabel = app.findAll(
        editorTree,
        (node) => node.props?.className === 'flx flx-col',
    )[0];
    assert.deepEqual(
        editorToggleLabel.props.children[0].props.children,
        ['Kích hoạt'],
        'the editor toggle label uses the action wording Kích hoạt without Đã',
    );
    app.findAll(editorTree, (node) => node.type.name === 'NativeToggle')[0].props.onChange(false);
    await wait(15);
    const toggledEditorTree = app.renderEditor(editorPage.props.page.pageId);
    assert.equal(
        app.findAll(
            toggledEditorTree,
            (node) => node.props?.role === 'status' || node.props?.['aria-live'] === 'polite',
        ).length,
        0,
        'toggling a userscript does not show an enabled or disabled success notification',
    );
    mainPage = app.render();
    count = app.findAll(
        mainPage,
        (node) => node.props?.['aria-label'] === launcherLabel + ': 1 đã kích hoạt',
    )[0];
    assert.ok(count, 'toggling an enabled script off immediately decrements the launcher count');
    app.unmount();
});

test('Userscripts Delete treats StackNavigation away from the editor as Cancel', async () => {
    const app = createHarness();
    const messages = require('../plugins/userscripts/locale.json').messages;
    app.userscripts.push({
        id: 'route-change-fixture',
        name: 'Route change fixture',
        enabled: true,
        code: 'console.log("fixture")',
    });
    app.render();
    await wait(10);
    const mainPage = app.render();
    app.findAll(
        mainPage,
        (node) =>
            node.props?.['aria-label'] ===
            require('../plugins/advanced-settings/locale.json').messages[
                'advanced-settings.userscriptsTitle'
            ].vi,
    )[0].props.onClick();
    let tree = app.renderManager();
    await wait(10);
    tree = app.renderManager();
    app.findAll(
        tree,
        (node) =>
            node.props?.role === 'button' && node.props['aria-label'] === 'Route change fixture',
    )[0].props.onClick();
    tree = app.renderManager();
    const pageId = app.findAll(
        tree,
        (node) =>
            node.type.name === 'ScriptEditor' &&
            node.props.page.script?.id === 'route-change-fixture',
    )[0].props.page.pageId;
    let editorTree = app.renderEditor(pageId);
    const editorPage = () =>
        app.findAll(
            editorTree,
            (node) => node.type.name === 'NativeStackPage' && node.props.pageId === pageId,
        )[0];
    const remove = app.findAll(
        editorPage(),
        (node) =>
            node.type.name === 'NativeButton' &&
            node.props.text === messages['userscripts.delete'].vi,
    )[0];
    const removeCallsBefore = app.calls.filter(
        (call) => call.method === 'userscripts:remove',
    ).length;
    app.holdNextConfirm();
    remove.props.onClick();
    await wait(10);
    assert.equal(
        app.confirmRegisteredCount,
        1,
        'the shared Zalo confirmation identity remains registered while open',
    );

    app.navigateTo('advanced-settings-userscripts-manager');
    editorTree = app.renderEditor(pageId);
    assert.equal(
        app.confirmCloseCalls,
        1,
        'leaving the editor closes its pending native confirmation',
    );
    assert.equal(
        app.confirmRegisteredCount,
        1,
        "route interruption preserves Zalo's shared confirmation registration",
    );
    assert.equal(
        app.calls.filter((call) => call.method === 'userscripts:remove').length,
        removeCallsBefore,
        'StackNavigation away from the editor never sends userscripts:remove',
    );
    assert.equal(app.userscripts.length, 1, 'the stored script remains after route interruption');
    assert.equal(
        app.resolveHeldConfirm(true),
        true,
        'a late Accept callback is delivered after route interruption',
    );
    await wait(10);
    assert.equal(
        app.calls.filter((call) => call.method === 'userscripts:remove').length,
        removeCallsBefore,
        'late Accept cannot resume deletion after navigation',
    );
    app.unmount();
});

test('large Userscripts saves transfer the full source without putting it in document.title', async () => {
    const app = createHarness();
    const messages = require('../plugins/userscripts/locale.json').messages;
    app.render();
    await wait(10);
    app.findAll(
        app.render(),
        (node) =>
            node.props?.['aria-label'] ===
            require('../plugins/advanced-settings/locale.json').messages[
                'advanced-settings.userscriptsTitle'
            ].vi,
    )[0].props.onClick();
    let tree = app.renderManager();
    await wait(10);
    tree = app.renderManager();
    app.findAll(
        tree,
        (node) =>
            node.type.name === 'NativeButton' &&
            node.props.text === messages['userscripts.create'].vi,
    )[0].props.onClick();
    tree = app.renderManager();
    const pageId = app.findAll(
        tree,
        (node) => node.type.name === 'ScriptEditor' && node.props.page.pageId.includes('-new-'),
    )[0].props.page.pageId;
    let editorTree = app.renderEditor(pageId);
    const editorPage = () =>
        app.findAll(
            editorTree,
            (node) => node.type.name === 'NativeStackPage' && node.props.pageId === pageId,
        )[0];
    const name = app.findAll(
        editorPage(),
        (node) =>
            node.type.name === 'NativeInput' &&
            node.props.textKey === messages['userscripts.managerScriptNamePlaceholder'].vi,
    )[0];
    name.props.onChange({ target: { value: 'Large userscript' } });
    editorTree = app.renderEditor(pageId);
    const largeCode =
        '// ==UserScript==\n// @name Large userscript\n// ==/UserScript==\n/*' +
        'x'.repeat(1024 * 1024) +
        '*/';
    const source = app.findAll(
        editorPage(),
        (node) => node.type.name === 'NativeInput' && node.props.tagName === 'textarea',
    )[0];
    source.props.onChange({ target: { value: largeCode } });
    editorTree = app.renderEditor(pageId);
    const save = app.findAll(
        editorPage(),
        (node) =>
            node.type.name === 'NativeButton' &&
            node.props.text === messages['userscripts.saveCode'].vi,
    )[0];
    await save.props.onClick();

    assert.equal(app.userscripts.length, 1, 'the large source is persisted by the Save handler');
    assert.equal(
        app.userscripts[0].code,
        largeCode,
        'the complete 1 MiB source survives the renderer-to-main request',
    );
    assert.deepEqual(
        app.navigationCalls.at(-1),
        { method: 'back' },
        'a completed large save returns to the manager',
    );
    const rpcTitles = app.titleWrites.filter((value) =>
        value.startsWith('LINUX_ADVANCED_SETTINGS_RPC:'),
    );
    assert.ok(rpcTitles.length > 0, 'the RPC still uses the native title-change signal');
    assert.ok(
        rpcTitles.every((value) => value.length < 64),
        'the title carries only a short request id, never script contents',
    );
    app.unmount();
});

test('Userscripts Delete does not issue a remove RPC when the native confirmation is interrupted by editor unmount', async () => {
    const app = createHarness();
    const messages = require('../plugins/userscripts/locale.json').messages;
    app.render();
    await wait(10);
    const mainPage = app.render();
    const launcher = app.findAll(
        mainPage,
        (node) =>
            node.props?.['aria-label'] ===
            require('../plugins/advanced-settings/locale.json').messages[
                'advanced-settings.userscriptsTitle'
            ].vi,
    )[0];
    launcher.props.onClick();
    let tree = app.renderManager();
    await wait(10);
    tree = app.renderManager();
    const createButton = app.findAll(
        tree,
        (node) =>
            node.type.name === 'NativeButton' &&
            node.props.text === messages['userscripts.create'].vi,
    )[0];
    createButton.props.onClick();
    tree = app.renderManager();
    const pageId = app.findAll(
        tree,
        (node) => node.type.name === 'ScriptEditor' && node.props.page.pageId.includes('-new-'),
    )[0].props.page.pageId;
    let editorTree = app.renderEditor(pageId);
    const editorPage = () =>
        app.findAll(
            editorTree,
            (node) => node.type.name === 'NativeStackPage' && node.props.pageId === pageId,
        )[0];
    const nameInput = app.findAll(
        editorPage(),
        (node) =>
            node.type.name === 'NativeInput' &&
            node.props.textKey === messages['userscripts.managerScriptNamePlaceholder'].vi,
    )[0];
    nameInput.props.onChange({ target: { value: 'Interrupted delete fixture' } });
    const sourceInput = app.findAll(
        editorPage(),
        (node) => node.type.name === 'NativeInput' && node.props.tagName === 'textarea',
    )[0];
    sourceInput.props.onChange({ target: { value: 'console.log("interrupted delete");' } });
    const saveButton = app.findAll(
        editorPage(),
        (node) =>
            node.type.name === 'NativeButton' &&
            node.props.text === messages['userscripts.saveCode'].vi,
    )[0];
    saveButton.props.onClick();
    await wait(20);
    tree = app.renderManager();
    app.navigateTo(pageId);
    editorTree = app.renderEditor(pageId);
    assert.equal(app.userscripts.length, 1);

    const removeButton = app.findAll(
        editorPage(),
        (node) =>
            node.type.name === 'NativeButton' &&
            node.props.text === messages['userscripts.delete'].vi,
    )[0];
    const removeCallsBefore = app.calls.filter(
        (call) => call.method === 'userscripts:remove',
    ).length;
    app.holdNextConfirm();
    removeButton.props.onClick();
    await wait(15);
    assert.equal(
        app.confirmCalls,
        1,
        'the real Delete handler opened the native Zalo confirmation modal',
    );
    assert.equal(
        app.confirmCloseCalls,
        0,
        'the confirmation remains open until the editor is interrupted',
    );
    assert.equal(
        app.confirmRegisteredCount,
        1,
        'the host confirmation identity stays registered while visible',
    );
    app.unmount();
    await wait(5);
    assert.equal(app.confirmCloseCalls, 1, 'unmount closes the pending Zalo confirmation modal');
    assert.equal(
        app.confirmRegisteredCount,
        1,
        "unmount does not unregister Zalo's shared confirmation identity",
    );
    assert.equal(
        app.resolveHeldConfirm(true),
        true,
        'the harness delivers a deliberately late Accept callback after interruption',
    );
    await wait(5);
    assert.equal(
        app.calls.filter((call) => call.method === 'userscripts:remove').length,
        removeCallsBefore,
        'an interrupted confirmation never sends userscripts:remove after its editor unmounts',
    );
    assert.equal(
        app.userscripts.length,
        1,
        'the script remains persisted when its confirmation is interrupted',
    );
    assert.equal(
        app.stateUpdatesAfterUnmount,
        0,
        'the interrupted handler does not update state after unmount',
    );
});

test('Userscripts Delete treats an external Zalo modal close as Cancel and ignores a late Accept callback', async () => {
    const app = createHarness();
    const messages = require('../plugins/userscripts/locale.json').messages;
    app.userscripts.push({
        id: 'external-close-fixture',
        name: 'External close fixture',
        enabled: true,
        code: 'console.log("fixture")',
    });
    app.render();
    await wait(10);
    const mainPage = app.render();
    app.findAll(
        mainPage,
        (node) =>
            node.props?.['aria-label'] ===
            require('../plugins/advanced-settings/locale.json').messages[
                'advanced-settings.userscriptsTitle'
            ].vi,
    )[0].props.onClick();
    let tree = app.renderManager();
    await wait(10);
    tree = app.renderManager();
    app.findAll(
        tree,
        (node) =>
            node.props?.role === 'button' && node.props['aria-label'] === 'External close fixture',
    )[0].props.onClick();
    tree = app.renderManager();
    const pageId = app.findAll(
        tree,
        (node) =>
            node.type.name === 'ScriptEditor' &&
            node.props.page.script?.id === 'external-close-fixture',
    )[0].props.page.pageId;
    let editorTree = app.renderEditor(pageId);
    const editorPage = () =>
        app.findAll(
            editorTree,
            (node) => node.type.name === 'NativeStackPage' && node.props.pageId === pageId,
        )[0];
    const remove = () =>
        app.findAll(
            editorPage(),
            (node) =>
                node.type.name === 'NativeButton' &&
                node.props.text === messages['userscripts.delete'].vi,
        )[0];
    const removeCallsBefore = app.calls.filter(
        (call) => call.method === 'userscripts:remove',
    ).length;
    app.holdNextConfirm();
    remove().props.onClick();
    remove().props.onClick();
    await wait(10);
    assert.equal(
        app.confirmCalls,
        1,
        'the editor operation lock prevents duplicate confirmation dialogs',
    );
    assert.equal(
        app.confirmRegisteredCount,
        1,
        'the shared modal identity remains registered while its dialog is visible',
    );
    app.interruptConfirm();
    await wait(10);
    assert.equal(
        app.confirmCloseCalls,
        1,
        'an external Zalo close dismisses the pending confirmation',
    );
    assert.equal(
        app.confirmRegisteredCount,
        1,
        'external dismissal preserves the shared modal identity',
    );
    assert.equal(
        app.calls.filter((call) => call.method === 'userscripts:remove').length,
        removeCallsBefore,
        'external modal dismissal is treated as Cancel and never sends userscripts:remove',
    );
    assert.equal(app.userscripts.length, 1, 'the stored script remains after external dismissal');
    editorTree = app.renderEditor(pageId);
    assert.ok(
        app.findAll(
            editorPage(),
            (node) => node.type.name === 'NativeInput' && node.props.tagName === 'textarea',
        ).length,
        'the native editor remains usable after the confirmation is interrupted',
    );
    assert.equal(
        app.resolveHeldConfirm(true),
        true,
        'a late Accept callback is delivered after the modal has been dismissed',
    );
    await wait(10);
    assert.equal(
        app.calls.filter((call) => call.method === 'userscripts:remove').length,
        removeCallsBefore,
        'the late Accept callback cannot resume a cancelled deletion',
    );
    app.unmount();
});

test('Userscripts Delete reports an unavailable native Zalo confirmation manager without falling back to window.confirm', async () => {
    const app = createHarness({ confirmManagerAvailable: false });
    const messages = require('../plugins/userscripts/locale.json').messages;
    app.userscripts.push({
        id: 'unavailable-confirm-fixture',
        name: 'Unavailable confirmation fixture',
        enabled: true,
        code: 'console.log("fixture")',
    });
    app.render();
    await wait(10);
    const mainPage = app.render();
    app.findAll(
        mainPage,
        (node) =>
            node.props?.['aria-label'] ===
            require('../plugins/advanced-settings/locale.json').messages[
                'advanced-settings.userscriptsTitle'
            ].vi,
    )[0].props.onClick();
    let tree = app.renderManager();
    await wait(10);
    tree = app.renderManager();
    app.findAll(
        tree,
        (node) =>
            node.props?.role === 'button' &&
            node.props['aria-label'] === 'Unavailable confirmation fixture',
    )[0].props.onClick();
    tree = app.renderManager();
    const pageId = app.findAll(
        tree,
        (node) =>
            node.type.name === 'ScriptEditor' &&
            node.props.page.script?.id === 'unavailable-confirm-fixture',
    )[0].props.page.pageId;
    const editorTree = app.renderEditor(pageId);
    const editorPage = app.findAll(
        editorTree,
        (node) => node.type.name === 'NativeStackPage' && node.props.pageId === pageId,
    )[0];
    const remove = app.findAll(
        editorPage,
        (node) =>
            node.type.name === 'NativeButton' &&
            node.props.text === messages['userscripts.delete'].vi,
    )[0];
    remove.props.onClick();
    await wait(10);
    assert.equal(
        app.confirmCalls,
        0,
        'no confirmation is fabricated when Zalo does not expose its manager',
    );
    assert.equal(app.nativeConfirmCalls, 0, 'the fallback never invokes Chromium window.confirm');
    assert.equal(
        app.calls.filter((call) => call.method === 'userscripts:remove').length,
        0,
        'Delete cannot issue its RPC when native Zalo confirmation is unavailable',
    );
    assert.equal(
        app.userscripts.length,
        1,
        'the script is preserved while confirmation is unavailable',
    );
    const updatedEditor = app.renderEditor(pageId);
    assert.ok(
        app.findAll(
            updatedEditor,
            (node) =>
                node.props?.role === 'alert' &&
                node.props.children?.includes(messages['userscripts.errorConfirmUnavailable'].vi),
        ).length,
        'the editor reports that Zalo confirmation is unavailable',
    );
    app.unmount();
});

test('Userscripts Manager ignores a list response after its native StackPage unmounts', async () => {
    const app = createHarness();
    app.render();
    await wait(10);
    const mainPage = app.render();
    app.findAll(
        mainPage,
        (node) =>
            node.props?.['aria-label'] ===
            require('../plugins/advanced-settings/locale.json').messages[
                'advanced-settings.userscriptsTitle'
            ].vi,
    )[0].props.onClick();
    const release = app.holdNextUserscriptsList();
    app.renderManager();
    app.unmount();
    release();
    await wait(15);
    assert.equal(
        app.stateUpdatesAfterUnmount,
        0,
        'a pending Userscripts list request cannot update state after StackPage unmount',
    );
});

test('all native Default buttons stay spinner-free and width-stable while persistence is pending', async () => {
    const app = createHarness();
    const messages = require('../plugins/advanced-settings/locale.json').messages;
    app.render();
    await wait(10);
    let tree = app.render();
    const resetLabel = messages['advanced-settings.reset'].vi;
    const defaults = () =>
        app.findAll(
            tree,
            (node) => node.type.name === 'NativeButton' && node.props.text === resetLabel,
        );

    assert.equal(
        defaults().length,
        4,
        'both sound and both Screenshot Delay defaults use native Button controls',
    );
    for (const [index, kind] of [
        [0, 'ringtone'],
        [1, 'ringback'],
    ]) {
        const release = app.holdNextSoundSave();
        const before = defaults()[index];
        assert.equal(before.props.loading, false, kind + ' Default starts without a spinner');
        const resetPromise = before.props.onClick();
        tree = app.render();
        const during = defaults()[index];
        assert.equal(during.type, before.type, kind + ' remains the same native Button component');
        assert.equal(
            during.props.disabled,
            true,
            kind + ' remains protected against duplicate reset writes',
        );
        assert.equal(
            during.props.loading,
            false,
            kind + ' never renders a pending spinner or changes its intrinsic width',
        );
        release();
        await resetPromise;
        tree = app.render();
    }

    for (const [index, key] of [
        [2, 'withZalo'],
        [3, 'withoutZalo'],
    ]) {
        const release = app.holdNextDelaySave();
        const before = defaults()[index];
        assert.equal(
            before.props.loading,
            false,
            key + ' Screenshot Delay Default starts without a spinner',
        );
        const resetPromise = before.props.onClick();
        tree = app.render();
        const during = defaults()[index];
        assert.equal(during.type, before.type, key + ' remains the same native Button component');
        assert.equal(
            during.props.disabled,
            true,
            key + ' remains protected against duplicate reset writes',
        );
        assert.equal(
            during.props.loading,
            false,
            key + ' never renders a pending spinner or changes its intrinsic width',
        );
        release();
        await resetPromise;
        tree = app.render();
    }
    app.unmount();
});

test('both Screenshot Delay native Inputs stay enabled through overlapping debounce saves and blur', async () => {
    for (const scenario of [
        { key: 'zcapDelayWithZalo', kind: 'withZalo', first: '101', latest: '1012' },
        { key: 'zcapDelayWithoutZalo', kind: 'withoutZalo', first: '499', latest: '4998' },
    ]) {
        const app = createHarness();
        app.render();
        await wait(10);
        let tree = app.render();
        const findInput = () =>
            app.findAll(
                tree,
                (node) =>
                    node.type.name === 'NativeInput' && node.props['aria-label'] === scenario.key,
            )[0];
        const initial = findInput();
        assert.equal(
            initial.props.type,
            'number',
            scenario.key + ' retains native numeric input behavior',
        );
        assert.equal(initial.props.disabled, false);

        const releaseFirstSave = app.holdNextDelaySave();
        initial.props.onChange({ target: { value: scenario.first } });
        await wait(420);
        tree = app.render();
        const whileFirstSavePending = findInput();
        assert.equal(
            whileFirstSavePending.type,
            initial.type,
            scenario.key + ' keeps the same native React Input component type across state updates',
        );
        assert.equal(
            whileFirstSavePending.props.disabled,
            false,
            scenario.key + ' must not be disabled when debounce starts its first save',
        );

        whileFirstSavePending.props.onChange({ target: { value: scenario.latest } });
        tree = app.render();
        const afterFurtherTyping = findInput();
        assert.equal(
            afterFurtherTyping.props.value,
            scenario.latest,
            scenario.key + ' accepts additional digits while an earlier save remains in flight',
        );
        assert.equal(
            afterFurtherTyping.props.disabled,
            false,
            scenario.key + ' remains enabled while the newer value is pending',
        );
        afterFurtherTyping.props.onBlur({ target: { value: scenario.latest } });
        releaseFirstSave();
        await wait(20);

        assert.equal(
            app.settings[scenario.key],
            Number(scenario.latest),
            scenario.key + ' persists the newest value after the older in-flight save completes',
        );
        const saves = app.calls.filter(
            (call) => call.method === 'saveScreenshotDelay' && call.args[0] === scenario.kind,
        );
        assert.deepEqual(
            saves.map((call) => call.args[1]),
            [scenario.first, scenario.latest],
            scenario.key + ' flushes the newest blur value after the older debounced save',
        );
        app.unmount();
    }
});

test('Screenshot Delay Default buttons stay width-stable while their save is pending', async () => {
    const app = createHarness();
    app.render();
    await wait(10);
    let tree = app.render();
    const resetButtons = () =>
        app.findAll(
            tree,
            (node) =>
                node.type.name === 'NativeButton' && node.props.text === messagesForTest().reset,
        );
    const initial = resetButtons().slice(2);
    assert.equal(initial.length, 2, 'both Screenshot Delay rows expose native Default buttons');
    assert.ok(
        initial.every((button) => button.props.loading === false),
        'idle Default buttons do not reserve a spinner state',
    );

    const releaseSave = app.holdNextDelaySave();
    initial[0].props.onClick();
    await wait(10);
    tree = app.render();
    const pending = resetButtons().slice(2);
    assert.equal(
        pending[0].props.disabled,
        true,
        'the active Default action remains disabled to prevent duplicate saves',
    );
    assert.equal(
        pending[0].props.loading,
        false,
        'the active Default action must not inject a width-changing native spinner',
    );
    assert.equal(
        pending[1].props.loading,
        false,
        'the other Default button also remains spinner-free',
    );
    releaseSave();
    await wait(10);
    app.unmount();
});

test('Browse stays enabled when blur has already started a pending sound autosave', async () => {
    const app = createHarness();
    app.render();
    await wait(10);
    let tree = app.render();
    const ringtone = app.findAll(
        tree,
        (node) =>
            node.type.name === 'NativeInput' &&
            node.props['aria-label'] === messagesForTest().ringtone,
    )[0];
    const releaseSave = app.holdNextSoundSave();

    ringtone.props.onChange({ target: { value: '/tmp/advanced-settings-blur-pending.wav' } });
    ringtone.props.onBlur({ target: { value: '/tmp/advanced-settings-blur-pending.wav' } });
    await wait(10);

    tree = app.render();
    const browse = app.findAll(
        tree,
        (node) => node.type.name === 'NativeButton' && node.props.text === messagesForTest().browse,
    )[0];
    assert.equal(
        browse.props.disabled,
        false,
        'the pending autosave must not disable Browse after blur begins the save',
    );

    const browsePromise = browse.props.onClick();
    await wait(10);
    assert.equal(
        app.calls.some((call) => call.method === 'pickSound'),
        false,
        'the picker request remains queued until the blur-triggered autosave finishes',
    );
    releaseSave();
    await browsePromise;

    const pendingSaveIndex = app.calls.findIndex(
        (call) =>
            call.method === 'saveSound' &&
            call.args[1] === '/tmp/advanced-settings-blur-pending.wav',
    );
    const pickerIndex = app.calls.findIndex((call) => call.method === 'pickSound');
    const selectedSaveIndex = app.calls.findIndex(
        (call) => call.method === 'saveSound' && call.args[1] === '/tmp/advanced-settings-test.wav',
    );
    assert.ok(
        pendingSaveIndex >= 0 && pickerIndex > pendingSaveIndex && selectedSaveIndex > pickerIndex,
        'blur autosave, picker and selected-file save execute in order',
    );
    app.unmount();
});

test('native Browse RPC remains pending until the user closes the file chooser', async () => {
    const app = createHarness();
    app.render();
    await wait(10);
    const tree = app.render();
    const browse = app.findAll(
        tree,
        (node) => node.type.name === 'NativeButton' && node.props.text === messagesForTest().browse,
    )[0];
    const initialTimeoutSchedules = app.rpcTimeoutSchedules;
    const releasePicker = app.holdNextPicker();

    const browsePromise = browse.props.onClick();
    await wait(10);
    assert.equal(
        app.calls.filter((call) => call.method === 'pickSound').length,
        1,
        'Browse opens one native file chooser request',
    );
    assert.equal(
        app.rpcTimeoutSchedules,
        initialTimeoutSchedules,
        'a user-controlled native dialog must not receive the generic 15-second RPC timeout',
    );

    releasePicker();
    await browsePromise;
    assert.equal(
        app.settings.ringtone,
        '/tmp/advanced-settings-test.wav',
        'the selected path is still saved when the dialog eventually returns',
    );
    app.unmount();
});

test('cancelling Browse releases the RPC queue and operation lock for the next selection', async () => {
    const app = createHarness();
    app.render();
    await wait(10);

    const firstTree = app.render();
    const firstBrowse = app.findAll(
        firstTree,
        (node) => node.type.name === 'NativeButton' && node.props.text === messagesForTest().browse,
    )[0];
    const cancelPicker = app.holdNextPicker(null);
    const cancelled = firstBrowse.props.onClick();
    await wait(10);
    assert.equal(app.calls.filter((call) => call.method === 'pickSound').length, 1);
    cancelPicker();
    await cancelled;
    assert.equal(app.settings.ringtone, '', 'cancellation leaves the persisted sound unchanged');
    assert.deepEqual(
        app.pendingRpcIds,
        [],
        'the completed cancellation response removes its pending RPC callback',
    );

    const secondTree = app.render();
    const secondBrowse = app.findAll(
        secondTree,
        (node) => node.type.name === 'NativeButton' && node.props.text === messagesForTest().browse,
    )[0];
    await secondBrowse.props.onClick();
    assert.deepEqual(
        app.pendingRpcIds,
        [],
        'the selected-file response also removes its pending RPC callback',
    );
    assert.equal(
        app.calls.filter((call) => call.method === 'pickSound').length,
        2,
        'a new Browse request can run after the cancelled RPC has settled and cleaned up',
    );
    assert.equal(
        app.settings.ringtone,
        '/tmp/advanced-settings-test.wav',
        'the subsequent selection is persisted normally',
    );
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
    const previewButton = (label) =>
        app.findAll(tree, (node) => node.type.name === 'NativeButton' && node.props.text === label);
    await previewButton(previewLabel)[0].props.onClick();
    assert.equal(
        app.audioInstances.length,
        1,
        'the first preview creates one ringtone audio instance',
    );
    assert.equal(app.audioInstances[0].paused, false, 'ringtone starts playing');

    tree = app.render();
    await previewButton(previewLabel)[0].props.onClick();
    assert.equal(
        app.audioInstances.length,
        2,
        'switching preview creates the ringback audio instance',
    );
    assert.equal(
        app.audioInstances[0].paused,
        true,
        'starting ringback pauses the currently playing ringtone',
    );
    assert.equal(
        app.audioInstances[0].pauseCount,
        1,
        'the previous preview is stopped exactly once',
    );
    assert.equal(app.audioInstances[1].paused, false, 'ringback starts after ringtone is stopped');
    assert.deepEqual(
        app.audioInstances.filter((audio) => !audio.paused),
        [app.audioInstances[1]],
        'at most one preview audio instance can be playing',
    );

    tree = app.render();
    assert.equal(
        previewButton(stopLabel).length,
        1,
        'only the active ringback button changes to Stop preview',
    );
    await previewButton(previewLabel)[0].props.onClick();
    assert.equal(app.audioInstances.length, 3, 'switching back creates a fresh ringtone preview');
    assert.equal(app.audioInstances[1].paused, true, 'switching back pauses ringback');
    assert.equal(app.audioInstances[2].paused, false, 'the newly selected ringtone preview plays');

    tree = app.render();
    await previewButton(stopLabel)[0].props.onClick();
    assert.equal(
        app.audioInstances[2].paused,
        true,
        'clicking the active preview button stops playback',
    );
    assert.deepEqual(
        app.audioInstances.filter((audio) => !audio.paused),
        [],
        'no preview remains playing after Stop preview',
    );
    app.unmount();
});

test('switching preview while the previous source is still loading only starts the latest selection', async () => {
    const app = createHarness();
    const messages = require('../plugins/advanced-settings/locale.json').messages;
    const previewLabel = messages['advanced-settings.preview'].vi;
    app.render();
    await wait(10);
    const tree = app.render();
    const buttons = app.findAll(
        tree,
        (node) => node.type.name === 'NativeButton' && node.props.text === previewLabel,
    );
    const releaseFirstSource = app.holdNextPreview();

    const ringtoneRequest = buttons[0].props.onClick();
    await wait(5);
    const ringbackRequest = buttons[1].props.onClick();
    releaseFirstSource();
    await Promise.all([ringtoneRequest, ringbackRequest]);

    assert.equal(
        app.audioInstances.length,
        1,
        'the superseded ringtone response never constructs an Audio instance',
    );
    assert.match(
        app.audioInstances[0].src,
        /default-sound\.mp3$/,
        'only the latest ringback preview source is played',
    );
    assert.equal(app.audioPlayCount, 1, 'only the latest preview starts playback');
    app.unmount();
});

test('a late play rejection from a switched preview cannot affect the newer playback', async () => {
    const app = createHarness();
    const previewLabel = require('../plugins/advanced-settings/locale.json').messages[
        'advanced-settings.preview'
    ].vi;
    app.render();
    await wait(10);
    const tree = app.render();
    const buttons = app.findAll(
        tree,
        (node) => node.type.name === 'NativeButton' && node.props.text === previewLabel,
    );
    const playGate = app.holdNextAudioPlay();

    const ringtoneRequest = buttons[0].props.onClick();
    await wait(10);
    const ringtone = app.audioInstances[0];
    assert.equal(
        ringtone.paused,
        false,
        'the first preview has entered its pending play operation',
    );

    const ringbackRequest = buttons[1].props.onClick();
    await wait(10);
    const ringback = app.audioInstances[1];
    assert.equal(
        ringtone.paused,
        true,
        'switching previews pauses the audio whose play promise is pending',
    );
    assert.equal(ringtone.src, '', 'switching previews releases the pending audio source');
    assert.equal(
        ringback.paused,
        false,
        'the new preview starts while the old play promise is pending',
    );

    playGate.reject(
        Object.assign(new Error('play interrupted by source replacement'), { name: 'AbortError' }),
    );
    await Promise.all([ringtoneRequest, ringbackRequest]);

    assert.equal(ringback.paused, false, 'the stale play rejection cannot stop the newer preview');
    assert.equal(ringback.src, 'file:///default-sound.mp3', 'the newer preview retains its source');
    assert.equal(
        app.findAll(app.render(), (node) => node.props?.role === 'alert').length,
        0,
        'the stale rejection cannot publish an error on either preview row',
    );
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
    const preview = app.findAll(
        tree,
        (node) => node.type.name === 'NativeButton' && node.props.text === previewLabel,
    )[0];
    const playGate = app.holdNextAudioPlay();

    const previewRequest = preview.props.onClick();
    await wait(10);
    const audio = app.audioInstances[0];
    const stop = app.findAll(
        app.render(),
        (node) => node.type.name === 'NativeButton' && node.props.text === stopLabel,
    )[0];
    assert.ok(stop, 'the pending preview is already exposed as an active toggle');
    await stop.props.onClick();
    assert.equal(audio.paused, true, 'toggling the active preview pauses it before play settles');
    assert.equal(audio.src, '', 'Stop releases the pending audio source');

    playGate.reject(Object.assign(new Error('play interrupted by Stop'), { name: 'AbortError' }));
    await previewRequest;
    assert.equal(audio.paused, true, 'the late play rejection cannot revive the stopped preview');
    assert.equal(
        app.findAll(app.render(), (node) => node.props?.role === 'alert').length,
        0,
        'stopping a pending preview does not surface a stale playback error',
    );
    app.unmount();
});

test('preview switching and unmount release audio resources and ignore stale callbacks', async () => {
    const app = createHarness();
    const previewLabel = require('../plugins/advanced-settings/locale.json').messages[
        'advanced-settings.preview'
    ].vi;
    app.render();
    await wait(10);
    let tree = app.render();
    const previewButtons = () =>
        app.findAll(
            tree,
            (node) => node.type.name === 'NativeButton' && node.props.text === previewLabel,
        );
    await previewButtons()[0].props.onClick();
    const ringtone = app.audioInstances[0];
    const staleError = ringtone.listeners.error;

    tree = app.render();
    await previewButtons()[0].props.onClick();
    assert.equal(ringtone.paused, true, 'switching preview pauses the previous Audio instance');
    assert.equal(ringtone.src, '', 'switching preview releases the previous media source');
    assert.equal(ringtone.loadCount, 1, 'switching preview resets the previous media resource');
    assert.deepEqual(
        Object.keys(ringtone.listeners),
        [],
        'switching preview detaches old event listeners',
    );

    staleError();
    const ringback = app.audioInstances[1];
    assert.equal(ringback.paused, false, 'a stale callback cannot stop the newer preview');
    app.unmount();
    assert.equal(ringback.paused, true, 'unmount pauses the active preview');
    assert.equal(ringback.src, '', 'unmount releases the active media source');
    assert.equal(ringback.loadCount, 1, 'unmount resets the active media resource');
    assert.deepEqual(
        Object.keys(ringback.listeners),
        [],
        'unmount detaches active event listeners',
    );
});

test('audio ended cleanup ignores a stale error event', async () => {
    const app = createHarness();
    const previewLabel = require('../plugins/advanced-settings/locale.json').messages[
        'advanced-settings.preview'
    ].vi;
    app.render();
    await wait(10);
    const tree = app.render();
    const preview = app.findAll(
        tree,
        (node) => node.type.name === 'NativeButton' && node.props.text === previewLabel,
    )[0];
    await preview.props.onClick();
    const audio = app.audioInstances[0];
    const ended = audio.listeners.ended;
    const staleError = audio.listeners.error;

    ended();
    staleError();
    assert.equal(audio.paused, true, 'ended releases and pauses the completed preview');
    assert.equal(audio.src, '', 'ended releases the media source');
    assert.equal(audio.loadCount, 1, 'ended resets the media resource exactly once');
    assert.deepEqual(
        Object.keys(audio.listeners),
        [],
        'ended detaches both listeners before a later error can fire',
    );
    const afterEnded = app.render();
    assert.equal(
        app.findAll(afterEnded, (node) => node.props?.role === 'alert').length,
        0,
        'a late error callback after ended does not publish a stale preview error',
    );
    app.unmount();
});

test('an active audio error releases its media resource and reports the preview error', async () => {
    const app = createHarness();
    const messages = require('../plugins/advanced-settings/locale.json').messages;
    const previewLabel = messages['advanced-settings.preview'].vi;
    app.render();
    await wait(10);
    const tree = app.render();
    const preview = app.findAll(
        tree,
        (node) => node.type.name === 'NativeButton' && node.props.text === previewLabel,
    )[0];
    await preview.props.onClick();
    const audio = app.audioInstances[0];

    audio.listeners.error();
    assert.equal(audio.paused, true, 'an active media error pauses the failed preview');
    assert.equal(audio.src, '', 'an active media error releases the source');
    assert.equal(audio.loadCount, 1, 'an active media error resets the resource');
    const afterError = app.render();
    const alert = app.findAll(afterError, (node) => node.props?.role === 'alert')[0];
    assert.equal(alert.type, 'span', 'inline row errors use the native description span element');
    assert.equal(
        alert.props.children[0],
        messages['advanced-settings.previewError'].vi,
        'an active media error is surfaced in the ringtone row',
    );
    app.unmount();
});

test('a rejected audio play promise releases the preview and reports its error', async () => {
    const app = createHarness();
    const messages = require('../plugins/advanced-settings/locale.json').messages;
    const previewLabel = messages['advanced-settings.preview'].vi;
    app.render();
    await wait(10);
    const tree = app.render();
    const preview = app.findAll(
        tree,
        (node) => node.type.name === 'NativeButton' && node.props.text === previewLabel,
    )[0];
    app.rejectNextAudioPlay(new Error('NotAllowedError'));

    await preview.props.onClick();
    const audio = app.audioInstances[0];
    assert.equal(audio.paused, true, 'a rejected play promise pauses the preview');
    assert.equal(audio.src, '', 'a rejected play promise releases the source');
    assert.equal(audio.loadCount, 1, 'a rejected play promise resets the resource');
    const afterReject = app.render();
    const alert = app.findAll(afterReject, (node) => node.props?.role === 'alert')[0];
    assert.equal(
        alert.props.children[0],
        messages['advanced-settings.errorGeneric'].vi,
        'a rejected play promise is reported through the existing error mapping',
    );
    app.unmount();
});

test('Keep recalled and Developer Mode roll back rejected RPCs and release their operation locks', async () => {
    const app = createHarness();
    app.render();
    await wait(10);

    let tree = app.render();
    let toggles = app.findAll(tree, (node) => node.type.name === 'NativeToggle');
    assert.equal(toggles.length, 2);

    app.rejectNextRpc(
        'setKeepRecalled',
        Object.assign(new Error('recalled write rejected'), {
            code: 'ADVANCED_SETTINGS_INVALID_VALUE',
        }),
    );
    await toggles[0].props.onChange(true);
    assert.equal(
        app.settings.keepRecalled,
        false,
        'a rejected Keep recalled write restores the previous persisted value',
    );
    tree = app.render();
    toggles = app.findAll(tree, (node) => node.type.name === 'NativeToggle');
    assert.equal(
        toggles[0].props.checked,
        false,
        'the controlled Keep recalled Toggle reflects the rollback',
    );
    assert.equal(
        toggles[0].props.disabled,
        false,
        'the Keep recalled operation lock is released after rejection',
    );
    await toggles[0].props.onChange(true);
    assert.equal(
        app.settings.keepRecalled,
        true,
        'a retry succeeds after the failed Keep recalled RPC',
    );

    tree = app.render();
    toggles = app.findAll(tree, (node) => node.type.name === 'NativeToggle');
    app.rejectNextRpc('setDevMode', new Error('Dev Mode write rejected'));
    await toggles[1].props.onChange(false);
    assert.equal(
        app.settings.devModeEnabled,
        true,
        'a rejected Developer Mode write restores the previous value',
    );
    tree = app.render();
    toggles = app.findAll(tree, (node) => node.type.name === 'NativeToggle');
    assert.equal(
        toggles[1].props.checked,
        true,
        'the controlled Developer Mode Toggle reflects the rollback',
    );
    assert.equal(
        toggles[1].props.disabled,
        false,
        'the Developer Mode operation lock is released after rejection',
    );
    await toggles[1].props.onChange(false);
    assert.equal(
        app.settings.devModeEnabled,
        false,
        'a retry succeeds after the failed Developer Mode RPC',
    );

    assert.equal(app.calls.filter((call) => call.method === 'setKeepRecalled').length, 2);
    assert.equal(app.calls.filter((call) => call.method === 'setDevMode').length, 2);
    assert.deepEqual(
        app.pendingRpcIds,
        [],
        'all successful and rejected RPC responses clean up their callbacks',
    );
    app.unmount();
});

test('Keep recalled native Toggle persists both states without a confirmation popup', async () => {
    const app = createHarness();
    app.render();
    await wait(10);
    let tree = app.render();
    let toggles = app.findAll(tree, (node) => node.type.name === 'NativeToggle');

    assert.equal(toggles.length, 2, 'both settings use the registered native Zalo Toggle');
    assert.equal(
        toggles[0].props.checked,
        false,
        'Keep recalled starts from the persisted off value',
    );
    await toggles[0].props.onChange(true);
    assert.equal(app.settings.keepRecalled, true, 'enabling Keep recalled persists true');
    assert.deepEqual(
        app.calls
            .filter((call) => call.method === 'setKeepRecalled')
            .map((call) => Array.from(call.args)),
        [[true]],
    );
    assert.equal(
        app.confirmCalls,
        0,
        'enabling does not show the destructive disable confirmation',
    );

    tree = app.render();
    toggles = app.findAll(tree, (node) => node.type.name === 'NativeToggle');
    assert.equal(
        toggles[0].props.checked,
        true,
        'controlled Toggle reflects the saved enabled value',
    );
    await toggles[0].props.onChange(false);
    assert.equal(app.settings.keepRecalled, false, 'disabling Keep recalled persists false');
    assert.deepEqual(
        app.calls
            .filter((call) => call.method === 'setKeepRecalled')
            .map((call) => Array.from(call.args)),
        [[true], [false]],
    );
    assert.equal(app.confirmCalls, 0, 'disabling does not show a confirmation popup');

    tree = app.render();
    toggles = app.findAll(tree, (node) => node.type.name === 'NativeToggle');
    assert.equal(
        toggles[0].props.checked,
        false,
        'controlled Toggle reflects the restored off value',
    );
    app.unmount();
});

test('repeated Browse activations share one pending save and open only one picker', async () => {
    const app = createHarness();
    app.render();
    await wait(10);
    const tree = app.render();
    const ringtone = app.findAll(
        tree,
        (node) =>
            node.type.name === 'NativeInput' &&
            node.props['aria-label'] === messagesForTest().ringtone,
    )[0];
    const browse = app.findAll(
        tree,
        (node) => node.type.name === 'NativeButton' && node.props.text === messagesForTest().browse,
    )[0];
    const releaseSave = app.holdNextSoundSave();

    ringtone.props.onChange({ target: { value: '/tmp/advanced-settings-double-browse.wav' } });
    const firstBrowse = browse.props.onClick();
    const secondBrowse = browse.props.onClick();
    await wait(10);
    assert.equal(
        app.calls.filter((call) => call.method === 'pickSound').length,
        0,
        'neither picker may open before the shared pending autosave completes',
    );

    releaseSave();
    await Promise.all([firstBrowse, secondBrowse]);
    assert.equal(
        app.calls.filter((call) => call.method === 'pickSound').length,
        1,
        'rapid repeated Browse activations must not open multiple native dialogs',
    );
    assert.equal(
        app.calls.filter((call) => call.method === 'saveSound' && call.args[0] === 'ringtone')
            .length,
        2,
        'the pending value and the single selected file are persisted once each',
    );
    app.unmount();
});

test('unmount during a pending Browse flush persists the edit without opening a stale picker', async () => {
    const app = createHarness();
    app.render();
    await wait(10);
    const tree = app.render();
    const ringtone = app.findAll(
        tree,
        (node) =>
            node.type.name === 'NativeInput' &&
            node.props['aria-label'] === messagesForTest().ringtone,
    )[0];
    const browse = app.findAll(
        tree,
        (node) => node.type.name === 'NativeButton' && node.props.text === messagesForTest().browse,
    )[0];
    const releaseSave = app.holdNextSoundSave();

    ringtone.props.onChange({ target: { value: '/tmp/advanced-settings-unmount-browse.wav' } });
    const browsePromise = browse.props.onClick();
    await wait(10);
    app.unmount();
    releaseSave();
    await browsePromise;

    assert.equal(
        app.settings.ringtone,
        '/tmp/advanced-settings-unmount-browse.wav',
        'unmount must not discard the pending sound edit',
    );
    assert.equal(
        app.calls.filter((call) => call.method === 'pickSound').length,
        0,
        'the native picker must not open after the Settings panel has unmounted',
    );
});

test('unmount invalidates an audio preview request that is still awaiting IPC', async () => {
    const app = createHarness();
    app.render();
    await wait(10);
    const tree = app.render();
    const preview = app.findAll(
        tree,
        (node) =>
            node.type.name === 'NativeButton' && node.props.text === messagesForTest().preview,
    )[0];
    const releasePreview = app.holdNextPreview();

    const previewPromise = preview.props.onClick();
    await wait(10);
    app.unmount();
    releasePreview();
    await previewPromise;

    assert.equal(
        app.audioPlayCount,
        0,
        'a late preview response must not start audio after unmount',
    );
    assert.equal(
        app.stateUpdatesAfterUnmount,
        0,
        'a late preview response must not update React state after unmount',
    );
});

test('editing a sound invalidates an older preview request still awaiting IPC', async () => {
    const app = createHarness();
    app.render();
    await wait(10);
    const tree = app.render();
    const ringtone = app.findAll(
        tree,
        (node) =>
            node.type.name === 'NativeInput' &&
            node.props['aria-label'] === messagesForTest().ringtone,
    )[0];
    const preview = app.findAll(
        tree,
        (node) =>
            node.type.name === 'NativeButton' && node.props.text === messagesForTest().preview,
    )[0];
    const releasePreview = app.holdNextPreview();

    const previewPromise = preview.props.onClick();
    await wait(10);
    ringtone.props.onChange({ target: { value: '/tmp/advanced-settings-new-sound.wav' } });
    releasePreview();
    await previewPromise;

    assert.equal(
        app.audioPlayCount,
        0,
        'an old preview response must not play after the sound path changes',
    );
    app.unmount();
    await wait(10);
});

test('camera and audio backend selectors autosave through the native Settings RPC', async () => {
    const app = createHarness();
    app.render();
    await wait(10);
    let tree = app.render();
    const selectors = () => app.findAll(tree, (node) => node.type.name === 'NativeSelect');
    assert.equal(
        selectors().length,
        2,
        'the upstream native Settings panel exposes two Zalo Select components backed by Popover V3',
    );
    assert.equal(selectors()[0].props.value, 'auto');
    assert.equal(selectors()[1].props.value, 'auto');
    assert.equal(
        JSON.stringify(selectors()[0].props.options.map(({ value }) => value)),
        JSON.stringify(['auto', 'v4l2', 'pipewire', 'portal']),
    );
    assert.equal(
        JSON.stringify(selectors()[1].props.options.map(({ value }) => value)),
        JSON.stringify(['auto', 'pulse', 'pipewire']),
    );
    assert.equal(
        selectors()[0].props.options[2].text,
        'PipeWire',
        'camera PipeWire remains unmarked',
    );
    assert.equal(
        selectors()[1].props.options[2].text,
        'PipeWire (thử nghiệm)',
        'audio PipeWire is explicitly marked experimental in Vietnamese',
    );
    assert.equal(
        selectors()[0].props.expandPreview,
        undefined,
        'the native Zalo preview sizes to its measured content',
    );
    assert.equal(
        selectors()[0].props.customPreviewWidth,
        undefined,
        'the test environment has no DOM to measure the shared preview width',
    );
    assert.equal(
        selectors()[0].props.size,
        'l',
        'the native preview uses Zalo’s large dropdown sizing',
    );
    assert.equal(
        JSON.stringify(selectors()[0].props.style),
        JSON.stringify({ boxSizing: 'border-box' }),
        'the native dropdown does not stretch to the full settings row',
    );
    const backendSectionContent = app.findAll(
        tree,
        (node) => node.type.name === 'NativeSectionContent',
    )[1];
    assert.equal(
        app.findAll(backendSectionContent, (node) => node.props?.className === 'setting-seperator')
            .length,
        0,
        'camera and audio backend rows have no horizontal separator between them',
    );
    const backendRows = app.findAll(
        backendSectionContent,
        (node) =>
            node.type === 'div' &&
            typeof node.props.className === 'string' &&
            node.props.className.includes('setting-section-content__item no-click') &&
            (node.props.className.endsWith(' first') || node.props.className.endsWith(' last')),
    );
    assert.equal(
        backendRows[0].props.style.paddingBottom,
        12,
        'the 40px native preview has the same bottom inset as the final backend row instead of touching the separator',
    );
    assert.equal(
        backendRows[1].props.style,
        null,
        'the final backend row keeps Zalo’s native last-row padding',
    );
    assert.equal(
        Object.hasOwn(selectors()[0].props, 'maxHeight'),
        false,
        'Zalo owns the popover menu height and positioning',
    );
    assert.equal(
        Object.hasOwn(selectors()[0].props.popoverProps, 'placement'),
        false,
        'Zalo owns popover placement',
    );
    assert.equal(
        selectors()[0].props.popoverProps.identity.name,
        'ADVANCED_SETTINGS_CAMERA_BACKEND',
    );
    assert.equal(
        selectors()[1].props.popoverProps.identity.name,
        'ADVANCED_SETTINGS_AUDIO_BACKEND',
    );
    assert.equal(
        JSON.stringify(selectors()[0].props.popoverProps.deltaPosition),
        JSON.stringify({ top: '8px', bottom: '8px' }),
        'the native Popover V3 menu has the same small gap whether it opens below or above its dropdown preview',
    );
    assert.equal(
        JSON.stringify(selectors()[1].props.popoverProps.deltaPosition),
        JSON.stringify({ top: '8px', bottom: '8px' }),
    );
    assert.equal(
        app.findAll(tree, (node) => node.type.name === 'NativeSection')[1].props.descKey,
        '',
        'the backend section does not show an autosave instruction beneath its title',
    );
    const backendInputGroups = app.findAll(
        tree,
        (node) =>
            node.type === 'div' && node.props.className === 'zl-group-input zl-group-input__lg',
    );
    assert.equal(
        backendInputGroups.length,
        4,
        'only the four sound/delay text and number fields use Zalo Input wrappers; Dropdown owns its own UI',
    );

    selectors()[0].props.onChange('pipewire');
    await wait(450);
    assert.equal(
        app.settings.cameraBackend,
        'pipewire',
        'camera backend is persisted automatically after the debounce',
    );
    assert.equal(
        app.settings.audioBackend,
        'auto',
        'saving camera preference preserves the current audio preference',
    );

    tree = app.render();
    selectors()[1].props.onChange('pulse');
    await wait(450);
    assert.equal(
        app.settings.cameraBackend,
        'pipewire',
        'saving audio preference preserves the camera preference',
    );
    assert.equal(
        app.settings.audioBackend,
        'pulse',
        'audio backend is persisted automatically after the debounce',
    );
    const saves = app.calls.filter((call) => call.method === 'saveDeviceBackends');
    assert.equal(
        JSON.stringify(saves.map((call) => call.args)),
        JSON.stringify([
            ['pipewire', 'auto'],
            ['pipewire', 'pulse'],
        ]),
        'each autosave writes both validated preferences as one consistent snapshot',
    );
    app.unmount();
});

function messagesForTest() {
    const messages = require('../plugins/advanced-settings/locale.json').messages;
    return Object.fromEntries(
        ['reset', 'browse', 'preview', 'ringtone'].map((key) => [
            key,
            messages['advanced-settings.' + key].vi,
        ]),
    );
}
