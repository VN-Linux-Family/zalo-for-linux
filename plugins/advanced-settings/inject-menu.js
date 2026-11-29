(function () {
  'use strict';
  if (window.__zaloAdvancedMenuInstalled) return;
  window.__zaloAdvancedMenuInstalled = true;

  const messages = window.__zaloAdvancedSettingsMessages || {};
  let locale = window.ZaloLanguage && window.ZaloLanguage.getLocale() || 'vi';
  let unregisterLanguagePlugin = null;
  let rpcId = 0;
  let rpcQueue = Promise.resolve();
  let previewAudio = null;
  let previewAudioCleanup = null;
  let activePreviewId = null;
  let previewGeneration = 0;
  const pending = Object.create(null);
  const native = { Button: null, Input: null, Toggle: null, Header: null, Scrollbar: null, StackPage: null, Section: null, SectionContent: null };
  let publishNativeState = null;
  let publishPreviewState = null;
  let registryObserver = null;
  const localeSubscribers = new Set();
  const languageFlow = { getLocale: () => locale, subscribe(callback) { localeSubscribers.add(callback); return () => localeSubscribers.delete(callback); } };
  window.ZaloAdvancedSettingsLanguage = languageFlow;
  window.__zaloAdvancedSetLocale = (nextLocale, metadata = {}) => {
    if (nextLocale !== 'vi' && nextLocale !== 'en') return false;
    locale = nextLocale;
    const detail = { locale, ...metadata };
    window.dispatchEvent(new CustomEvent('zalo-advanced-settings:locale-change', { detail }));
    for (const callback of localeSubscribers) { try { callback(detail); } catch (error) { console.warn('[advanced-settings] Locale subscriber failed:', error); } }
    const registry = window.ZaloPluginRegistry;
    if (registry && typeof registry.updateSlot === 'function') registry.updateSlot('settings-menu', 'advanced-settings', { title: translate('menu.open') });
    return true;
  };

  const translate = (key, selectedLocale = locale) => {
    const core = window.ZaloLanguage;
    if (core && typeof core.translate === 'function') return core.translate('advanced-settings', key, selectedLocale);
    const item = messages['advanced-settings.' + key];
    return item && item[selectedLocale] || key;
  };

  function rpc(method, ...args) {
    const task = rpcQueue.then(() => new Promise((resolve, reject) => {
      const id = String(++rpcId);
      // A native file chooser can stay open while the user navigates folders;
      // timing it out would orphan the dialog and discard its eventual result.
      const timeout = method === 'pickSound' ? null : setTimeout(() => { delete pending[id]; reject(new Error('Advanced Settings request timed out')); }, 15000);
      pending[id] = (response) => {
        if (timeout !== null) clearTimeout(timeout);
        delete pending[id];
        if (response.error) reject(Object.assign(new Error(response.error.message || 'Request failed'), { code: response.error.code }));
        else resolve(response.result);
      };
      const previous = document.title;
      document.title = 'LINUX_ADVANCED_SETTINGS_RPC:' + encodeURIComponent(JSON.stringify({ id, method, args }));
      setTimeout(() => { if (document.title.startsWith('LINUX_ADVANCED_SETTINGS_RPC:')) document.title = previous; }, 80);
    }));
    rpcQueue = task.catch(() => {});
    return task;
  }
  window.__zaloAdvancedReceive = (response) => {
    if (response && typeof response.id === 'string' && pending[response.id]) pending[response.id](response);
  };
  window.__zaloAdvancedShowPanel = () => {};
  window.__zaloAdvancedHidePanel = () => { stopPreview(); };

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
        if (part.prototype && typeof part.prototype.render === 'function') pending.push(part.prototype.render);
      }
      if (typeof part === 'object' || typeof part === 'function') {
        // React.memo and React.forwardRef expose the wrapped component through
        // .type/.render. Traverse those wrappers as well as class render methods.
        if (part.render) pending.push(part.render);
        if (part.type) pending.push(part.type);
      }
    }
    return parts.map((part) => {
      try { return Function.prototype.toString.call(part); } catch (_) { return ''; }
    }).join(' ');
  }

  function matchesModuleCandidate(spec, candidate) {
    if (!candidate) return false;
    if (spec.match(candidate)) return true;
    if (typeof candidate !== 'object') return false;
    let keys;
    try { keys = Object.keys(candidate); } catch (_) { return false; }
    for (const key of keys) {
      let component;
      try { component = candidate[key]; } catch (_) { continue; }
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

  function registerNativeComponents() {
    const registry = window.ZaloPluginRegistry;
    if (!registry || typeof registry.registerComponent !== 'function') return false;
    const registrations = [
      {
        id: 'advanced-settings-zalo-input', key: 'Input',
        match: (component) => {
          const source = componentSource(component);
          return source.includes('data-translate-placeholder') && source.includes('textKey')
            && source.includes('trailerText') && source.includes('inputRef') && source.includes('placeholder:');
        }
      },
      {
        id: 'advanced-settings-zalo-button', key: 'Button',
        match: (component) => {
          const source = componentSource(component);
          return source.includes('z--btn--v2') && source.includes('postIcon') && source.includes('textArguments')
            && source.includes('icon-only') && source.includes('loading') && source.includes('onMouseDown');
        }
      },
      {
        id: 'advanced-settings-zalo-toggle', key: 'Toggle',
        match: (component) => {
          const source = componentSource(component);
          return source.includes('z-toggle z-toggle') && source.includes('toggle-checked')
            && source.includes('toggle-unchecked') && source.includes('preventToggleFromState');
        }
      },
      {
        id: 'advanced-settings-zalo-settings-header', key: 'Header',
        match: (component) => {
          const source = componentSource(component);
          return source.includes('setting-menu__header') && source.includes('activeTitle')
            && source.includes('onDefaultBack') && source.includes('onDefaultClose') && source.includes('compact');
        }
      },
      {
        id: 'advanced-settings-zalo-scrollbar', key: 'Scrollbar',
        match: (component) => {
          const source = componentSource(component);
          return source.includes('renderThumbVertical') && source.includes('renderTrackVertical')
            && source.includes('noHScroll') && source.includes('dom_v2') && source.includes('getScrollTop');
        }
      },
      {
        id: 'advanced-settings-zalo-stack-page', key: 'StackPage',
        match: (component) => {
          const source = componentSource(component);
          return source.includes('stack-page') && source.includes('pageId') && source.includes('ResizeObserver')
            && source.includes('noHScroll') && source.includes('dom_v2') && source.includes('autoHide');
        }
      },
      {
        id: 'advanced-settings-zalo-settings-section', key: 'Section',
        match: (component) => {
          const source = componentSource(component);
          const sectionContent = component && component.SectionContent;
          const hasSectionContent = typeof sectionContent === 'function'
            ? componentSource(sectionContent).includes('setting-section-content')
            : source.includes('.SectionContent=') && source.includes('setting-section-content');
          return source.includes('setting-section-label') && source.includes('setting-section-desc')
            && source.includes('setting-section') && hasSectionContent;
        }
      }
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
          wrap(component) {
            if (spec.key === 'Section' && typeof component.SectionContent !== 'function') return component;
            if (!native[spec.key]) {
              native[spec.key] = component;
              if (spec.key === 'Section') {
                native.SectionContent = component.SectionContent;
              }
              publishNative();
            }
            return component;
          }
        });
        registered = registered || added;
      } catch (error) { console.warn('[advanced-settings] Cannot register native ' + spec.key + ':', error); }
    }
    const existing = window.ZaloAdvancedSettingsNative;
    if (existing) {
      for (const key of Object.keys(native)) if (!native[key] && existing[key]) native[key] = existing[key];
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
    const [loadError, setLoadError] = React.useState('');
    const saveTimers = React.useRef({});
    const scheduledSaves = React.useRef({});
    const savePromises = React.useRef({});
    const saveVersions = React.useRef({});
    const operationLocks = React.useRef({});
    const mounted = React.useRef(false);
    const tr = (key) => translate(key, locale);
    const setStatus = (key, messageKey, error = false) => { if (mounted.current) setStatuses((old) => ({ ...old, [key]: { messageKey: messageKey || '', error } })); };
    const setBusy = (key, busy) => { if (mounted.current) setPending((old) => ({ ...old, [key]: busy })); };

    React.useEffect(() => {
      mounted.current = true;
      publishNativeState = setComponents;
      publishPreviewState = setPreviewing;
      setComponents({ ...native });
      const unsubscribeLocale = languageFlow.subscribe(() => setLocaleRevision((revision) => revision + 1));
      let active = true;
      rpc('get').then((value) => { if (active) setSettings(value); }).catch((error) => { if (active) setLoadError(error.message); });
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
    const { Button, Input, Toggle, Header, Scrollbar, StackPage, Section, SectionContent } = components;
    const renderPage = (children) => {
      // Native Settings places its page Header inside setting--bottom, which
      // is itself the first child of StackPage's Scrollbar viewport. StackPage
      // measures that exact node (children[0].children[0].children[0]) when
      // dynamic-height mode is enabled; keeping Header beside the body makes
      // it observe only the Header's spacer instead of the page content.
      const content = create('div', { className: 'setting--bottom' },
        Header ? create(Header, { titleTextKey: tr('soundTitle'), noSticky: true }) : null,
        children);
      return StackPage ? create(StackPage, { pageId: 'advanced-settings', noFirstInAnimation: true }, content) : content;
    };
    if (!Input || !Button || !Toggle || !Header || !Scrollbar || !StackPage || !Section || !SectionContent) return renderPage(tr('nativeComponentsUnavailable'));
    if (loadError) return renderPage(tr('errorGeneric'));
    if (!settings) return renderPage(tr('loading'));

    const flexRow = (gap = 8) => ({ display: 'flex', alignItems: 'center', gap });
    const flexible = { flex: '1 1 auto', minWidth: 0 };
    const action = (label, onClick, size = 'medium', disabled = false, loading = false) => create(Button, {
      text: label, onClick, size, type: 'neutral', format: 'rounded', disabled, loading
    });
    const input = (key, type, value, onChange, onBlur, disabled = false) => create('div', {
      className: 'zl-group-input zl-group-input__lg',
      style: { width: '100%', minWidth: 0 }
    }, create(Input, {
      textKey: '', type, value: value == null ? '' : String(value),
      onChange, onBlur, disabled, className: 'zl-input' + (statuses[key]?.error ? ' ip-error' : ''), autoComplete: 'off',
      inputRef: key === 'ringtone' || key === 'ringback'
        ? (element) => setNativeInputPlaceholder(element, tr('defaultZalo')) : undefined,
      'aria-label': tr(key)
    }));
    const status = (key) => {
      const item = statuses[key];
      return item && item.error && item.messageKey
        ? create('span', { className: 'setting-section-content__description text-error', role: 'alert' }, tr(item.messageKey))
        : null;
    };
    const row = (label, control, statusKey, edge = 'single', description = '', footnote = '', style = null) => create('div', {
      className: 'setting-section-content__item no-click flx flx-al-c flx-sp-btw ' + edge,
      style
    }, create(React.Fragment, null,
      create('div', { className: 'flx flx-col' }, create('span', null, label),
        description ? create('span', { className: 'setting-section-content__description' }, description) : null,
        footnote ? create('span', { className: 'setting-section-content__description' }, footnote) : null,
        statusKey ? status(statusKey) : null), control));
    const section = (title, children, description = '', isFirstSection = false) => create(Section, {
      titleKey: title, descKey: description, isFirstSection
    }, create(SectionContent, null, children));

    const errorKey = (error) => ({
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
      ADVANCED_SETTINGS_INVALID_DEV_MODE_VALUE: 'errorDevModeValue'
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
      const clear = () => { if (savePromises.current[key] === promise) delete savePromises.current[key]; };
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
        const key = kind === 'withZalo' ? 'screenshotDelayWithZalo' : 'screenshotDelayWithoutZalo';
        if (mounted.current) setSettings((old) => ({ ...old, [key]: saved[key] }));
        setStatus(statusKey, '');
      } catch (error) {
        if (saveVersions.current[statusKey] === version) setStatus(statusKey, errorKey(error), true);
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
        if (selected) { if (mounted.current) setSettings((old) => ({ ...old, [kind]: selected })); await saveSound(kind, selected); }
      }
      catch (error) { setStatus(kind, errorKey(error), true); }
      finally {
        operationLocks.current[lockKey] = false;
        setBusy(lockKey, false);
      }
    };
    // All preview controls share this coordinator. A preview ID identifies the
    // toggle button, while the resolver can load audio from any future source.
    const togglePreview = async (previewId, resolveUrl, onError) => {
      if (activePreviewId === previewId) { stopPreview(); return; }
      const generation = ++previewGeneration;
      releasePreviewAudio();
      activePreviewId = previewId;
      if (publishPreviewState) publishPreviewState('');
      try {
        const url = await resolveUrl();
        if (!mounted.current || generation !== previewGeneration) return;
        const audio = new Audio(url); previewAudio = audio;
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
        if (mounted.current && generation === previewGeneration && activePreviewId === previewId) {
          releasePreviewAudio();
          activePreviewId = null;
          setPreviewing('');
          onError(errorKey(error));
        }
      }
    };
    const previewSound = (kind) => togglePreview(
      kind,
      () => rpc('previewSound', kind, settings[kind] || ''),
      (messageKey) => setStatus(kind, messageKey, true)
    );
    const soundRow = (kind, label, edge) => create('div', {
      className: 'setting-section-content__item no-click flx flx-col ' + edge,
      style: { display: 'flex', flexDirection: 'column', gap: 8, paddingBottom: 12 }
    },
        create('div', { style: { ...flexRow(), justifyContent: 'space-between', minHeight: 32 } },
        create('div', { className: 'flx flx-col', style: flexible }, create('span', null, label), create('span', { className: 'setting-section-content__description' }, tr(kind === 'ringtone' ? 'ringtoneDescription' : 'ringbackDescription')), status(kind)), action(tr(previewing === kind ? 'stopPreview' : 'preview'), () => previewSound(kind), 'medium', !!pending[kind] || !!pending['browse-' + kind], !!pending[kind])),
        create('div', { style: flexRow(8) },
        create('div', { style: flexible }, input(kind, 'text', settings[kind], (event) => {
          const value = event.target.value;
          stopPreview();
          saveVersions.current[kind] = (saveVersions.current[kind] || 0) + 1;
          setSettings((old) => ({ ...old, [kind]: value }));
          scheduleSave(kind, (nextValue) => saveSound(kind, nextValue), value);
        }, (event) => {
          flushSave(kind);
        // Autosave must not disable a focused input: disabling a focused DOM
        // input blurs it as soon as the debounce starts. Browse alone locks it.
        }, !!pending['browse-' + kind])),
        // Blur may already have started the sound autosave before the click
        // event reaches Browse. Keep Browse enabled during that save: rpc()
        // serializes pickSound behind it, while browseSound owns its own lock.
        action(tr('browse'), () => browseSound(kind), 'medium', !!pending['browse-' + kind], !!pending['browse-' + kind]),
        action(tr('reset'), () => {
          stopPreview();
          clearTimeout(saveTimers.current[kind]);
          saveTimers.current[kind] = null;
          delete scheduledSaves.current[kind];
          setSettings((old) => ({ ...old, [kind]: '' }));
          saveSound(kind, '');
        // Keep the native Button width stable while autosaving. Its loading
        // spinner expands the control and shifts the adjacent Browse action.
        // Pending still disables reset to prevent duplicate writes.
        }, 'medium', !!pending[kind] || !!pending['browse-' + kind])));

    const delayRow = (kind, label, fallback, edge) => {
      const key = kind === 'withZalo' ? 'screenshotDelayWithZalo' : 'screenshotDelayWithoutZalo';
      const statusKey = kind === 'withZalo' ? 'delay-with' : 'delay-without';
      const update = (value) => setSettings((old) => ({ ...old, [key]: normalizeDelay(value) }));
      const handleChange = (event) => {
        saveVersions.current[statusKey] = (saveVersions.current[statusKey] || 0) + 1;
        const value = normalizeDelay(event.target.value);
        update(value);
        scheduleSave(statusKey, (nextValue) => saveDelay(kind, nextValue, statusKey), value);
      };
      const control = create('div', { style: { ...flexRow(8), justifyContent: 'flex-end', width: 280, maxWidth: '100%' } },
        create('div', {
          style: { width: 120, minWidth: 120, maxWidth: 120, flex: '0 0 120px' }
        }, input(key, 'number', settings[key] ?? fallback, handleChange, (event) => {
          flushSave(statusKey);
        // A pending debounce/save must never disable a focused numeric Input.
        // Zalo's native Input loses focus when its disabled prop flips true.
        }, false)),
        action(tr('reset'), () => {
          clearTimeout(saveTimers.current[statusKey]);
          saveTimers.current[statusKey] = null;
          delete scheduledSaves.current[statusKey];
          setSettings((old) => ({ ...old, [key]: fallback }));
          saveDelay(kind, '', statusKey);
        // Keep the native Button's width stable while saving. Its loading
        // spinner adds 18px plus spacing and shifts the adjacent numeric Input.
        }, 'medium', !!pending[statusKey]));
      return row(label, control, statusKey, edge, tr(kind === 'withZalo' ? 'withZaloDescription' : 'withoutZaloDescription'), '',
        kind === 'withZalo' ? { paddingBottom: 12 } : null);
    };

    const recalledToggle = create(Toggle, { checked: settings.keepRecalled === true, size: 'm', disabled: !!pending.recalled, onChange: async (next) => {
      if (operationLocks.current.recalled) return;
      operationLocks.current.recalled = true;
      const previous = settings.keepRecalled === true;
      setBusy('recalled', true);
      setSettings((old) => ({ ...old, keepRecalled: next }));
      try { const saved = await rpc('setKeepRecalled', next); if (mounted.current) setSettings((old) => ({ ...old, keepRecalled: saved.keepRecalled })); setStatus('recalled', ''); }
      catch (error) { if (mounted.current) setSettings((old) => ({ ...old, keepRecalled: previous })); setStatus('recalled', errorKey(error), true); }
      finally { operationLocks.current.recalled = false; setBusy('recalled', false); }
    } });
    const devToggle = create(Toggle, { checked: settings.devModeEnabled === true, size: 'm', disabled: settings.devModeForced === true || !!pending.devmode, onChange: async (next) => {
      if (settings.devModeForced || operationLocks.current.devmode) return;
      operationLocks.current.devmode = true;
      const previous = settings.devModeEnabled === true;
      setBusy('devmode', true);
      setSettings((old) => ({ ...old, devModeEnabled: next }));
      try { const saved = await rpc('setDevMode', next); if (mounted.current) setSettings((old) => ({ ...old, devModeEnabled: saved.devModeEnabled, devModeForced: saved.devModeForced })); setStatus('devmode', ''); }
      catch (error) { if (mounted.current) setSettings((old) => ({ ...old, devModeEnabled: previous })); setStatus('devmode', errorKey(error), true); }
      finally { operationLocks.current.devmode = false; setBusy('devmode', false); }
    } });

    const content = create(React.Fragment, null,
      section(tr('soundTitle'), create(React.Fragment, null,
        soundRow('ringtone', tr('ringtone'), 'first'), create('div', { className: 'setting-seperator' }), soundRow('ringback', tr('ringback'), 'last'),
        create('span', { className: 'setting-section-content__description', style: { padding: '12px 16px' } }, tr('soundHint'))), tr('soundDescription'), true),
      section(tr('screenshotTitle'), create(React.Fragment, null,
        delayRow('withZalo', tr('withZalo'), 100, 'first'), delayRow('withoutZalo', tr('withoutZalo'), 500, 'last'),
        create('span', { className: 'setting-section-content__description', style: { padding: '12px 16px' } }, tr('delayHint'))), tr('screenshotDescription')),
      section(tr('advancedFeaturesTitle'), row(tr('recalledTitle'), recalledToggle, 'recalled', 'single', tr('recalledDescription'), tr('recalledHint'))),
      section(tr('userscriptsTitle'), create(React.Fragment, null, create('div', {
        className: 'flx flx-al-c flx-sp-btw setting-section-content__item single',
        role: 'button',
        tabIndex: 0,
        'aria-label': tr('userscriptsTitle'),
        'aria-busy': !!pending.userscripts,
        onClick: async () => {
          if (pending.userscripts) return;
          setBusy('userscripts', true);
          try { await rpc('openUserscripts'); }
          catch (error) { setStatus('userscripts', errorKey(error), true); }
          finally { setBusy('userscripts', false); }
        },
        onKeyDown: (event) => {
          if (event.key === 'Enter' || event.key === ' ') {
            event.preventDefault();
            event.currentTarget.click();
          }
        }
      },
        create('span', null, tr('userscriptsTitle')),
        create('div', { className: 'flx flx-al-c' },
          create('i', { className: 'fa fa-Chevron_Right_24_Line f24 undefined', 'aria-hidden': 'true' })
        )
      ), status('userscripts'))),
      section(tr('devModeTitle'), row(tr('devModeTitle'), devToggle, 'devmode', 'single', '',
        settings.devModeForced ? tr('devModeForced') : '')));
    return renderPage(content);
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
      id: 'advanced-settings', title: translate('menu.open'), icon: 'Setting_24_Line',
      render: (React) => React.createElement(AdvancedSettingsSlot, { React })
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
          if (!request || request.type !== 'LANGUAGE_UPDATE_REQUEST' || !['vi', 'en'].includes(request.locale)) return;
          window.__zaloAdvancedSetLocale(request.locale, { source: 'language-core', requestId: request.requestId });
        }
      });
    } catch (error) { console.warn('[advanced-settings] Language Core registration failed:', error); }
  }

  registerMenuItem();
  connectLanguageCore();
  window.addEventListener('zalo-language:ready', connectLanguageCore);
  window.addEventListener('zalo-plugin-registry:ready', registerMenuItem);
  registryObserver = new MutationObserver(() => { if (!window.ZaloPluginRegistry) return; registerMenuItem(); });
  registryObserver.observe(document.documentElement, { childList: true, subtree: true });
  window.addEventListener('pagehide', () => {
    stopPreview();
    if (registryObserver) registryObserver.disconnect();
    window.removeEventListener('zalo-language:ready', connectLanguageCore);
    window.removeEventListener('zalo-plugin-registry:ready', registerMenuItem);
    if (unregisterLanguagePlugin) unregisterLanguagePlugin();
  }, { once: true });
})();
