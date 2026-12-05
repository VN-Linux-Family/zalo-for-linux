// @ts-nocheck
'use strict';

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawnSync } = require('node:child_process');
const vm = require('node:vm');
const {
    patchMainContent,
    patchPreloadContent,
    patchReactContent,
    patchLoginStartupContent,
    patchWcoTitlebarContent,
    buildWcoTitlebarSync,
    IPC_CHANNEL,
    THEME_HOOK_MARKER,
    WCO_TITLEBAR_SYNC_MARKER,
    findThemeHookModuleId,
    findCompactTargets,
    findLazyTargets,
    findLoginStartupFallbackTargets,
} = require('../scripts/patches/patch-wco-react');
const { ROOT, resolveLazyLoginBundles } = require('../scripts/utils/paths');

const THEME_HOOK_MODULE =
    'var modules={"theme-module-v2":function(e,t,n){const a=n("react");function getThemeSetting(){return {theme:"dark"}}const events={SETTING_UPDATED:"app_theme_setting_updated"};const THEME={DARK:"dark"};const useTheme=()=>{const[state,setState]=Object(a.useState)(()=>getThemeSetting());Object(a.useEffect)(()=>events.SETTING_UPDATED);const{theme:o}=state||{};return{themeSetting:state,theme:o,themeSettingOpt:1,token:null,isDark:o===THEME.DARK}};return useTheme()}};';
const withThemeHook = (source) => `${THEME_HOOK_MODULE}${source}`;
const TITLEBAR_RENDER =
    'class Titlebar{render(){if(this.props.className&&this.props.className.includes("image-show__title"))return r.a.createElement("div",{className:this.props.className});const s=this.state.isFocus?"":"unfocus";return r.a.createElement("div",{id:"titleBar",className:"titlebar"},r.a.createElement("div",{className:"title-name"}))}}';

