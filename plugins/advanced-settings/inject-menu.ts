// @ts-nocheck
(function () {
    'use strict';
    if (window.__zaloAdvancedMenuInstalled) return;
    window.__zaloAdvancedMenuInstalled = true;

    const messages = window.__zaloAdvancedSettingsMessages || {};
    const userscriptMessages = window.__zaloAdvancedSettingsMessages || {};
    let locale = (window.ZaloLanguage && window.ZaloLanguage.getLocale()) || 'vi';
    let unregisterLanguagePlugin = null;
    let rpcId = 0;
    let rpcQueue = Promise.resolve();
    let previewAudio = null;
    let previewAudioCleanup = null;
    let activePreviewId = null;
    let previewGeneration = 0;
    const pending = Object.create(null);
    const rpcRequests = Object.create(null);
    const native = {
        Button: null,
        Input: null,
        Toggle: null,
        Select: null,
        Header: null,
        Scrollbar: null,
        StackPage: null,
        NavigationContext: null,
        Section: null,
        SectionContent: null,
        ConfirmManagerV2: null,
    };
    const USERSCRIPTS_PAGE_ID = 'advanced-settings-userscripts-manager';
    const CONFIRM_WINDOW_ID = '1';
    const CONFIRM_MODAL_NAME = 'confirm_modal';
    let confirmCloseListenerManager = null;
    let pendingConfirmation = null;
    let publishNativeState = null;
    let publishPreviewState = null;
    let registryObserver = null;
    const localeSubscribers = new Set();
    const languageFlow = {
        getLocale: () => locale,
        subscribe(callback) {
            localeSubscribers.add(callback);
            return () => localeSubscribers.delete(callback);
        },
    };
    window.ZaloAdvancedSettingsLanguage = languageFlow;
    window.__zaloAdvancedSetLocale = (nextLocale, metadata = {}) => {
        if (nextLocale !== 'vi' && nextLocale !== 'en') return false;
        locale = nextLocale;
        const detail = { locale, ...metadata };
        window.dispatchEvent(new CustomEvent('zalo-advanced-settings:locale-change', { detail }));
        for (const callback of localeSubscribers) {
            try {
                callback(detail);
            } catch (error) {
                console.warn('[advanced-settings] Locale subscriber failed:', error);
            }
        }
        const registry = window.ZaloPluginRegistry;
        if (registry && typeof registry.updateSlot === 'function')
            registry.updateSlot('settings-menu', 'advanced-settings', {
                title: translate('menu.open'),
            });
        return true;
    };

    const translate = (key, selectedLocale = locale) => {
        const core = window.ZaloLanguage;
        if (core && typeof core.translate === 'function')
            return core.translate('advanced-settings', key, selectedLocale);
        const item = messages['advanced-settings.' + key];
        return (item && item[selectedLocale]) || key;
    };
    const translateUserscripts = (key) => {
        const item = userscriptMessages['userscripts.' + key];
        return (item && item[locale]) || key;
    };

    function rpc(method, ...args) {
        const task = rpcQueue.then(
            () =>
                new Promise((resolve, reject) => {
                    const id = String(++rpcId);
                    // A native file chooser can stay open while the user navigates folders;
                    // timing it out would orphan the dialog and discard its eventual result.
                    const timeout =
                        method === 'pickSound' || method === 'userscripts:import-file'
                            ? null
                            : setTimeout(() => {
                                  delete pending[id];
                                  delete rpcRequests[id];
                                  reject(new Error('Advanced Settings request timed out'));
                              }, 15000);
                    pending[id] = (response) => {
                        if (timeout !== null) clearTimeout(timeout);
                        delete pending[id];
                        if (response.error)
                            reject(
                                Object.assign(
                                    new Error(response.error.message || 'Request failed'),
                                    { code: response.error.code },
                                ),
                            );
                        else resolve(response.result);
                    };
                    rpcRequests[id] = { id, method, args };
                    const previous = document.title;
                    // Keep the title-change signal tiny. Chromium can truncate very long
                    // document titles, which silently dropped large userscript save payloads.
                    document.title = 'LINUX_ADVANCED_SETTINGS_RPC:' + id;
                    setTimeout(() => {
                        if (document.title.startsWith('LINUX_ADVANCED_SETTINGS_RPC:'))
                            document.title = previous;
                    }, 80);
                }),
        );
        rpcQueue = task.catch(() => {});
        return task;
    }
    window.__zaloAdvancedTakeRequest = (id) => {
        const request = rpcRequests[id];
        delete rpcRequests[id];
        return request || null;
    };
    window.__zaloAdvancedReceive = (response) => {
        if (response && typeof response.id === 'string' && pending[response.id])
            pending[response.id](response);
    };
    window.__zaloAdvancedShowPanel = () => {};
    window.__zaloAdvancedHidePanel = () => {
        stopPreview();
    };

    function stopPreview() {
        // Invalidate preview requests that have not returned from IPC yet.
        previewGeneration += 1;
        releasePreviewAudio();
        activePreviewId = null;
        if (publishPreviewState) publishPreviewState('');
    }

    function releasePreviewAudio() {
        const cleanup = previewAudioCleanup;
        const audio = previewAudio;
        previewAudio = null;
        previewAudioCleanup = null;
        if (cleanup) cleanup();
        else if (audio) audio.pause();
    }

    function componentSource(component) {
        const parts = [];
        const visited = new Set();
        const pending = [component];
        while (pending.length) {
            const part = pending.pop();
            if (!part || visited.has(part)) continue;
            visited.add(part);
            if (typeof part === 'function') {
                parts.push(part);
                // React class components keep their implementation on prototype.render;
                // inspecting only the constructor misses the actual render contract.
                if (part.prototype && typeof part.prototype.render === 'function')
                    pending.push(part.prototype.render);
            }
            if (typeof part === 'object' || typeof part === 'function') {
                // React.memo and React.forwardRef expose the wrapped component through
                // .type/.render. Traverse those wrappers as well as class render methods.
                if (part.render) pending.push(part.render);
                if (part.type) pending.push(part.type);
            }
        }
        return parts
            .map((part) => {
                try {
                    return Function.prototype.toString.call(part);
                } catch (_) {
                    return '';
                }
            })
            .join(' ');
    }

    function matchesModuleCandidate(spec, candidate) {
        if (!candidate) return false;
        if (spec.match(candidate)) return true;
        if (typeof candidate !== 'object') return false;
        let keys;
        try {
            keys = Object.keys(candidate);
        } catch (_) {
            return false;
        }
        for (const key of keys) {
            let component;
            try {
                component = candidate[key];
            } catch (_) {
                continue;
            }
            if (spec.match(component)) return true;
        }
        return false;
    }

    function normalizeDelay(value) {
        return String(Math.round(Math.max(0, Math.min(10000, Number(value) || 0))));
    }

    function setNativeInputPlaceholder(element, value) {
        if (element) element.placeholder = value;
    }

    function publishNative() {
        window.ZaloAdvancedSettingsNative = { ...native };
        if (publishNativeState) Promise.resolve().then(() => publishNativeState({ ...native }));
    }

    function registerConfirmCloseListener(manager) {
        if (confirmCloseListenerManager === manager) return true;
        if (!manager || typeof manager.on !== 'function') return false;
        try {
            // ConfirmManagerV2's React host only renders the shared `confirm_modal`
            // identity. Observe its beforeClose event instead of replacing the
            // host's trigger (subscribeTriggers is a single-listener slot per name).
            manager.on(
                'beforeClose',
                { windowId: CONFIRM_WINDOW_ID, name: CONFIRM_MODAL_NAME },
                () => {
                    const finish = pendingConfirmation;
                    if (finish) finish(false, false);
                },
            );
            confirmCloseListenerManager = manager;
            return true;
        } catch (error) {
            console.warn('[advanced-settings] Cannot observe native confirmation close:', error);
            return false;
        }
    }

    function registerNativeConfirmManager(registry) {
        if (!registry || typeof registry.registerModuleHook !== 'function') return false;
        try {
            return registry.registerModuleHook({
                id: 'advanced-settings-zalo-confirm-manager',
                match: (_moduleId, exports) =>
                    !!(
                        exports &&
                        exports.ConfirmManagerV2 &&
                        typeof exports.ConfirmManagerV2.openConfirm === 'function' &&
                        typeof exports.ConfirmManagerV2.on === 'function'
                    ),
                transform(module) {
                    const manager = module.exports && module.exports.ConfirmManagerV2;
                    if (
                        !manager ||
                        typeof manager.openConfirm !== 'function' ||
                        native.ConfirmManagerV2
                    )
                        return;
                    if (!registerConfirmCloseListener(manager)) return;
                    native.ConfirmManagerV2 = manager;
                    publishNative();
                },
            });
        } catch (error) {
            console.warn('[advanced-settings] Cannot register native ConfirmManagerV2:', error);
            return false;
        }
    }

    function registerNativeComponents() {
        const registry = window.ZaloPluginRegistry;
        if (!registry) return false;
        registerNativeConfirmManager(registry);
        if (typeof registry.registerComponent !== 'function') return false;
        const registrations = [
            {
                id: 'advanced-settings-zalo-input',
                key: 'Input',
                match: (component) => {
                    const source = componentSource(component);
                    return (
                        source.includes('data-translate-placeholder') &&
                        source.includes('textKey') &&
                        source.includes('trailerText') &&
                        source.includes('inputRef') &&
                        source.includes('placeholder:')
                    );
                },
            },
            {
                id: 'advanced-settings-zalo-button',
                key: 'Button',
                match: (component) => {
                    const source = componentSource(component);
                    return (
                        source.includes('z--btn--v2') &&
                        source.includes('postIcon') &&
                        source.includes('textArguments') &&
                        source.includes('icon-only') &&
                        source.includes('loading') &&
                        source.includes('onMouseDown')
                    );
                },
            },
            {
                id: 'advanced-settings-zalo-toggle',
                key: 'Toggle',
                match: (component) => {
                    const source = componentSource(component);
                    return (
                        source.includes('z-toggle z-toggle') &&
                        source.includes('toggle-checked') &&
                        source.includes('toggle-unchecked') &&
                        source.includes('preventToggleFromState')
                    );
                },
            },
            {
                id: 'advanced-settings-zalo-menu-select',
                key: 'Select',
                match: (component) => {
                    const source = componentSource(component);
                    return (
                        source.includes('z-dropdown-preview') &&
                        source.includes('popoverProps') &&
                        source.includes('autoJumpToActive') &&
                        source.includes('onClickPreview') &&
                        source.includes('options') &&
                        source.includes('checked')
                    );
                },
            },
            {
                id: 'advanced-settings-zalo-settings-header',
                key: 'Header',
                match: (component) => {
                    const source = componentSource(component);
                    return (
                        source.includes('setting-menu__header') &&
                        source.includes('activeTitle') &&
                        source.includes('onDefaultBack') &&
                        source.includes('onDefaultClose') &&
                        source.includes('compact')
                    );
                },
            },
            {
                id: 'advanced-settings-zalo-scrollbar',
                key: 'Scrollbar',
                match: (component) => {
                    const source = componentSource(component);
                    return (
                        source.includes('renderThumbVertical') &&
                        source.includes('renderTrackVertical') &&
                        source.includes('noHScroll') &&
                        source.includes('dom_v2') &&
                        source.includes('getScrollTop')
                    );
                },
            },
            {
                id: 'advanced-settings-zalo-stack-page',
                key: 'StackPage',
                match: (component) => {
                    const source = componentSource(component);
                    return (
                        source.includes('stack-page') &&
                        source.includes('pageId') &&
                        source.includes('ResizeObserver') &&
                        source.includes('noHScroll') &&
                        source.includes('dom_v2') &&
                        source.includes('autoHide')
                    );
                },
            },
            {
                id: 'advanced-settings-zalo-settings-section',
                key: 'Section',
                match: (component) => {
                    const source = componentSource(component);
                    const sectionContent = component && component.SectionContent;
                    const hasSectionContent =
                        typeof sectionContent === 'function'
                            ? componentSource(sectionContent).includes('setting-section-content')
                            : source.includes('.SectionContent=') &&
                              source.includes('setting-section-content');
                    return (
                        source.includes('setting-section-label') &&
                        source.includes('setting-section-desc') &&
                        source.includes('setting-section') &&
                        hasSectionContent
                    );
                },
            },
        ];
        let registered = false;
        for (const spec of registrations) {
            if (native[spec.key]) continue;
            try {
                const added = registry.registerComponent({
                    id: spec.id,
                    // The registry calls moduleMatch with either a webpack factory
                    // (while discovering not-yet-loaded modules) or its exports (for
                    // cached/already-executed modules). Match the component's behavior,
                    // never its randomized webpack ID.
                    moduleMatch: (_moduleId, candidate) => matchesModuleCandidate(spec, candidate),
                    match: spec.match,
                    wrap(component, { exports } = {}) {
                        if (
                            spec.key === 'Section' &&
                            typeof component.SectionContent !== 'function'
                        )
                            return component;
                        if (!native[spec.key]) {
                            native[spec.key] = component;
                            if (spec.key === 'StackPage' && exports && exports.b)
                                native.NavigationContext = exports.b;
                            if (spec.key === 'Section') {
                                native.SectionContent = component.SectionContent;
                            }
                            publishNative();
                        }
                        return component;
                    },
                });
                registered = registered || added;
            } catch (error) {
                console.warn('[advanced-settings] Cannot register native ' + spec.key + ':', error);
            }
        }
        const existing = window.ZaloAdvancedSettingsNative;
        if (existing) {
            for (const key of Object.keys(native))
                if (!native[key] && existing[key]) native[key] = existing[key];
            publishNative();
        }
        return registered;
    }

    function AdvancedSettingsPanel({ React }) {
        const [components, setComponents] = React.useState({ ...native });
        const [settings, setSettings] = React.useState(null);
        const [, setLocaleRevision] = React.useState(0);
        const [previewing, setPreviewing] = React.useState('');
        const [statuses, setStatuses] = React.useState({});
        const [pending, setPending] = React.useState({});
        const [enabledUserscriptsCount, setEnabledUserscriptsCount] = React.useState(null);
        const [loadError, setLoadError] = React.useState('');
        const userscriptsManagerType = React.useRef(null);
        const saveTimers = React.useRef({});
        const scheduledSaves = React.useRef({});
        const savePromises = React.useRef({});
        const saveVersions = React.useRef({});
        const operationLocks = React.useRef({});
        const mounted = React.useRef(false);
        const tr = (key) => translate(key, locale);
        const setStatus = (key, messageKey, error = false) => {
            if (mounted.current)
                setStatuses((old) => ({ ...old, [key]: { messageKey: messageKey || '', error } }));
        };
        const setBusy = (key, busy) => {
            if (mounted.current) setPending((old) => ({ ...old, [key]: busy }));
        };

        React.useEffect(() => {
            mounted.current = true;
            publishNativeState = setComponents;
            publishPreviewState = setPreviewing;
            setComponents({ ...native });
            const unsubscribeLocale = languageFlow.subscribe(() =>
                setLocaleRevision((revision) => revision + 1),
            );
            let active = true;
            rpc('get')
                .then((value) => {
                    if (active) setSettings(value);
                })
                .catch((error) => {
                    if (active) setLoadError(error.message);
                });
            return () => {
                active = false;
                mounted.current = false;
                unsubscribeLocale();
                publishNativeState = null;
                publishPreviewState = null;
                for (const [key, save] of Object.entries(scheduledSaves.current)) {
                    clearTimeout(saveTimers.current[key]);
                    delete saveTimers.current[key];
                    delete scheduledSaves.current[key];
                    runScheduledSave(key, save);
                }
                stopPreview();
            };
        }, []);

        const create = React.createElement;
        const {
            Button,
            Input,
            Toggle,
            Select,
            Header,
            Scrollbar,
            StackPage,
            Section,
            SectionContent,
        } = components;
        const navigationContextFallback = React.useRef(null);
        if (!navigationContextFallback.current)
            navigationContextFallback.current = React.createContext({
                currentPage: 'advanced-settings',
                backable: false,
                goTo() {},
                back() {},
            });
        const navigation = React.useContext(
            components.NavigationContext || navigationContextFallback.current,
        );
        const navigationRef = React.useRef(navigation);
        navigationRef.current = navigation;
        const renderPage = (
            children,
            pageId = 'advanced-settings',
            title = tr('soundTitle'),
            keepMounted = false,
        ) => {
            // Native Settings places its page Header inside setting--bottom, which
            // is itself the first child of StackPage's Scrollbar viewport. StackPage
            // measures that exact node (children[0].children[0].children[0]) when
            // dynamic-height mode is enabled; keeping Header beside the body makes
            // it observe only the Header's spacer instead of the page content.
            const content = create(
                'div',
                { className: 'setting--bottom' },
                Header
                    ? create(Header, {
                          titleTextKey: title,
                          noSticky: true,
                          onBack:
                              pageId === 'advanced-settings'
                                  ? undefined
                                  : () => navigationRef.current.back(),
                      })
                    : null,
                children,
            );
            return StackPage
                ? create(
                      StackPage,
                      {
                          pageId,
                          noFirstInAnimation: pageId === 'advanced-settings',
                          unmountOnExit: !keepMounted,
                      },
                      content,
                  )
                : content;
        };
        if (
            !Input ||
            !Button ||
            !Toggle ||
            !Select ||
            !Header ||
            !Scrollbar ||
            !StackPage ||
            !components.NavigationContext ||
            !Section ||
            !SectionContent
        )
            return renderPage(tr('nativeComponentsUnavailable'));
        if (loadError) return renderPage(tr('errorGeneric'));
        if (!settings) return renderPage(tr('loading'));

        const flexRow = (gap = 8) => ({ display: 'flex', alignItems: 'center', gap });
        const flexible = { flex: '1 1 auto', minWidth: 0 };
        const action = (
            label,
            onClick,
            size = 'medium',
            disabled = false,
            loading = false,
            type = 'neutral',
        ) =>
            create(Button, {
                text: label,
                onClick,
                size,
                type,
                format: 'rounded',
                disabled,
                loading,
            });
        const input = (key, type, value, onChange, onBlur, disabled = false) =>
            create(
                'div',
                {
                    className: 'zl-group-input zl-group-input__lg',
                    style: { width: '100%', minWidth: 0 },
                },
                create(Input, {
                    textKey: '',
                    type,
                    value: value == null ? '' : String(value),
                    onChange,
                    onBlur,
                    disabled,
                    className: 'zl-input' + (statuses[key]?.error ? ' ip-error' : ''),
                    autoComplete: 'off',
                    inputRef:
                        key === 'ringtone' || key === 'ringback'
                            ? (element) => setNativeInputPlaceholder(element, tr('defaultZalo'))
                            : undefined,
                    'aria-label': tr(key),
                }),
            );
        const status = (key) => {
            const item = statuses[key];
            return item && item.error && item.messageKey
                ? create(
                      'span',
                      {
                          className: 'setting-section-content__description text-error',
                          role: 'alert',
                      },
                      tr(item.messageKey),
                  )
                : null;
        };
        const row = (
            label,
            control,
            statusKey,
            edge = 'single',
            description = '',
            footnote = '',
            style = null,
        ) =>
            create(
                'div',
                {
                    className:
                        'setting-section-content__item no-click flx flx-al-c flx-sp-btw ' + edge,
                    style,
                },
                create(
                    React.Fragment,
                    null,
                    create(
                        'div',
                        { className: 'flx flx-col' },
                        create('span', null, label),
                        description
                            ? create(
                                  'span',
                                  { className: 'setting-section-content__description' },
                                  description,
                              )
                            : null,
                        footnote
                            ? create(
                                  'span',
                                  { className: 'setting-section-content__description' },
                                  footnote,
                              )
                            : null,
                        statusKey ? status(statusKey) : null,
                    ),
                    control,
                ),
            );
        const section = (
            title,
            children,
            description = '',
            isFirstSection = false,
            descriptionNote = '',
        ) =>
            create(
                Section,
                {
                    titleKey: title,
                    descKey: description,
                    isFirstSection,
                },
                create(
                    React.Fragment,
                    null,
                    descriptionNote
                        ? create(
                              'div',
                              { className: 'setting-section-desc' },
                              create(
                                  'span',
                                  {
                                      'data-translate-inner': descriptionNote,
                                  },
                                  descriptionNote,
                              ),
                          )
                        : null,
                    create(SectionContent, null, children),
                ),
            );

        const UserscriptsManager = ({ onScriptsChange }) => {
            const [scripts, setScripts] = React.useState([]);
            const [editorPages, setEditorPages] = React.useState([]);
            const [pendingNavigation, setPendingNavigation] = React.useState(null);
            const [query, setQuery] = React.useState('');
            const [message, setMessage] = React.useState('');
            const [error, setError] = React.useState(false);
            const [busy, setBusy] = React.useState(false);
            const mounted = React.useRef(false);
            const busyRef = React.useRef(false);
            const scriptsRef = React.useRef([]);
            const messageTimer = React.useRef(null);
            const draftSequence = React.useRef(0);
            const editorType = React.useRef(null);
            const editorPageIds = React.useRef(new Map());
            const readMetadataName = (source) => {
                const block = String(source).match(
                    /\/\/\s*==UserScript==([\s\S]*?)\/\/\s*==\/UserScript==/i,
                );
                if (!block) return null;
                const match = block[1].match(/^[\t ]*\/\/[\t ]*@name(?:[\t ]+(.+?))?[\t ]*$/im);
                return match ? String(match[1] || '').trim() : '';
            };
            const writeMetadataName = (source, value) => {
                const code = String(source);
                const name = String(value);
                const block = /\/\/\s*==UserScript==([\s\S]*?)\/\/\s*==\/UserScript==/i;
                if (!block.test(code))
                    return (
                        '// ==UserScript==\n// @name         ' +
                        name +
                        '\n// ==/UserScript==\n\n' +
                        code
                    );
                const nameLine = /^([\t ]*\/\/[\t ]*@name[\t ]*).*$/im;
                if (nameLine.test(code))
                    return code.replace(nameLine, (_line, prefix) => prefix + name);
                return code.replace(block, (metadata) =>
                    metadata.replace(
                        /(\/\/\s*==UserScript==[^\r\n]*)(\r?\n)/i,
                        (_line, marker, newline) =>
                            marker + newline + '// @name         ' + name + newline,
                    ),
                );
            };
            const starter = () =>
                '// ==UserScript==\n' +
                '// @name         ' +
                translateUserscripts('defaultScriptName') +
                '\n' +
                '// @namespace    zalo-for-linux\n// @version      1.0.0\n' +
                '// @description  Describe what this script does\n' +
                '// @match        https://chat.zalo.me/*\n// @run-at       document-idle\n' +
                "// ==/UserScript==\n\n(function () {\n  'use strict';\n\n" +
                "  console.log('Hello from Zalo userscript');\n})();\n";
            const notify = (value, failed = false) => {
                clearTimeout(messageTimer.current);
                setMessage(value);
                setError(failed);
                if (value)
                    messageTimer.current = setTimeout(() => {
                        if (mounted.current) {
                            setMessage('');
                            setError(false);
                        }
                    }, 2600);
            };
            const publishScripts = (next) => {
                scriptsRef.current = next;
                setScripts(next);
                onScriptsChange(next.filter((item) => item.enabled).length);
            };
            const fail = (reason) => {
                const key = reason && (reason.code || reason.message);
                const mapped = {
                    USERSCRIPTS_EMPTY_SCRIPT: 'errorEmpty',
                    USERSCRIPTS_SCRIPT_TOO_LARGE: 'errorTooLarge',
                    USERSCRIPTS_NAME_TOO_LONG: 'errorNameTooLong',
                    USERSCRIPTS_SCRIPT_NOT_FOUND: 'errorNotFound',
                }[key];
                notify(
                    mapped ? translateUserscripts(mapped) : String(reason.message || reason),
                    true,
                );
            };
            const refresh = async () => {
                const result = await rpc('userscripts:list');
                if (!mounted.current) return;
                publishScripts(result);
                setEditorPages((old) =>
                    old.map((page) => {
                        if (!page.script) return page;
                        const current = result.find((item) => item.id === page.script.id);
                        return current ? { ...page, script: current } : page;
                    }),
                );
            };
            React.useEffect(() => {
                mounted.current = true;
                refresh().catch((reason) => {
                    if (mounted.current) fail(reason);
                });
                return () => {
                    mounted.current = false;
                    clearTimeout(messageTimer.current);
                };
            }, []);
            React.useEffect(() => {
                if (
                    !pendingNavigation ||
                    !editorPages.some((page) => page.pageId === pendingNavigation)
                )
                    return;
                navigationRef.current.goTo(pendingNavigation);
                setPendingNavigation(null);
            }, [pendingNavigation, editorPages]);
            const beginOperation = () => {
                if (busyRef.current) return false;
                busyRef.current = true;
                setBusy(true);
                return true;
            };
            const endOperation = () => {
                busyRef.current = false;
                if (mounted.current) setBusy(false);
            };
            const openPage = (script) => {
                const existingId = editorPageIds.current.get(script.id);
                if (existingId) {
                    navigationRef.current.goTo(existingId);
                    return;
                }
                const pageId = USERSCRIPTS_PAGE_ID + '-script-' + script.id;
                editorPageIds.current.set(script.id, pageId);
                setEditorPages((old) => [...old, { pageId, script, draft: null }]);
                setPendingNavigation(pageId);
            };
            const createScript = (source, suggestedName) => {
                const pageId = USERSCRIPTS_PAGE_ID + '-new-' + ++draftSequence.current;
                setEditorPages((old) => [
                    ...old,
                    {
                        pageId,
                        script: null,
                        draft: {
                            name:
                                suggestedName ||
                                (source == null ? translateUserscripts('defaultScriptName') : ''),
                            enabled: true,
                            code: source == null ? starter() : source,
                        },
                    },
                ]);
                setPendingNavigation(pageId);
                notify('');
            };
            const importScript = async () => {
                if (!beginOperation()) return;
                try {
                    const imported = await rpc('userscripts:import-file');
                    if (mounted.current && imported)
                        createScript(imported.code, imported.suggestedName);
                } catch (reason) {
                    if (mounted.current) fail(reason);
                } finally {
                    endOperation();
                }
            };
            const updatePage = (pageId, updated) => {
                editorPageIds.current.set(updated.id, pageId);
                const current = scriptsRef.current;
                const next = current.some((item) => item.id === updated.id)
                    ? current.map((item) => (item.id === updated.id ? updated : item))
                    : [updated, ...current];
                publishScripts(next);
                setEditorPages((old) =>
                    old.map((page) =>
                        page.pageId === pageId ? { ...page, script: updated, draft: null } : page,
                    ),
                );
            };
            const removePage = (pageId, scriptId) => {
                editorPageIds.current.delete(scriptId);
                const next = scriptsRef.current.filter((item) => item.id !== scriptId);
                publishScripts(next);
                setEditorPages((old) => old.filter((page) => page.pageId !== pageId));
                navigationRef.current.back();
                notify('');
            };
            const ScriptEditor = ({ page }) => {
                const initial = page.script || page.draft || { name: '', enabled: true, code: '' };
                const initialMetadataName = readMetadataName(initial.code);
                const [name, setName] = React.useState(
                    initialMetadataName === null ? initial.name : initialMetadataName,
                );
                const [enabled, setEnabled] = React.useState(initial.enabled);
                const [code, setCode] = React.useState(initial.code);
                const [editorScrollTop, setEditorScrollTop] = React.useState(0);
                const [editorLineStyle, setEditorLineStyle] = React.useState({});
                const [editorLineRows, setEditorLineRows] = React.useState([]);
                const [editorBusy, setEditorBusy] = React.useState(false);
                const [editorMessage, setEditorMessage] = React.useState('');
                const [editorError, setEditorError] = React.useState(false);
                const editorBusyRef = React.useRef(false);
                const editorMounted = React.useRef(false);
                const codeInputRef = React.useRef(null);
                const editorLineStyleRef = React.useRef({});
                const editorLineRowsRef = React.useRef([]);
                const measureEditorLines = (element, source = element && element.value) => {
                    if (!element || !element.ownerDocument || !element.ownerDocument.body) return;
                    const view = element.ownerDocument.defaultView;
                    if (!view || typeof view.getComputedStyle !== 'function') return;
                    const computed = view.getComputedStyle(element);
                    const lineHeight =
                        parseFloat(computed.lineHeight) ||
                        (parseFloat(computed.fontSize) || 14) * 1.2;
                    const contentWidth = Math.max(
                        1,
                        element.clientWidth -
                            (parseFloat(computed.paddingLeft) || 0) -
                            (parseFloat(computed.paddingRight) || 0),
                    );
                    const mirror = element.ownerDocument.createElement('div');
                    Object.assign(mirror.style, {
                        position: 'fixed',
                        left: '-100000px',
                        top: '0',
                        visibility: 'hidden',
                        pointerEvents: 'none',
                        boxSizing: 'content-box',
                        width: contentWidth + 'px',
                        padding: '0',
                        border: '0',
                        margin: '0',
                        whiteSpace: computed.whiteSpace || 'pre-wrap',
                        overflowWrap: computed.overflowWrap || 'break-word',
                        wordBreak: computed.wordBreak || 'normal',
                        font: computed.font,
                        fontFamily: computed.fontFamily,
                        fontSize: computed.fontSize,
                        fontWeight: computed.fontWeight,
                        fontStyle: computed.fontStyle,
                        lineHeight: lineHeight + 'px',
                        letterSpacing: computed.letterSpacing,
                        wordSpacing: computed.wordSpacing,
                        textIndent: computed.textIndent,
                        textTransform: computed.textTransform,
                        textRendering: computed.textRendering,
                        direction: computed.direction,
                        hyphens: computed.hyphens,
                        fontKerning: computed.fontKerning,
                        fontVariant: computed.fontVariant,
                        fontFeatureSettings: computed.fontFeatureSettings,
                        fontVariationSettings: computed.fontVariationSettings,
                        tabSize: computed.tabSize || '8',
                    });
                    element.ownerDocument.body.appendChild(mirror);
                    const lines = String(source).split(/\r\n|\r|\n/);
                    const lineNodes = lines.map((line) => {
                        const node = element.ownerDocument.createElement('div');
                        node.textContent = line || '\u200b';
                        mirror.appendChild(node);
                        return node;
                    });
                    // Batch all DOM writes before reading layout. Mutating the mirror and
                    // forcing layout once per source line made Create/key presses scale
                    // into repeated synchronous reflows for large userscripts.
                    const rows = lineNodes.map((node) =>
                        Math.max(1, Math.round(node.getBoundingClientRect().height / lineHeight)),
                    );
                    mirror.remove();
                    if (
                        rows.length !== editorLineRowsRef.current.length ||
                        rows.some((count, index) => count !== editorLineRowsRef.current[index])
                    ) {
                        editorLineRowsRef.current = rows;
                        setEditorLineRows(rows);
                    }
                };
                const attachCodeInput = (element) => {
                    const previous = codeInputRef.current;
                    if (previous && previous !== element) {
                        previous.removeEventListener('scroll', previous.__userscriptsLineScroll);
                        if (previous.__userscriptsLineResize)
                            previous.__userscriptsLineResize.disconnect();
                    }
                    codeInputRef.current = element;
                    if (!element) return;
                    const view = element.ownerDocument && element.ownerDocument.defaultView;
                    if (view && typeof view.getComputedStyle === 'function') {
                        const computed = view.getComputedStyle(element);
                        const nextStyle = {
                            lineHeight:
                                computed.lineHeight === 'normal'
                                    ? (parseFloat(computed.fontSize) || 14) * 1.2 + 'px'
                                    : computed.lineHeight,
                        };
                        if (
                            Object.keys(nextStyle).some(
                                (key) => nextStyle[key] !== editorLineStyleRef.current[key],
                            )
                        ) {
                            editorLineStyleRef.current = nextStyle;
                            setEditorLineStyle(nextStyle);
                        }
                    }
                    if (!element.__userscriptsLineScroll) {
                        element.__userscriptsLineScroll = () =>
                            setEditorScrollTop(element.scrollTop || 0);
                        element.addEventListener('scroll', element.__userscriptsLineScroll, {
                            passive: true,
                        });
                    }
                    measureEditorLines(element, element.value);
                    if (
                        !element.__userscriptsLineResize &&
                        view &&
                        typeof view.ResizeObserver === 'function'
                    ) {
                        let observedWidth = element.getBoundingClientRect().width;
                        element.__userscriptsLineResize = new view.ResizeObserver((entries) => {
                            const width =
                                entries[0] &&
                                entries[0].contentRect &&
                                entries[0].contentRect.width;
                            if (width && width !== observedWidth) {
                                observedWidth = width;
                                measureEditorLines(element, element.value);
                            }
                        });
                        element.__userscriptsLineResize.observe(element);
                    }
                };
                const attachCodeInputRef = React.useRef(null);
                if (!attachCodeInputRef.current) attachCodeInputRef.current = attachCodeInput;
                const confirmationResolve = React.useRef(null);
                const currentPage = navigationRef.current && navigationRef.current.currentPage;
                const closePendingConfirmation = () => {
                    const resolveConfirmation = confirmationResolve.current;
                    if (!resolveConfirmation) return;
                    resolveConfirmation(false, true);
                };
                React.useEffect(() => {
                    editorMounted.current = currentPage === page.pageId;
                    if (!editorMounted.current)
                        return () => {
                            editorMounted.current = false;
                        };
                    return () => {
                        editorMounted.current = false;
                        closePendingConfirmation();
                    };
                }, [currentPage, page.pageId]);
                const editorNotify = (value, failed = false) => {
                    setEditorMessage(value);
                    setEditorError(failed);
                };
                const editorFail = (reason) => {
                    const key = reason && (reason.code || reason.message);
                    const mapped = {
                        USERSCRIPTS_EMPTY_SCRIPT: 'errorEmpty',
                        USERSCRIPTS_SCRIPT_TOO_LARGE: 'errorTooLarge',
                        USERSCRIPTS_NAME_TOO_LONG: 'errorNameTooLong',
                        USERSCRIPTS_SCRIPT_NOT_FOUND: 'errorNotFound',
                    }[key];
                    editorNotify(
                        mapped ? translateUserscripts(mapped) : String(reason.message || reason),
                        true,
                    );
                };
                const beginEditorOperation = () => {
                    if (editorBusyRef.current) return false;
                    editorBusyRef.current = true;
                    setEditorBusy(true);
                    return true;
                };
                const endEditorOperation = () => {
                    editorBusyRef.current = false;
                    if (mounted.current) setEditorBusy(false);
                };
                const save = async () => {
                    if (!beginEditorOperation()) return;
                    const savedName =
                        name.trim() || translateUserscripts('managerScriptNamePlaceholder');
                    const savedCode = writeMetadataName(code, savedName);
                    try {
                        const saved = await rpc('userscripts:save', {
                            id: page.script && page.script.id,
                            name: savedName,
                            enabled,
                            code: savedCode,
                        });
                        if (!mounted.current) return;
                        setName(saved.name);
                        setCode(savedCode);
                        updatePage(page.pageId, { ...saved, code: savedCode });
                        editorNotify('');
                        if (navigationRef.current.currentPage === page.pageId)
                            navigationRef.current.back();
                    } catch (reason) {
                        if (mounted.current) editorFail(reason);
                    } finally {
                        endEditorOperation();
                    }
                };
                const toggle = async (next) => {
                    if (!page.script) {
                        setEnabled(next);
                        return;
                    }
                    if (!beginEditorOperation()) return;
                    const previous = enabled;
                    setEnabled(next);
                    try {
                        const updated = await rpc('userscripts:toggle', page.script.id, next);
                        if (!mounted.current) return;
                        updatePage(page.pageId, updated);
                        editorNotify('');
                    } catch (reason) {
                        if (mounted.current) {
                            setEnabled(previous);
                            editorFail(reason);
                        }
                    } finally {
                        endEditorOperation();
                    }
                };
                const remove = async () => {
                    if (
                        !page.script ||
                        !mounted.current ||
                        !editorMounted.current ||
                        navigationRef.current.currentPage !== page.pageId ||
                        !beginEditorOperation()
                    )
                        return;
                    const manager = native.ConfirmManagerV2;
                    if (
                        !manager ||
                        typeof manager.isVisible !== 'function' ||
                        typeof manager.openConfirm !== 'function' ||
                        typeof manager.on !== 'function' ||
                        typeof manager.closeConfirm !== 'function'
                    ) {
                        editorNotify(translateUserscripts('errorConfirmUnavailable'), true);
                        endEditorOperation();
                        return;
                    }
                    try {
                        const confirmed = await new Promise((resolve) => {
                            let settled = false;
                            const confirmation = {
                                windowId: CONFIRM_WINDOW_ID,
                                // Zalo's React confirmation host renders this exact shared identity.
                                name: CONFIRM_MODAL_NAME,
                            };
                            const finish = (accepted, closeModal = false) => {
                                if (settled) return;
                                settled = true;
                                if (pendingConfirmation === finish) pendingConfirmation = null;
                                if (confirmationResolve.current === finish)
                                    confirmationResolve.current = null;
                                if (closeModal) {
                                    try {
                                        if (manager.isVisible(confirmation))
                                            manager.closeConfirm(confirmation);
                                    } catch (error) {
                                        console.warn(
                                            '[advanced-settings] Cannot close Userscripts confirmation:',
                                            error,
                                        );
                                    }
                                }
                                resolve(accepted === true);
                            };
                            confirmationResolve.current = finish;
                            try {
                                if (pendingConfirmation || manager.isVisible(confirmation)) {
                                    editorNotify(
                                        translateUserscripts('errorConfirmUnavailable'),
                                        true,
                                    );
                                    finish(false);
                                    return;
                                }
                                pendingConfirmation = finish;
                                manager.openConfirm({
                                    ...confirmation,
                                    params: {
                                        title: translateUserscripts('managerDeleteTitle'),
                                        message: translateUserscripts(
                                            'managerDeleteConfirm',
                                        ).replace('{name}', name),
                                        okText: translateUserscripts('delete'),
                                        okType: 'danger',
                                        cancelText: translateUserscripts('cancel'),
                                        cancelType: 'neutral',
                                        onOk: () => finish(true),
                                        onCancel: () => finish(false),
                                    },
                                });
                                if (!manager.isVisible(confirmation)) {
                                    editorNotify(
                                        translateUserscripts('errorConfirmUnavailable'),
                                        true,
                                    );
                                    finish(false);
                                }
                            } catch (error) {
                                finish(false, true);
                                editorFail(error);
                            }
                        });
                        if (
                            !confirmed ||
                            !mounted.current ||
                            !editorMounted.current ||
                            navigationRef.current.currentPage !== page.pageId
                        )
                            return;
                        await rpc('userscripts:remove', page.script.id);
                        if (mounted.current) removePage(page.pageId, page.script.id);
                    } catch (reason) {
                        if (mounted.current) editorFail(reason);
                    } finally {
                        endEditorOperation();
                    }
                };
                const cancel = () => {
                    if (page.script) {
                        setName(page.script.name);
                        setEnabled(page.script.enabled);
                        setCode(page.script.code);
                        editorNotify('');
                    } else {
                        setEditorPages((old) => old.filter((item) => item.pageId !== page.pageId));
                    }
                    navigationRef.current.back();
                };
                const handleCodeKeyDown = (event) => {
                    if (editorBusyRef.current) return;
                    // Keep PageUp/PageDown native to the focused textarea. Zalo's
                    // StackPage/Scrollbar ancestors also handle these keys; letting the
                    // event bubble makes them scroll the page while the textarea is
                    // handling its own caret/viewport navigation.
                    if (event.key === 'PageUp' || event.key === 'PageDown') {
                        event.stopPropagation();
                        return;
                    }
                    if (event.key === 'Tab') {
                        event.preventDefault();
                        const target = event.target;
                        const start = target.selectionStart;
                        target.setRangeText('  ', start, target.selectionEnd, 'end');
                        setCode(target.value);
                    }
                    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 's') {
                        event.preventDefault();
                        save();
                    }
                };
                const pageTitle =
                    name.trim() || translateUserscripts('managerScriptNamePlaceholder');
                return renderPage(
                    section(
                        translateUserscripts('managerEditorTitle'),
                        create(
                            React.Fragment,
                            null,
                            create(
                                'div',
                                { className: 'zl-lbl-component mb-12' },
                                create(
                                    'div',
                                    { className: 'lbl flx flx-al-c' },
                                    create(
                                        'span',
                                        { className: 'zl-label' },
                                        translateUserscripts('scriptName'),
                                    ),
                                ),
                                create(
                                    'div',
                                    { className: 'zl-group-input zl-group-input__lg' },
                                    create(Input, {
                                        value: name,
                                        textKey: translateUserscripts(
                                            'managerScriptNamePlaceholder',
                                        ),
                                        maxLength: 160,
                                        required: true,
                                        disabled: editorBusy,
                                        onChange: (event) => {
                                            const nextName = event.target.value;
                                            setName(nextName);
                                            setCode((current) =>
                                                writeMetadataName(current, nextName),
                                            );
                                        },
                                        onKeyDown: (event) => {
                                            if (event.key === 'Enter') {
                                                event.preventDefault();
                                                save();
                                            }
                                        },
                                        className: 'zl-input',
                                    }),
                                ),
                            ),
                            create(
                                'div',
                                {
                                    className:
                                        'setting-section-content__item no-click flx flx-al-c flx-sp-btw single',
                                },
                                create(
                                    'div',
                                    { className: 'flx flx-col' },
                                    create('span', null, translateUserscripts('activate')),
                                    create(
                                        'span',
                                        { className: 'setting-section-content__description' },
                                        translateUserscripts('injectScripts'),
                                    ),
                                ),
                                create(Toggle, {
                                    checked: enabled,
                                    size: 'm',
                                    disabled: editorBusy,
                                    onChange: toggle,
                                }),
                            ),
                            create(
                                'span',
                                { className: 'setting-section-content__description mt-8' },
                                translateUserscripts('metadata') +
                                    ' @name, @description, @version, @match, @include, @exclude, @exclude-match',
                            ),
                            create(
                                'div',
                                { className: 'zl-lbl-component mt-8' },
                                create(
                                    'div',
                                    { className: 'lbl flx flx-al-c' },
                                    create(
                                        'span',
                                        { className: 'zl-label' },
                                        translateUserscripts('managerEditorAria'),
                                    ),
                                ),
                                create(
                                    'div',
                                    {
                                        className: 'w-100',
                                        role: 'group',
                                        'aria-label': translateUserscripts('managerEditorAria'),
                                        style: {
                                            pointerEvents: editorBusy ? 'none' : 'auto',
                                            opacity: editorBusy ? 0.65 : 1,
                                        },
                                        onKeyDown: handleCodeKeyDown,
                                    },
                                    create(
                                        'div',
                                        {
                                            className: 'zl-group-input w-100 flx',
                                            style: { alignItems: 'stretch' },
                                        },
                                        create(
                                            'div',
                                            {
                                                'data-id': 'userscripts-line-numbers',
                                                'aria-hidden': 'true',
                                                className: 'zl-input zl-input__textarea mt-8 mb-12',
                                                style: {
                                                    flex: '0 0 36px',
                                                    boxSizing: 'border-box',
                                                    overflow: 'hidden',
                                                    textAlign: 'right',
                                                    userSelect: 'none',
                                                    paddingLeft: 0,
                                                    paddingRight: '7px',
                                                    borderRight:
                                                        '1px solid var(--border-color, currentColor)',
                                                    opacity: 0.65,
                                                },
                                            },
                                            create(
                                                'div',
                                                {
                                                    style: {
                                                        transform:
                                                            'translateY(-' +
                                                            editorScrollTop +
                                                            'px)',
                                                    },
                                                },
                                                code.split(/\r\n|\r|\n/).map((_line, index) =>
                                                    create(
                                                        'div',
                                                        {
                                                            key: index,
                                                            style: {
                                                                height:
                                                                    (editorLineRows[index] || 1) *
                                                                        (parseFloat(
                                                                            editorLineStyle.lineHeight,
                                                                        ) || 0) +
                                                                    'px',
                                                                minHeight:
                                                                    editorLineStyle.lineHeight ||
                                                                    '1em',
                                                                lineHeight:
                                                                    editorLineStyle.lineHeight ||
                                                                    'inherit',
                                                            },
                                                        },
                                                        String(index + 1),
                                                    ),
                                                ),
                                            ),
                                        ),
                                        create(Input, {
                                            tagName: 'textarea',
                                            'data-id': 'userscripts-source-editor',
                                            textKey: '',
                                            inputRef: attachCodeInputRef.current,
                                            rows: Math.max(
                                                17,
                                                code.split(/\r\n|\r|\n/).length,
                                                editorLineRows.reduce(
                                                    (total, count) => total + count,
                                                    0,
                                                ),
                                            ),
                                            style: {
                                                resize: 'none',
                                                flex: '1 1 0',
                                                width: 'calc(100% - 36px)',
                                                minWidth: 0,
                                                boxSizing: 'border-box',
                                            },
                                            value: code,
                                            spellCheck: false,
                                            disabled: editorBusy,
                                            onChange: (event) => {
                                                if (editorBusyRef.current) return;
                                                const nextCode = event.target.value;
                                                setCode(nextCode);
                                                measureEditorLines(event.target, nextCode);
                                                const metadataName = readMetadataName(nextCode);
                                                if (metadataName !== null) setName(metadataName);
                                            },
                                            className:
                                                'zl-input zl-input__textarea w-100 mt-8 mb-12',
                                            'aria-label': translateUserscripts('managerEditorAria'),
                                        }),
                                    ),
                                ),
                            ),
                            create(
                                'span',
                                { className: 'setting-section-content__description' },
                                translateUserscripts('appliedNext'),
                            ),
                            editorMessage
                                ? create(
                                      'span',
                                      {
                                          className: 'setting-section-content__description',
                                          role: editorError ? 'alert' : 'status',
                                          'aria-live': 'polite',
                                      },
                                      editorMessage,
                                  )
                                : null,
                            create(
                                'div',
                                { className: 'flx flx-al-c flx-sp-btw mt-12' },
                                page.script
                                    ? action(
                                          translateUserscripts('delete'),
                                          remove,
                                          'medium',
                                          editorBusy,
                                          false,
                                          'danger',
                                      )
                                    : create('span', null),
                                create(
                                    'div',
                                    { className: 'flx flx-al-c' },
                                    create(
                                        'div',
                                        { className: 'mr-8' },
                                        action(
                                            translateUserscripts('cancel'),
                                            cancel,
                                            'medium',
                                            editorBusy,
                                        ),
                                    ),
                                    action(
                                        translateUserscripts('saveCode'),
                                        save,
                                        'medium',
                                        editorBusy,
                                        false,
                                        'primary',
                                    ),
                                ),
                            ),
                        ),
                        '',
                        true,
                    ),
                    page.pageId,
                    pageTitle,
                    true,
                );
            };
            if (!editorType.current) editorType.current = ScriptEditor;
            const filtered = scripts.filter((item) =>
                (item.name + ' ' + (item.description || ''))
                    .toLocaleLowerCase()
                    .includes(query.trim().toLocaleLowerCase()),
            );
            const itemRow = (script, index) =>
                create(
                    'div',
                    {
                        key: script.id,
                        role: 'button',
                        tabIndex: 0,
                        className:
                            'setting-section-content__item flx flx-al-c flx-sp-btw ' +
                            (filtered.length === 1
                                ? 'single'
                                : index === 0
                                  ? 'first'
                                  : index === filtered.length - 1
                                    ? 'last'
                                    : ''),
                        'aria-label': script.name,
                        'aria-disabled': busy,
                        onClick: () => {
                            if (!busyRef.current) openPage(script);
                        },
                        onKeyDown: (event) => {
                            if (!busyRef.current && (event.key === 'Enter' || event.key === ' ')) {
                                event.preventDefault();
                                openPage(script);
                            }
                        },
                    },
                    create(
                        'div',
                        { className: 'flx flx-col' },
                        create('span', null, script.name),
                        create(
                            'span',
                            { className: 'setting-section-content__description' },
                            script.description ||
                                (script.version
                                    ? translateUserscripts('managerVersion') + ' ' + script.version
                                    : translateUserscripts('managerNoDescription')),
                        ),
                    ),
                    create(
                        'div',
                        { className: 'flx flx-al-c' },
                        create(
                            'span',
                            { className: 'mr-4 setting-section-content__item__status' },
                            script.enabled
                                ? translateUserscripts('enabled')
                                : translateUserscripts('disabled'),
                        ),
                        create('i', {
                            className: 'fa fa-Chevron_Right_24_Line f24 undefined',
                            'aria-hidden': 'true',
                        }),
                    ),
                );
            const listPage = renderPage(
                section(
                    translateUserscripts('managerScriptsTitle'),
                    create(
                        React.Fragment,
                        null,
                        create(
                            'div',
                            { className: 'w-100 mb-12' },
                            create(
                                'div',
                                { className: 'zl-group-input zl-group-input__lg w-100' },
                                create(Input, {
                                    value: query,
                                    textKey: translateUserscripts('search'),
                                    onChange: (event) => setQuery(event.target.value),
                                    className: 'zl-input',
                                }),
                            ),
                            create(
                                'div',
                                { className: 'flx flx-al-c mt-8' },
                                create(
                                    'div',
                                    { className: 'mr-8' },
                                    action(
                                        translateUserscripts('create'),
                                        () => createScript(),
                                        'medium',
                                        busy,
                                    ),
                                ),
                                action(
                                    translateUserscripts('import'),
                                    importScript,
                                    'medium',
                                    busy,
                                    busy,
                                ),
                            ),
                        ),
                        scripts.length
                            ? filtered.length
                                ? filtered.map(itemRow)
                                : create(
                                      'div',
                                      { className: 'setting-section-content__item single' },
                                      translateUserscripts('managerNoSearchResults'),
                                  )
                            : create(
                                  'div',
                                  { className: 'setting-section-content__item single' },
                                  create(
                                      'div',
                                      { className: 'flx flx-col' },
                                      create('span', null, translateUserscripts('empty')),
                                      create(
                                          'span',
                                          { className: 'setting-section-content__description' },
                                          translateUserscripts('emptyHint'),
                                      ),
                                  ),
                              ),
                        message
                            ? create(
                                  'span',
                                  {
                                      className: 'setting-section-content__description',
                                      role: error ? 'alert' : 'status',
                                      'aria-live': 'polite',
                                  },
                                  message,
                              )
                            : null,
                    ),
                    translateUserscripts('injectScripts'),
                    true,
                    translateUserscripts('managerWarning'),
                ),
                USERSCRIPTS_PAGE_ID,
                translateUserscripts('managerNavTitle'),
            );
            return create(
                React.Fragment,
                null,
                listPage,
                editorPages.map((page) => create(editorType.current, { key: page.pageId, page })),
            );
        };
        if (!userscriptsManagerType.current) userscriptsManagerType.current = UserscriptsManager;

        const errorKey = (error) =>
            ({
                ADVANCED_SETTINGS_INVALID_SOUND_KIND: 'errorSoundKind',
                ADVANCED_SETTINGS_INVALID_DELAY: 'errorDelayInvalid',
                ADVANCED_SETTINGS_NEGATIVE_DELAY: 'errorDelayNegative',
                ADVANCED_SETTINGS_MAX_DELAY_EXCEEDED: 'errorDelayMax',
                ADVANCED_SETTINGS_INVALID_PATH: 'errorPathInvalid',
                ADVANCED_SETTINGS_ABSOLUTE_PATH_REQUIRED: 'errorPathAbsolute',
                ADVANCED_SETTINGS_UNSUPPORTED_AUDIO_FORMAT: 'errorAudioFormat',
                ADVANCED_SETTINGS_AUDIO_FILE_UNREADABLE: 'errorAudioRead',
                ADVANCED_SETTINGS_INVALID_VALUE: 'errorValueInvalid',
                ADVANCED_SETTINGS_INVALID_SCREENSHOT_KIND: 'errorScreenshotKind',
                ADVANCED_SETTINGS_INVALID_DEV_MODE_VALUE: 'errorDevModeValue',
            })[error && (error.code || error.message)] || 'errorGeneric';
        const saveSound = async (kind, value) => {
            const version = (saveVersions.current[kind] || 0) + 1;
            saveVersions.current[kind] = version;
            setBusy(kind, true);
            try {
                const saved = await rpc('saveSound', kind, value);
                if (saveVersions.current[kind] !== version) return false;
                if (mounted.current) setSettings((old) => ({ ...old, [kind]: saved[kind] }));
                setStatus(kind, '');
                return true;
            } catch (error) {
                if (saveVersions.current[kind] === version) setStatus(kind, errorKey(error), true);
                return false;
            } finally {
                if (saveVersions.current[kind] === version) setBusy(kind, false);
            }
        };
        function runScheduledSave(key, scheduled) {
            const promise = Promise.resolve().then(() => scheduled.callback(scheduled.value));
            savePromises.current[key] = promise;
            const clear = () => {
                if (savePromises.current[key] === promise) delete savePromises.current[key];
            };
            promise.then(clear, clear);
            return promise;
        }
        const scheduleSave = (key, callback, value) => {
            clearTimeout(saveTimers.current[key]);
            scheduledSaves.current[key] = { callback, value };
            saveTimers.current[key] = setTimeout(() => {
                saveTimers.current[key] = null;
                const scheduled = scheduledSaves.current[key];
                delete scheduledSaves.current[key];
                if (scheduled) runScheduledSave(key, scheduled);
            }, 400);
        };
        const flushSave = (key) => {
            const scheduled = scheduledSaves.current[key];
            if (scheduled) {
                clearTimeout(saveTimers.current[key]);
                saveTimers.current[key] = null;
                delete scheduledSaves.current[key];
                // The scheduled entry is the source of truth. A caller's render closure
                // can still contain the previous controlled value when Browse is clicked
                // immediately after typing, before React has committed another render.
                return runScheduledSave(key, scheduled);
            }
            // Blur can flush the timer before the Browse click handler runs. In that
            // case the scheduled entry is already gone, but its save is still pending.
            // Await that exact operation rather than relying on the global RPC queue.
            return savePromises.current[key];
        };
        const saveDelay = async (kind, value, statusKey) => {
            const version = (saveVersions.current[statusKey] || 0) + 1;
            saveVersions.current[statusKey] = version;
            setBusy(statusKey, true);
            try {
                const saved = await rpc('saveScreenshotDelay', kind, value);
                if (saveVersions.current[statusKey] !== version) return;
                const key = kind === 'withZalo' ? 'zcapDelayWithZalo' : 'zcapDelayWithoutZalo';
                if (mounted.current) setSettings((old) => ({ ...old, [key]: saved[key] }));
                setStatus(statusKey, '');
            } catch (error) {
                if (saveVersions.current[statusKey] === version)
                    setStatus(statusKey, errorKey(error), true);
            } finally {
                if (saveVersions.current[statusKey] === version) setBusy(statusKey, false);
            }
        };
        const saveDeviceBackends = async (value) => {
            const statusKey = 'device-backends';
            const version = (saveVersions.current[statusKey] || 0) + 1;
            saveVersions.current[statusKey] = version;
            setBusy(statusKey, true);
            try {
                const saved = await rpc(
                    'saveDeviceBackends',
                    value.cameraBackend,
                    value.audioBackend,
                );
                if (saveVersions.current[statusKey] !== version) return;
                if (mounted.current) setSettings((old) => ({ ...old, ...saved }));
                setStatus(statusKey, '');
            } catch (error) {
                if (saveVersions.current[statusKey] === version)
                    setStatus(statusKey, errorKey(error), true);
            } finally {
                if (saveVersions.current[statusKey] === version) setBusy(statusKey, false);
            }
        };
        const browseSound = async (kind) => {
            const lockKey = 'browse-' + kind;
            // Native Button can deliver another click before React commits the
            // disabled state. Lock synchronously so one user gesture sequence can
            // never queue multiple native file dialogs for the same sound field.
            if (operationLocks.current[lockKey]) return;
            operationLocks.current[lockKey] = true;
            stopPreview();
            setBusy(lockKey, true);
            try {
                // Persist the latest pending edit before opening the native dialog.
                // rpc() serializes requests, and awaiting this flush makes the ordering
                // explicit instead of relying only on the RPC queue as a side effect.
                const flushed = await flushSave(kind);
                if (flushed === false) return;
                // The panel may have unmounted while the pending save was in flight.
                // Its value is already persisted by the flush; do not open a stale UI.
                if (!mounted.current) return;
                const selected = await rpc('pickSound', kind);
                if (selected) {
                    if (mounted.current) setSettings((old) => ({ ...old, [kind]: selected }));
                    await saveSound(kind, selected);
                }
            } catch (error) {
                setStatus(kind, errorKey(error), true);
            } finally {
                operationLocks.current[lockKey] = false;
                setBusy(lockKey, false);
            }
        };
        // All preview controls share this coordinator. A preview ID identifies the
        // toggle button, while the resolver can load audio from any future source.
        const togglePreview = async (previewId, resolveUrl, onError) => {
            if (activePreviewId === previewId) {
                stopPreview();
                return;
            }
            const generation = ++previewGeneration;
            releasePreviewAudio();
            activePreviewId = previewId;
            if (publishPreviewState) publishPreviewState('');
            try {
                const url = await resolveUrl();
                if (!mounted.current || generation !== previewGeneration) return;
                const audio = new Audio(url);
                previewAudio = audio;
                const handleEnded = () => finishPreview();
                const handleAudioError = () => finishPreview('previewError');
                const cleanup = () => {
                    audio.removeEventListener('ended', handleEnded);
                    audio.removeEventListener('error', handleAudioError);
                    audio.pause();
                    audio.removeAttribute('src');
                    audio.load();
                };
                const finishPreview = (messageKey) => {
                    if (previewAudio !== audio || generation !== previewGeneration) return;
                    releasePreviewAudio();
                    activePreviewId = null;
                    setPreviewing('');
                    if (messageKey) onError(messageKey);
                };
                previewAudioCleanup = cleanup;
                setPreviewing(previewId);
                audio.addEventListener('ended', handleEnded);
                audio.addEventListener('error', handleAudioError);
                await audio.play();
            } catch (error) {
                if (
                    mounted.current &&
                    generation === previewGeneration &&
                    activePreviewId === previewId
                ) {
                    releasePreviewAudio();
                    activePreviewId = null;
                    setPreviewing('');
                    onError(errorKey(error));
                }
            }
        };
        const previewSound = (kind) =>
            togglePreview(
                kind,
                () => rpc('previewSound', kind, settings[kind] || ''),
                (messageKey) => setStatus(kind, messageKey, true),
            );
        const soundRow = (kind, label, edge) =>
            create(
                'div',
                {
                    className: 'setting-section-content__item no-click flx flx-col ' + edge,
                    style: { display: 'flex', flexDirection: 'column', gap: 8, paddingBottom: 12 },
                },
                create(
                    'div',
                    { style: { ...flexRow(), justifyContent: 'space-between', minHeight: 32 } },
                    create(
                        'div',
                        { className: 'flx flx-col', style: flexible },
                        create('span', null, label),
                        create(
                            'span',
                            { className: 'setting-section-content__description' },
                            tr(kind === 'ringtone' ? 'ringtoneDescription' : 'ringbackDescription'),
                        ),
                        status(kind),
                    ),
                    action(
                        tr(previewing === kind ? 'stopPreview' : 'preview'),
                        () => previewSound(kind),
                        'medium',
                        !!pending[kind] || !!pending['browse-' + kind],
                        !!pending[kind],
                    ),
                ),
                create(
                    'div',
                    { style: flexRow(8) },
                    create(
                        'div',
                        { style: flexible },
                        input(
                            kind,
                            'text',
                            settings[kind],
                            (event) => {
                                const value = event.target.value;
                                stopPreview();
                                saveVersions.current[kind] = (saveVersions.current[kind] || 0) + 1;
                                setSettings((old) => ({ ...old, [kind]: value }));
                                scheduleSave(
                                    kind,
                                    (nextValue) => saveSound(kind, nextValue),
                                    value,
                                );
                            },
                            () => {
                                flushSave(kind);
                                // Autosave must not disable a focused input: disabling a focused DOM
                                // input blurs it as soon as the debounce starts. Browse alone locks it.
                            },
                            !!pending['browse-' + kind],
                        ),
                    ),
                    // Blur may already have started the sound autosave before the click
                    // event reaches Browse. Keep Browse enabled during that save: rpc()
                    // serializes pickSound behind it, while browseSound owns its own lock.
                    action(
                        tr('browse'),
                        () => browseSound(kind),
                        'medium',
                        !!pending['browse-' + kind],
                        !!pending['browse-' + kind],
                    ),
                    action(
                        tr('reset'),
                        () => {
                            stopPreview();
                            clearTimeout(saveTimers.current[kind]);
                            saveTimers.current[kind] = null;
                            delete scheduledSaves.current[kind];
                            setSettings((old) => ({ ...old, [kind]: '' }));
                            saveSound(kind, '');
                            // Keep the native Button width stable while autosaving. Its loading
                            // spinner expands the control and shifts the adjacent Browse action.
                            // Pending still disables reset to prevent duplicate writes.
                        },
                        'medium',
                        !!pending[kind] || !!pending['browse-' + kind],
                    ),
                ),
            );

        const delayRow = (kind, label, fallback, edge) => {
            const key = kind === 'withZalo' ? 'zcapDelayWithZalo' : 'zcapDelayWithoutZalo';
            const statusKey = kind === 'withZalo' ? 'delay-with' : 'delay-without';
            const update = (value) =>
                setSettings((old) => ({ ...old, [key]: normalizeDelay(value) }));
            const handleChange = (event) => {
                saveVersions.current[statusKey] = (saveVersions.current[statusKey] || 0) + 1;
                const value = normalizeDelay(event.target.value);
                update(value);
                scheduleSave(
                    statusKey,
                    (nextValue) => saveDelay(kind, nextValue, statusKey),
                    value,
                );
            };
            const control = create(
                'div',
                {
                    style: {
                        ...flexRow(8),
                        justifyContent: 'flex-end',
                        width: 280,
                        maxWidth: '100%',
                    },
                },
                create(
                    'div',
                    {
                        style: { width: 120, minWidth: 120, maxWidth: 120, flex: '0 0 120px' },
                    },
                    input(
                        key,
                        'number',
                        settings[key] ?? fallback,
                        handleChange,
                        () => {
                            flushSave(statusKey);
                            // A pending debounce/save must never disable a focused numeric Input.
                            // Zalo's native Input loses focus when its disabled prop flips true.
                        },
                        false,
                    ),
                ),
                action(
                    tr('reset'),
                    () => {
                        clearTimeout(saveTimers.current[statusKey]);
                        saveTimers.current[statusKey] = null;
                        delete scheduledSaves.current[statusKey];
                        setSettings((old) => ({ ...old, [key]: fallback }));
                        saveDelay(kind, '', statusKey);
                        // Keep the native Button's width stable while saving. Its loading
                        // spinner adds 18px plus spacing and shifts the adjacent numeric Input.
                    },
                    'medium',
                    !!pending[statusKey],
                ),
            );
            return row(
                label,
                control,
                statusKey,
                edge,
                tr(kind === 'withZalo' ? 'withZaloDescription' : 'withoutZaloDescription'),
                '',
                kind === 'withZalo' ? { paddingBottom: 12 } : null,
            );
        };

        const backendRow = (kind, label, options, edge, style = null) => {
            const valueKey = kind === 'camera' ? 'cameraBackend' : 'audioBackend';
            const control = create(Select, {
                value: settings[valueKey] || 'auto',
                options: options.map(([value, text]) => ({ value, text })),
                onChange: (value) => {
                    if (!options.some(([optionValue]) => optionValue === value)) return;
                    const next = {
                        cameraBackend: settings.cameraBackend || 'auto',
                        audioBackend: settings.audioBackend || 'auto',
                    };
                    next[valueKey] = value;
                    setSettings((old) => ({ ...old, ...next }));
                    saveVersions.current['device-backends'] =
                        (saveVersions.current['device-backends'] || 0) + 1;
                    scheduleSave('device-backends', saveDeviceBackends, next);
                },
                type: 'square',
                size: 'l',
                menuSize: 'md',
                popoverProps: {
                    identity: {
                        windowId: '1',
                        name:
                            kind === 'camera'
                                ? 'ADVANCED_SETTINGS_CAMERA_BACKEND'
                                : 'ADVANCED_SETTINGS_AUDIO_BACKEND',
                    },
                    // Keep the same visual gap whichever side Popover V3 chooses:
                    // `top` offsets a menu opened below, `bottom` one opened above.
                    deltaPosition: { top: '8px', bottom: '8px' },
                },
                style: { boxSizing: 'border-box' },
            });
            return row(label, control, null, edge, '', '', style);
        };

        const recalledToggle = create(Toggle, {
            checked: settings.keepRecalled === true,
            size: 'm',
            disabled: !!pending.recalled,
            onChange: async (next) => {
                if (operationLocks.current.recalled) return;
                operationLocks.current.recalled = true;
                const previous = settings.keepRecalled === true;
                setBusy('recalled', true);
                setSettings((old) => ({ ...old, keepRecalled: next }));
                try {
                    const saved = await rpc('setKeepRecalled', next);
                    if (mounted.current)
                        setSettings((old) => ({ ...old, keepRecalled: saved.keepRecalled }));
                    setStatus('recalled', '');
                } catch (error) {
                    if (mounted.current) setSettings((old) => ({ ...old, keepRecalled: previous }));
                    setStatus('recalled', errorKey(error), true);
                } finally {
                    operationLocks.current.recalled = false;
                    setBusy('recalled', false);
                }
            },
        });
        const devToggle = create(Toggle, {
            checked: settings.devModeEnabled === true,
            size: 'm',
            disabled: settings.devModeForced === true || !!pending.devmode,
            onChange: async (next) => {
                if (settings.devModeForced || operationLocks.current.devmode) return;
                operationLocks.current.devmode = true;
                const previous = settings.devModeEnabled === true;
                setBusy('devmode', true);
                setSettings((old) => ({ ...old, devModeEnabled: next }));
                try {
                    const saved = await rpc('setDevMode', next);
                    if (mounted.current)
                        setSettings((old) => ({
                            ...old,
                            devModeEnabled: saved.devModeEnabled,
                            devModeForced: saved.devModeForced,
                        }));
                    setStatus('devmode', '');
                } catch (error) {
                    if (mounted.current)
                        setSettings((old) => ({ ...old, devModeEnabled: previous }));
                    setStatus('devmode', errorKey(error), true);
                } finally {
                    operationLocks.current.devmode = false;
                    setBusy('devmode', false);
                }
            },
        });

        const content = create(
            React.Fragment,
            null,
            section(
                tr('soundTitle'),
                create(
                    React.Fragment,
                    null,
                    soundRow('ringtone', tr('ringtone'), 'first'),
                    create('div', { className: 'setting-seperator' }),
                    soundRow('ringback', tr('ringback'), 'last'),
                    create(
                        'span',
                        {
                            className: 'setting-section-content__description',
                            style: { padding: '12px 16px' },
                        },
                        tr('soundHint'),
                    ),
                ),
                tr('soundDescription'),
                true,
            ),
            section(
                tr('mediaBackendsTitle'),
                create(
                    React.Fragment,
                    null,
                    backendRow(
                        'camera',
                        tr('cameraBackend'),
                        [
                            ['auto', tr('backendAuto')],
                            ['v4l2', 'V4L2'],
                            ['pipewire', 'PipeWire'],
                            ['portal', 'Portal'],
                        ],
                        'first',
                        { paddingBottom: 12 },
                    ),
                    backendRow(
                        'audio',
                        tr('audioBackend'),
                        [
                            ['auto', tr('backendAuto')],
                            ['pulse', 'PulseAudio'],
                            ['pipewire', tr('audioPipewireExperimental')],
                        ],
                        'last',
                    ),
                    status('device-backends'),
                ),
            ),
            section(
                tr('screenshotTitle'),
                create(
                    React.Fragment,
                    null,
                    delayRow('withZalo', tr('withZalo'), 0, 'first'),
                    delayRow('withoutZalo', tr('withoutZalo'), 0, 'last'),
                    create(
                        'span',
                        {
                            className: 'setting-section-content__description',
                            style: { padding: '12px 16px' },
                        },
                        tr('delayHint'),
                    ),
                ),
                tr('screenshotDescription'),
            ),
            section(
                tr('advancedFeaturesTitle'),
                row(
                    tr('recalledTitle'),
                    recalledToggle,
                    'recalled',
                    'single',
                    tr('recalledDescription'),
                    tr('recalledHint'),
                ),
            ),
            section(
                tr('userscriptsTitle'),
                create(
                    React.Fragment,
                    null,
                    create(
                        'div',
                        {
                            className:
                                'flx flx-al-c flx-sp-btw setting-section-content__item single',
                            role: 'button',
                            tabIndex: 0,
                            'aria-label': tr('userscriptsTitle'),
                            'aria-busy': !!pending.userscripts,
                            onClick: () => navigationRef.current.goTo(USERSCRIPTS_PAGE_ID),
                            onKeyDown: (event) => {
                                if (event.key === 'Enter' || event.key === ' ') {
                                    event.preventDefault();
                                    event.currentTarget.click();
                                }
                            },
                        },
                        create('span', null, tr('userscriptsTitle')),
                        create(
                            'div',
                            { className: 'flx flx-al-c' },
                            enabledUserscriptsCount !== null
                                ? create(
                                      'span',
                                      {
                                          className: 'mr-4 setting-section-content__item__status',
                                          'aria-label':
                                              tr('userscriptsTitle') +
                                              ': ' +
                                              tr('userscriptsEnabledCount').replace(
                                                  '{count}',
                                                  String(enabledUserscriptsCount),
                                              ),
                                      },
                                      tr('userscriptsEnabledCount').replace(
                                          '{count}',
                                          String(enabledUserscriptsCount),
                                      ),
                                  )
                                : null,
                            create('i', {
                                className: 'fa fa-Chevron_Right_24_Line f24 undefined',
                                'aria-hidden': 'true',
                            }),
                        ),
                    ),
                    status('userscripts'),
                ),
            ),
            section(
                tr('devModeTitle'),
                row(
                    tr('devModeTitle'),
                    devToggle,
                    'devmode',
                    'single',
                    '',
                    settings.devModeForced ? tr('devModeForced') : '',
                ),
            ),
        );
        return create(
            React.Fragment,
            null,
            renderPage(content),
            create(userscriptsManagerType.current, { onScriptsChange: setEnabledUserscriptsCount }),
        );
    }

    function AdvancedSettingsSlot({ React }) {
        return React.createElement(AdvancedSettingsPanel, { React });
    }

    function registerMenuItem() {
        registerNativeComponents();
        const registry = window.ZaloPluginRegistry;
        if (!registry || typeof registry.registerSlot !== 'function') return false;
        if (window.__zaloAdvancedSettingsRegistered) return true;
        window.__zaloAdvancedSettingsRegistered = registry.registerSlot('settings-menu', {
            id: 'advanced-settings',
            title: translate('menu.open'),
            icon: 'Setting_24_Line',
            render: (React) => React.createElement(AdvancedSettingsSlot, { React }),
        });
        return window.__zaloAdvancedSettingsRegistered;
    }

    function connectLanguageCore() {
        const core = window.ZaloLanguage;
        if (!core || typeof core.registerPlugin !== 'function' || unregisterLanguagePlugin) return;
        try {
            unregisterLanguagePlugin = core.registerPlugin({
                id: 'advanced-settings',
                onLanguageUpdateRequest(request) {
                    if (
                        !request ||
                        request.type !== 'LANGUAGE_UPDATE_REQUEST' ||
                        !['vi', 'en'].includes(request.locale)
                    )
                        return;
                    window.__zaloAdvancedSetLocale(request.locale, {
                        source: 'language-core',
                        requestId: request.requestId,
                    });
                },
            });
        } catch (error) {
            console.warn('[advanced-settings] Language Core registration failed:', error);
        }
    }

    registerMenuItem();
    connectLanguageCore();
    window.addEventListener('zalo-language:ready', connectLanguageCore);
    window.addEventListener('zalo-plugin-registry:ready', registerMenuItem);
    registryObserver = new MutationObserver(() => {
        if (!window.ZaloPluginRegistry) return;
        registerMenuItem();
    });
    registryObserver.observe(document.documentElement, { childList: true, subtree: true });
    window.addEventListener(
        'pagehide',
        () => {
            stopPreview();
            if (registryObserver) registryObserver.disconnect();
            window.removeEventListener('zalo-language:ready', connectLanguageCore);
            window.removeEventListener('zalo-plugin-registry:ready', registerMenuItem);
            if (unregisterLanguagePlugin) unregisterLanguagePlugin();
        },
        { once: true },
    );
})();