describe('patch-wco-react', () => {
    it('adds the main-process WCO theme IPC listener once', () => {
        const original = 'const { ipcMain, BrowserWindow } = require("electron");';
        const first = patchMainContent(original);
        assert.equal(first.status, 'patched');
        assert.ok(first.content.includes(IPC_CHANNEL));
        assert.ok(first.content.includes('setTitleBarOverlay'));
        assert.doesNotThrow(() => new vm.Script(first.content));
        assert.equal(patchMainContent(first.content).status, 'already');
        assert.throws(
            () => patchMainContent('const unrelated=true;'),
            /expected the original Electron main bundle/,
        );
    });

    it('validates WCO theme IPC colors and skips unsupported or destroyed windows', () => {
        const original = 'const { ipcMain, BrowserWindow } = require("electron");';
        const first = patchMainContent(original);
        let channel;
        let listener;
        const applied = [];
        const windows = [
            { isDestroyed: () => false, setTitleBarOverlay: (value) => applied.push(value) },
            {
                isDestroyed: () => true,
                setTitleBarOverlay: () => assert.fail('destroyed window must be skipped'),
            },
            {
                isDestroyed: () => false,
                __zaloPhotoViewer: true,
                setTitleBarOverlay: () => assert.fail('photo viewer must be skipped'),
            },
            { isDestroyed: () => false },
            {
                isDestroyed: () => false,
                setTitleBarOverlay: () => {
                    throw new Error('window closed during update');
                },
            },
        ];
        const ipcMain = {
            on: (name, callback) => {
                channel = name;
                listener = callback;
            },
        };
        const BrowserWindow = { getAllWindows: () => windows };
        vm.runInNewContext(first.content, {
            require: (name) => {
                assert.equal(name, 'electron');
                return { ipcMain, BrowserWindow };
            },
        });

        assert.equal(channel, IPC_CHANNEL);
        listener({}, 'url(https://example.invalid)');
        assert.deepEqual(applied, [], 'invalid colors must be ignored');
        listener({}, '#abc');
        listener({}, 'rgba(1, 2, 3, .5)');
        assert.deepEqual(JSON.parse(JSON.stringify(applied)), [
            { color: 'rgba(0,0,0,0)', symbolColor: '#abc' },
            { color: 'rgba(0,0,0,0)', symbolColor: 'rgba(1, 2, 3, .5)' },
        ]);
    });

    it('adds a WCO setter to Zalo preload IPC API map', () => {
        const original =
            'const api={getAppVisibilityStatus:{apiKey:"visibility",type:h.a.REQUEST},other:{apiKey:"x",type:h.a.RAW_SEND}};';
        const result = patchPreloadContent(original);
        assert.equal(result.status, 'patched');
        assert.ok(
            result.content.includes(`setWcoTheme:{apiKey:"${IPC_CHANNEL}",type:h.a.RAW_SEND}`),
        );
        assert.equal(patchPreloadContent(result.content).status, 'already');
    });

    it('preserves preload API uniqueness checks when the key appears in strings or multiple maps', () => {
        const map = '{getAppVisibilityStatus:{apiKey:"visibility",type:h.a.REQUEST}}';
        const withStringDecoy = `const marker="getAppVisibilityStatus";const api=${map};`;
        assert.match(patchPreloadContent(withStringDecoy).content, /setWcoTheme/);
        assert.throws(
            () => patchPreloadContent(`const first=${map};const second=${map};`),
            /expected one preload API map, found 2/,
        );
    });

    it('syncs WCO from Zalo theme state inside the theme hook before titlebar render', () => {
        const result = patchReactContent(THEME_HOOK_MODULE);
        assert.equal(result.status, 'patched');
        assert.ok(result.content.includes('window.__zaloWcoThemeDark=o===THEME.DARK'));
        assert.ok(
            result.content.includes(
                'window.$zapp.setWcoTheme(window.__zaloWcoThemeDark?"#ffffff":"#000000")',
            ),
        );
        assert.doesNotMatch(result.content, /setBackgroundColor|titleBarColor/);
        assert.ok(result.content.includes('window.__zaloWcoLoginSync=__zaloWcoLoginSync'));
        assert.ok(result.content.includes('r.classList.toggle("wco-login-menu-below",l>0&&q>0)'));
        assert.ok(result.content.indexOf('useWcoThemeSync') === -1);
        assert.ok(result.content.includes(THEME_HOOK_MARKER));
        assert.ok(
            result.content.indexOf('useEffect)(()=>{if(window.$zapp') <
                result.content.indexOf('return{themeSetting'),
        );
        assert.doesNotThrow(() => new Function(result.content));
        assert.equal(patchReactContent(result.content).status, 'already');
    });

    it('owns main titlebar geometry sync and leaves AppLock injection outside WCO patch', () => {
        const result = patchWcoTitlebarContent(TITLEBAR_RENDER);
        assert.equal(result.status, 'patched');
        assert.ok(result.content.includes(WCO_TITLEBAR_SYNC_MARKER));
        assert.ok(
            result.content.includes('window.navigator&&window.navigator.windowControlsOverlay'),
        );
        assert.ok(result.content.includes('w.visible'));
        assert.ok(result.content.includes('geometrychange'));
        assert.ok(result.content.includes('new ResizeObserver'));
        assert.ok(result.content.includes('if(!this.props.isPopupWindow){'));
        assert.ok(result.content.includes('image-show__title'));
        assert.doesNotMatch(result.content, /fa-Lock_24_Line/);
        assert.doesNotThrow(() => new Function(result.content));
        assert.equal(patchWcoTitlebarContent(result.content).status, 'already');
    });

    it('fails when existing WCO markers do not match the expected patch', () => {
        const titlebar = `${TITLEBAR_RENDER}/*wco-titlebar-layout-sync*/`;
        assert.throws(
            () => patchWcoTitlebarContent(titlebar),
            /existing titlebar sync marker does not match/,
        );
        const theme = `${THEME_HOOK_MODULE}${THEME_HOOK_MARKER}`;
        assert.throws(() => patchReactContent(theme), /existing theme hook marker does not match/);
    });

    it('fails instead of upgrading a theme-hook-only intermediate bundle', () => {
        const themePatched = patchReactContent(THEME_HOOK_MODULE).content;
        assert.throws(
            () => patchReactContent(`${themePatched}${TITLEBAR_RENDER}`),
            /titlebar sync unexpectedly missing from an already patched theme bundle/,
        );
    });

    it('applies titlebar geometry sync alongside the existing WCO theme hook', () => {
        const result = patchReactContent(withThemeHook(TITLEBAR_RENDER));
        assert.equal(result.status, 'patched');
        assert.ok(result.content.includes(THEME_HOOK_MARKER));
        assert.ok(result.content.includes(WCO_TITLEBAR_SYNC_MARKER));
    });

    it('updates both WCO sides on geometrychange, tracks main-tab resize, and skips Picture Viewer', () => {
        let left = 32;
        let areaWidth = 900;
        let areaHeight = 38;
        let visible = true;
        const listeners = new Map();
        const overlayListeners = new Map();
        const frames = [];
        const observers = [];
        const makeElement = (width, classes = []) => {
            const names = new Set(classes);
            const element = {
                width,
                isConnected: false,
                style: { cssText: '' },
                classList: {
                    add: (...values) => values.forEach((value) => names.add(value)),
                    remove: (...values) => values.forEach((value) => names.delete(value)),
                    contains: (value) => names.has(value),
                    toggle: (value, force) => (force ? names.add(value) : names.delete(value)),
                },
                getBoundingClientRect: () => ({
                    width: element.width,
                    left,
                    right: left + areaWidth,
                }),
                has: (value) => names.has(value),
            };
            return element;
        };
        const titleBar = makeElement(800);
        const mainTab = makeElement(70);
        const root = makeElement(1000);
        const cssProperties = new Map();
        root.style = {
            setProperty: (key, value) => cssProperties.set(key, value),
            removeProperty: (key) => cssProperties.delete(key),
        };
        root.appendChild = (element) => {
            element.isConnected = true;
        };
        const elements = { titleBar, 'main-tab': mainTab };
        class TestResizeObserver {
            constructor(callback) {
                this.callback = callback;
                this.observed = new Set();
                observers.push(this);
            }
            observe(element) {
                this.observed.add(element);
            }
            unobserve(element) {
                this.observed.delete(element);
            }
        }
        const themes = [];
        const windowObject = {
            innerWidth: 1000,
            navigator: {
                windowControlsOverlay: {
                    get visible() {
                        return visible;
                    },
                    getTitlebarAreaRect: () => ({ height: areaHeight }),
                    addEventListener: (name, callback) => overlayListeners.set(name, callback),
                },
            },
            addEventListener: (name, callback) => listeners.set(name, callback),
            $zapp: { setWcoTheme: (color) => themes.push(color) },
            __zaloWcoThemeDark: false,
        };
        const context = {
            window: windowObject,
            document: {
                documentElement: root,
                getElementById: (id) => elements[id] || null,
                createElement: () => makeElement(0),
            },
            getComputedStyle: () => ({
                getPropertyValue: (key) => cssProperties.get(key) || '0px',
            }),
            requestAnimationFrame: (callback) => frames.push(callback),
            ResizeObserver: TestResizeObserver,
        };
        const runSync = () => vm.runInNewContext(`(()=>{${buildWcoTitlebarSync()}})()`, context);
        runSync();
        frames.shift()();
        assert.equal(root.has('wco-enabled'), true);
        assert.equal(titleBar.has('wco-main-titlebar'), true);
        assert.equal(titleBar.has('wco-left-within-main-tab'), true);
        assert.equal(titleBar.has('wco-left-overflow'), false);
        assert.equal(root.has('wco-left-present'), true);
        assert.equal(root.has('wco-right-present'), true);
        assert.equal(root.has('wco-login-menu-below'), true);
        assert.equal(
            cssProperties.get('--zalo-wco-height'),
            '38px',
            'Login offset must use the actual WCO titlebar height',
        );
        assert.equal(
            themes.at(-1),
            '#000000',
            'left WCO fitting main-tab must retain the light-theme symbol color',
        );

        left = 64;
        areaWidth = 936;
        overlayListeners.get('geometrychange')();
        assert.equal(
            titleBar.has('wco-left-within-main-tab'),
            true,
            '64px left WCO fits inside the 70px main-tab',
        );
        assert.equal(titleBar.has('wco-left-overflow'), false);
        windowObject.__zaloWcoThemeDark = true;
        overlayListeners.get('geometrychange')();
        assert.equal(themes.at(-1), '#ffffff', 'fitting left WCO must still follow dark theme');
        windowObject.__zaloWcoThemeDark = false;
        overlayListeners.get('geometrychange')();
        assert.equal(themes.at(-1), '#000000', 'fitting left WCO must return to light theme');

        left = 70;
        areaWidth = 930;
        overlayListeners.get('geometrychange')();
        assert.equal(
            titleBar.has('wco-left-within-main-tab'),
            false,
            'an exact 70px match uses the boundary layout',
        );
        assert.equal(
            titleBar.has('wco-left-overflow'),
            false,
            'equality must not be treated as overflow',
        );

        left = 96;
        areaWidth = 904;
        overlayListeners.get('geometrychange')();
        assert.equal(titleBar.has('wco-left-overflow'), true);
        assert.equal(titleBar.has('wco-left-within-main-tab'), false);
        assert.equal(root.has('wco-no-right-controls'), true, 'left-only WCO is detected');
        assert.equal(root.has('wco-right-present'), false);
        assert.equal(
            root.has('wco-login-menu-below'),
            false,
            'a menu moved to the right must not be shifted below left-side controls',
        );

        titleBar.classList.add('locked');
        elements['main-tab'] = null;
        overlayListeners.get('geometrychange')();
        assert.equal(
            titleBar.has('wco-left-overflow'),
            true,
            'lock screen keeps the overflow state when left WCO exceeds main-tab',
        );
        assert.equal(titleBar.has('wco-left-within-main-tab'), false);
        assert.equal(
            cssProperties.get('--zalo-main-tab-width'),
            '70px',
            'lock screen reuses the measured main-tab width',
        );
        elements['main-tab'] = mainTab;
        titleBar.classList.remove('locked');
        overlayListeners.get('geometrychange')();

        areaWidth = 800;
        overlayListeners.get('geometrychange')();
        assert.equal(root.has('wco-right-present'), true, 'both WCO sides are detected');
        assert.equal(
            root.has('wco-login-menu-below'),
            true,
            'a menu kept on the left must move below left-side controls when right WCO also exists',
        );

        mainTab.width = 100;
        observers[0].callback();
        assert.equal(titleBar.has('wco-left-overflow'), false);
        assert.equal(titleBar.has('wco-left-within-main-tab'), true);

        left = 100;
        listeners.get('resize')();
        assert.equal(titleBar.has('wco-left-overflow'), false);
        assert.equal(titleBar.has('wco-left-within-main-tab'), false);
        assert.equal(themes.at(-1), '#000000', 'equal width uses the normal theme color');

        left = 0;
        areaWidth = 900;
        listeners.get('resize')();
        assert.equal(root.has('wco-left-present'), false);
        assert.equal(root.has('wco-right-present'), true, 'right-only WCO is detected');
        assert.equal(root.has('wco-login-menu-below'), false);

        areaWidth = 1000;
        listeners.get('resize')();
        assert.equal(root.has('wco-left-present'), false);
        assert.equal(root.has('wco-right-present'), false, 'no WCO controls are detected');
        assert.equal(
            root.has('wco-no-right-controls'),
            true,
            'Login menu falls back to the right when neither side has WCO',
        );
        assert.equal(
            root.has('wco-login-menu-below'),
            false,
            'no controls must not shift the Login menu down',
        );

        titleBar.classList.add('image-show__title');
        observers[0].callback();
        assert.equal(titleBar.has('wco-main-titlebar'), false);
        assert.equal(titleBar.has('wco-left-overflow'), false);
        assert.equal(titleBar.has('wco-left-within-main-tab'), false);

        titleBar.classList.remove('image-show__title');
        titleBar.classList.add('locked');
        observers[0].callback();
        assert.equal(root.has('wco-enabled'), true);
        assert.equal(
            titleBar.has('wco-main-titlebar'),
            false,
            'lock screen must not use main-titlebar sizing',
        );
        assert.equal(
            titleBar.has('wco-left-within-main-tab'),
            false,
            'zero left WCO is not treated as a left-side gap',
        );

        left = 32;
        areaWidth = 968;
        elements['main-tab'] = null;
        overlayListeners.get('geometrychange')();
        assert.equal(
            titleBar.has('wco-left-within-main-tab'),
            true,
            'lock screen detects left WCO narrower than main-tab',
        );
        assert.equal(titleBar.has('wco-left-overflow'), false);
        elements['main-tab'] = mainTab;

        visible = false;
        listeners.get('resize')();
        assert.equal(root.has('wco-enabled'), false);
        assert.equal(
            root.has('wco-no-right-controls'),
            true,
            'Login falls back to right when WCO is not visible',
        );
        assert.equal(cssProperties.has('--zalo-wco-left-width'), false);
        assert.equal(cssProperties.has('--zalo-wco-right-width'), false);
        assert.equal(cssProperties.has('--zalo-wco-left-width'), false);
        assert.equal(cssProperties.has('--zalo-wco-right-width'), false);
    });

    it('discovers compact-app-pc bundles by filename pattern rather than a build hash', () => {
        const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'wco-targets-'));
        try {
            fs.writeFileSync(path.join(directory, 'compact-app-pc.new-build-hash.js'), '');
            fs.writeFileSync(path.join(directory, 'compact-app-pc.another.hash.js'), '');
            fs.writeFileSync(path.join(directory, 'default-login.js'), '');
            fs.mkdirSync(path.join(directory, 'nested'));
            fs.writeFileSync(path.join(directory, 'nested', 'compact-app-pc.nested.js'), '');
            assert.deepEqual(
                findCompactTargets(directory).map((file) => path.basename(file)),
                ['compact-app-pc.another.hash.js', 'compact-app-pc.new-build-hash.js'],
            );
        } finally {
            fs.rmSync(directory, { recursive: true, force: true });
        }
    });

    it('reuses the lazy directory listing for the login worker and WCO fallback targets', () => {
        const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'wco-lazy-targets-'));
        const lazy = path.join(directory, 'lazy');
        try {
            fs.mkdirSync(lazy);
            fs.writeFileSync(
                path.join(lazy, 'default-login-main-startup-shared-worker.hash.js'),
                '',
            );
            fs.writeFileSync(path.join(lazy, 'login-startup.hash.js'), '');
            const entries = fs.readdirSync(lazy, { withFileTypes: true });
            const readdirSync = fs.readdirSync;
            fs.readdirSync = (target, ...args) => {
                assert.notEqual(
                    path.resolve(target),
                    path.resolve(lazy),
                    'lazy root must not be scanned twice',
                );
                return readdirSync.call(fs, target, ...args);
            };
            try {
                assert.deepEqual(
                    resolveLazyLoginBundles(
                        directory,
                        entries.map((entry) => entry.name),
                    ),
                    [path.join(lazy, 'default-login-main-startup-shared-worker.hash.js')],
                );
                assert.deepEqual(
                    resolveLazyLoginBundles(directory, [
                        'default-login-main-startup-shared-worker-znotification.legacy.js',
                    ]),
                    [
                        path.join(
                            lazy,
                            'default-login-main-startup-shared-worker-znotification.legacy.js',
                        ),
                    ],
                );
                assert.deepEqual(
                    findLazyTargets(lazy, entries)
                        .map((file) => path.basename(file))
                        .sort(),
                    ['default-login-main-startup-shared-worker.hash.js'],
                );
                assert.deepEqual(findLoginStartupFallbackTargets(lazy, entries), []);
            } finally {
                fs.readdirSync = readdirSync;
            }
        } finally {
            fs.rmSync(directory, { recursive: true, force: true });
        }
    });

    it('does not mistake a neighboring React module for the theme hook', () => {
        const adjacentModules = THEME_HOOK_MODULE.replace(
            'var modules={',
            'var modules={"slider-module":function(e,t,n){const a=n("react");a.useState(0);a.useEffect(()=>{});},',
        );
        assert.equal(findThemeHookModuleId(adjacentModules), 'theme-module-v2');
    });

    it('rejects bundles without the theme-hook signature before AST discovery', () => {
        assert.throws(
            () => findThemeHookModuleId('const unrelated = "useState useEffect";'),
            /found 0/,
        );
        assert.throws(
            () => patchReactContent('const unrelated = "useState useEffect";'),
            /found 0/,
        );
    });

    it('fails when a login-startup bundle does not match the expected theme/titlebar source', () => {
        const unrelated = 'const startup = true;';
        assert.throws(
            () => patchLoginStartupContent(unrelated),
            /expected one main titlebar render method, found 0/,
        );
        assert.equal(patchLoginStartupContent(THEME_HOOK_MODULE).status, 'patched');
        assert.throws(
            () =>
                patchLoginStartupContent(
                    THEME_HOOK_MODULE +
                        THEME_HOOK_MODULE.replace(
                            'theme-module-v2',
                            'another-theme-module',
                        ).replace('theme:"dark"', 'theme:"light"'),
                ),
            /expected one unique Zalo theme hook implementation/,
        );
    });

    it('preserves standalone CLI coverage without scheduling main() as a cross-cutting rerun', () => {
        const app = fs.mkdtempSync(path.join(os.tmpdir(), 'wco-standalone-'));
        const mainDist = path.join(app, 'main-dist');
        const pcDist = path.join(app, 'pc-dist');
        const lazy = path.join(pcDist, 'lazy');
        fs.mkdirSync(mainDist, { recursive: true });
        fs.mkdirSync(lazy, { recursive: true });
        const theme = withThemeHook('');
        fs.writeFileSync(
            path.join(mainDist, 'main.js'),
            'const { ipcMain, BrowserWindow } = require("electron");',
        );
        fs.writeFileSync(
            path.join(mainDist, 'preload-render.js'),
            'const api={getAppVisibilityStatus:{apiKey:"visibility",type:h.a.REQUEST}};',
        );
        fs.writeFileSync(path.join(pcDist, 'compact-app-pc.fixture.js'), theme);
        fs.writeFileSync(
            path.join(lazy, 'default-login-main-startup-shared-worker.fixture.js'),
            theme,
        );
        const fallback = 'const loginStartup = true;';
        fs.writeFileSync(path.join(lazy, 'login-startup.fixture.js'), fallback);
        try {
            const result = spawnSync(
                process.execPath,
                [path.join('build', 'scripts', 'patches', 'patch-wco-react.js')],
                {
                    cwd: ROOT,
                    env: { ...process.env, ZALO_APP_DIR: app },
                    encoding: 'utf8',
                },
            );
            assert.equal(result.status, 0, result.stderr);
            assert.ok(
                fs.readFileSync(path.join(mainDist, 'main.js'), 'utf8').includes(IPC_CHANNEL),
            );
            assert.ok(
                fs
                    .readFileSync(path.join(mainDist, 'preload-render.js'), 'utf8')
                    .includes('setWcoTheme'),
            );
            assert.ok(
                fs
                    .readFileSync(path.join(pcDist, 'compact-app-pc.fixture.js'), 'utf8')
                    .includes(THEME_HOOK_MARKER),
            );
            assert.ok(
                fs
                    .readFileSync(
                        path.join(lazy, 'default-login-main-startup-shared-worker.fixture.js'),
                        'utf8',
                    )
                    .includes(THEME_HOOK_MARKER),
            );
            assert.equal(
                fs.readFileSync(path.join(lazy, 'login-startup.fixture.js'), 'utf8'),
                fallback,
            );
            const secondPass = spawnSync(
                process.execPath,
                [
                    '-e',
                    String.raw`
        const fs=require('node:fs'),path=require('node:path');
        const app=process.argv[1];process.env.ZALO_APP_DIR=app;
        const main=path.join(app,'main-dist','main.js'),read=fs.readFileSync;let mainReads=0;
        fs.readFileSync=function(file,...args){if(path.resolve(String(file))===main)mainReads++;return read.call(this,file,...args)};
        require('./build/scripts/patches/patch-wco-react').main().then(()=>process.stdout.write(JSON.stringify({mainReads}))).catch(error=>{process.stderr.write(error.stack);process.exitCode=1});
      `,
                    app,
                ],
                {
                    cwd: ROOT,
                    encoding: 'utf8',
                },
            );
            assert.equal(secondPass.status, 0, secondPass.stderr);
            assert.equal(
                JSON.parse(secondPass.stdout.trim().split('\n').at(-1)).mainReads,
                1,
                'idempotent standalone WCO pass must not reread main.js for final verification',
            );
            const applyPatches = require('../scripts/apply-patches');
            assert.ok(!applyPatches.CROSS_CUTTING_PATCHES.includes('patch-wco-react'));
        } finally {
            fs.rmSync(app, { recursive: true, force: true });
        }
    });

    it('falls back to full AST discovery when the theme event is nested in another closure', () => {
        const nested = THEME_HOOK_MODULE.replace(
            'const events={SETTING_UPDATED:"app_theme_setting_updated"};',
            'const events=(()=>({SETTING_UPDATED:"app_theme_setting_updated"}))();',
        );
        assert.equal(findThemeHookModuleId(nested), 'theme-module-v2');
        assert.equal(patchReactContent(nested).status, 'patched');
    });

    it('discovers the theme hook by behavior instead of a fixed webpack module ID', () => {
        assert.equal(findThemeHookModuleId(THEME_HOOK_MODULE), 'theme-module-v2');
        assert.equal(
            findThemeHookModuleId(
                `${THEME_HOOK_MODULE}${THEME_HOOK_MODULE.replace('theme-module-v2', 'another-theme-module')}`,
            ),
            'theme-module-v2',
        );
    });
});
