// @ts-nocheck
'use strict';

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const path = require('path');
const { ROOT, BUILD_DIR } = require('../scripts/utils/paths');
const logger = require(path.join(__dirname, '..', 'scripts', 'utils', 'logger'));

describe('Scripts & Patches Integration', () => {
    it('loads logger and invokes logging methods without error', () => {
        assert.strictEqual(typeof logger.info, 'function');
        assert.strictEqual(typeof logger.warn, 'function');
        assert.strictEqual(typeof logger.error, 'function');
        assert.strictEqual(typeof logger.success, 'function');
        assert.strictEqual(typeof logger.dim, 'function');
    });

    it('validates that all patch scripts in scripts/patches load and export main', () => {
        const patchesDir = path.join(BUILD_DIR, 'scripts', 'patches');
        const files = fs.readdirSync(patchesDir).filter((f) => f.endsWith('.js'));

        assert.ok(files.length >= 25, `Expected >= 25 patch files, got ${files.length}`);

        for (const file of files) {
            const fullPath = path.join(patchesDir, file);
            const mod = require(fullPath);
            assert.strictEqual(
                typeof mod.main,
                'function',
                `${file} does not export main function`,
            );
        }
    });

    it('does not rewrite the main bundle when the notification badge patch is already current', () => {
        const patch = require(
            path.join(__dirname, '..', 'scripts', 'patches', 'patch-notification-badge'),
        );
        const first = patch.patchContent('const main = true;');
        assert.equal(first.status, 'patched');
        assert.ok(first.content.includes(patch.PATCH_START));
        const second = patch.patchContent(first.content);
        assert.equal(second.status, 'already');
        assert.equal(second.content, first.content);
    });

    it('does not append the Linux exclusion repeatedly in the os-sys-info main guard', () => {
        const patch = require(
            path.join(__dirname, '..', 'scripts', 'patches', 'patch-os-sys-info'),
        );
        const source = 'if ("win32"!==process.platform&&"darwin"!==process.platform) loadNative();';
        const first = patch.patchMainContent(source);
        assert.equal(first.status, 'patched');
        const second = patch.patchMainContent(first.content);
        assert.equal(second.status, 'already');
        assert.equal(second.content, first.content);
    });

    it('extracts OCR seed key dynamically via signature scan when zocr-host.exe is present', () => {
        const patchZocr = require(
            path.join(__dirname, '..', 'scripts', 'patches', 'patch-zocr-runtime'),
        );
        assert.strictEqual(typeof patchZocr.extractKey, 'function');

        // Search for any extracted zocr-host.exe in temp directory
        const tempDir = path.join(ROOT, 'temp');
        let binaryPath = null;
        if (fs.existsSync(tempDir)) {
            const findBinary = (dir) => {
                for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
                    const full = path.join(dir, entry.name);
                    if (entry.isDirectory()) {
                        const found = findBinary(full);
                        if (found) return found;
                    } else if (entry.name === 'zocr-host.exe') {
                        return full;
                    }
                }
                return null;
            };
            binaryPath = findBinary(tempDir);
        }

        if (binaryPath && fs.existsSync(binaryPath)) {
            const data = fs.readFileSync(binaryPath);
            const keys = patchZocr.extractKey(data);
            assert.ok(keys.seed_key, 'Missing seed_key');
            assert.strictEqual(
                keys.seed_key.length,
                64,
                'seed_key must be 32 bytes (64 hex characters)',
            );
            assert.ok(keys.text_digest_key, 'Missing text_digest_key');
            assert.strictEqual(
                keys.text_digest_key.length,
                64,
                'text_digest_key must be sha256 hex',
            );
        }
    });

    it('injects the generic plugin registry and reactive Settings slot into the PC bundle', () => {
        const patch = require(
            path.join(__dirname, '..', 'scripts', 'patches', 'patch-plugin-component-registry'),
        );
        const source = [
            'var n={},e={};function i(t){if(n[t])return n[t].exports;var a=n[t]={i:t,l:!1,exports:{}};e[t].call(a.exports,a,a.exports,i);a.l=!0;return a.exports;}',
            'i.e=function(){return Promise.resolve([])},i.m=e,i.c=n,i.d=function(){};',
            'function Settings(){const te=[];const Y="";Object(s.a.useState)(0);Object(s.a.useEffect)(()=>{},[]);const re=te.find(({id:e})=>Y.startsWith(e));let se=te.map(({id:e})=>e);}',
        ].join('\n');
        const result = patch.patchContent(source);
        assert.equal(result.status, 'patched');
        assert.match(result.content, /registerComponent\(spec\)/);
        assert.match(result.content, /typeof component\.render==="function"\|\|component\.type/);
        assert.match(result.content, /typeof wrapped\.render==="function"\|\|wrapped\.type/);
        assert.match(result.content, /wrapped===component/);
        assert.match(result.content, /subscribeSlot\(slot,listener\)/);
        assert.match(result.content, /updateSlot\(slot,id,updates\)/);
        assert.match(result.content, /__pluginSettingsRevision/);
        assert.match(result.content, /const runtimes=new Set/);
        assert.match(result.content, /for\(const runtime of runtimes\)/);
        assert.match(result.content, /runtimes.add\(runtime\)/);
        assert.match(result.content, /i\.m=e,i\.c=n,i\.d=/);
        assert.match(
            result.content,
            /window\.ZaloPluginRegistry&&window\.ZaloPluginRegistry\.attach\(i\)/,
        );
        assert.equal(patch.patchContent(result.content).status, 'already');
        assert.throws(
            () =>
                patch.patchContent(
                    result.content.replace(
                        'applyModule(a,t,i)',
                        'applyModule(__zaloPluginModule,t,i)',
                    ),
                ),
            /intermediate patch/,
        );
    });

    it('patches large PC bundles through compact runtime and Settings AST scopes', () => {
        const patch = require(
            path.join(__dirname, '..', 'scripts', 'patches', 'patch-plugin-component-registry'),
        );
        const padding = `/*${'x'.repeat(1024 * 1024)}*/`;
        const runtime =
            '(function(){var cache={},factories={};function requireModule(id){if(cache[id])return cache[id].exports;var module=cache[id]={exports:{}};factories[id].call(module.exports,module,module.exports,requireModule);return module.exports;}requireModule.e=()=>Promise.resolve([]),requireModule.m=factories,requireModule.c=cache,requireModule.d=()=>{};})();';
        const settings =
            '(function(){function SettingsPanel(){const menuItems=[];const prefix="";Object(hooks.useState)(0);Object(hooks.useEffect)(()=>{},[]);const active=menuItems.find(({id:entryId})=>prefix.startsWith(entryId));return menuItems;}})();';
        const source = padding + runtime + settings;
        const result = patch.patchContent(source);
        assert.equal(result.status, 'patched');
        assert.match(
            result.content,
            /window\.ZaloPluginRegistry&&window\.ZaloPluginRegistry\.attach\(requireModule\)/,
        );
        assert.match(result.content, /__pluginSettingsRevision/);
        assert.equal(patch.patchContent(result.content).status, 'already');
    });

    it('retains a webpack runtime attached before its module cache is initialized', () => {
        const patch = require(
            path.join(__dirname, '..', 'scripts', 'patches', 'patch-plugin-component-registry'),
        );
        const window = {};
        require('node:vm').runInNewContext(patch.INJECT, { window, console });

        const runtime = function webpackRequire() {};
        window.ZaloPluginRegistry.attach(runtime);
        runtime.c = { cached: { exports: { NativeControl() {} }, l: true } };

        const seen = [];
        window.ZaloPluginRegistry.registerModuleHook({
            id: 'runtime-cache-late-init-test',
            match: () => true,
            transform: (_module, id) => seen.push(id),
        });

        assert.deepEqual(seen, ['cached']);
    });

    it('discovers randomized webpack and Settings aliases from AST structure', () => {
        const patch = require(
            path.join(__dirname, '..', 'scripts', 'patches', 'patch-plugin-component-registry'),
        );
        const source = [
            'const cache9={},factories7={};function require42(idX){if(cache9[idX])return cache9[idX].exports;const mod3=cache9[idX]={exports:{}};factories7[idX].call(mod3.exports,mod3,mod3.exports,require42);return mod3.exports;}',
            'require42.m=factories7;require42.c=cache9;require42.d=()=>{};',
            'function SettingsPanel(){const menuItems8=[];const prefix6="";Object(reactHooks5.core.useState)(0);Object(reactHooks5.core.useEffect)(()=>{},[]);const active2=menuItems8.find(({id:entry4})=>prefix6.startsWith(entry4));return menuItems8;}',
            '(()=>{const nestedCache={},nestedFactories={};function nestedRequire(nestedId){if(nestedCache[nestedId])return nestedCache[nestedId].exports;const nestedModule=nestedCache[nestedId]={exports:{}};nestedFactories[nestedId].call(nestedModule.exports,nestedModule,nestedModule.exports,nestedRequire);return nestedModule.exports;}nestedRequire.m=nestedFactories;nestedRequire.c=nestedCache;})();',
        ].join('\n');
        const result = patch.patchContent(source);
        assert.equal(result.status, 'patched');
        assert.match(result.content, /applyModule\(mod3,idX,require42\)/);
        assert.match(result.content, /attach\(require42\)/);
        assert.match(result.content, /reactHooks5\.core\.useState/);
        assert.match(result.content, /menuItems8\.some/);
        assert.equal(patch.patchContent(result.content).status, 'already');
    });

    it('covers the dedicated lazy entry points with randomized runtime names and idempotence', () => {
        const patch = require(
            path.join(__dirname, '..', 'scripts', 'patches', 'patch-plugin-component-registry'),
        );
        const runtime = [
            'const cache8={},factories6={};function require37(moduleKey){if(cache8[moduleKey])return cache8[moduleKey].exports;const module9=cache8[moduleKey]={exports:{}};factories6[moduleKey].call(module9.exports,module9,module9.exports,require37);return module9.exports;}',
            'require37.e=()=>Promise.resolve([]),require37.m=factories6,require37.c=cache8,require37.d=()=>{};',
        ].join('\n');
        const settings =
            'function SettingsPanel(){const menuEntries4=[];const activePrefix2="";Object(hooks8.useState)(0);Object(hooks8.useEffect)(()=>{},[]);const activeEntry=menuEntries4.find(({id:entryId})=>activePrefix2.startsWith(entryId));return menuEntries4;}';

        const lazy = patch.patchLazyContent(runtime + '\n' + settings);
        assert.equal(lazy.status, 'patched');
        assert.equal(lazy.content.split(patch.MARKER).length - 1, 1);
        assert.match(lazy.content, /menuEntries4\.some/);
        assert.match(lazy.content, /hooks8\.useState/);
        assert.equal(patch.patchLazyContent(lazy.content).status, 'already');
        assert.throws(
            () =>
                patch.patchLazyContent(
                    lazy.content.replace(
                        'applyModule(module9,moduleKey,require37)',
                        'applyModule(__zaloPluginModule,moduleKey,require37)',
                    ),
                ),
            /intermediate patch/,
        );

        const worker = patch.patchLazyWorkerContent(runtime);
        assert.equal(worker.status, 'patched');
        assert.equal(worker.content.split(patch.MARKER).length - 1, 1);
        assert.equal(patch.patchLazyWorkerContent(worker.content).status, 'already');
        assert.throws(
            () =>
                patch.patchLazyWorkerContent(
                    worker.content.replace(
                        'applyModule(module9,moduleKey,require37)',
                        'applyModule(__zaloPluginModule,moduleKey,require37)',
                    ),
                ),
            /intermediate patch/,
        );
    });

    it('merges registered Settings slots after the native menu array is initialized', () => {
        const patch = require(
            path.join(__dirname, '..', 'scripts', 'patches', 'patch-plugin-component-registry'),
        );
        const source = [
            'const cache9={},factories7={};function require42(idX){if(cache9[idX])return cache9[idX].exports;const mod3=cache9[idX]={exports:{}};factories7[idX].call(mod3.exports,mod3,mod3.exports,require42);return mod3.exports;}',
            'require42.m=factories7;require42.c=cache9;require42.d=()=>{};',
            'function SettingsPanel(){const menuItems8=[];const prefix6="";Object(reactHooks5.core.useState)(0);Object(reactHooks5.core.useEffect)(()=>{},[]);const active2=menuItems8.find(({id:entry4})=>prefix6.startsWith(entry4));return menuItems8;}',
        ].join('\n');
        const result = patch.patchContent(source);
        const window = {};
        const context = {
            window,
            console,
            reactHooks5: {
                core: { useState: () => [0, () => {}], useEffect: (effect) => effect() },
            },
        };
        require('node:vm').runInNewContext(result.content, context);
        window.ZaloPluginRegistry.registerSlot('settings-menu', {
            id: 'advanced-settings',
            title: 'Advanced Settings',
            icon: 'settings',
            content: 'panel',
        });

        const menu = context.SettingsPanel();
        assert.deepEqual(
            Array.from(menu, (item) => item.id),
            ['advanced-settings'],
        );
        assert.equal(menu[0].title, 'Advanced Settings');
        assert.equal(menu[0].content, 'panel');
    });

    it('scopes webpack runtime publication matching to its enclosing IIFE block', () => {
        const patch = require(
            path.join(__dirname, '..', 'scripts', 'patches', 'patch-plugin-component-registry'),
        );
        const source = [
            '(function bootstrap(global){',
            'var cache={},factories={};',
            'function requireModule(id){if(cache[id])return cache[id].exports;var module=cache[id]={exports:{}};factories[id].call(module.exports,module,module.exports,requireModule);return module.exports;}',
            'requireModule.e=function(){return Promise.resolve([])},requireModule.m=factories,requireModule.c=cache,requireModule.d=function(){};',
            '})(this);',
        ].join('');
        const result = patch.patchRenderContent(source);
        assert.equal(result.status, 'patched');
        assert.equal(result.content.split(patch.MARKER).length - 1, 1);
        assert.match(result.content, /applyModule\(module,id,requireModule\)/);
        assert.match(result.content, /attach\(requireModule\)/);
        assert.equal(patch.patchRenderContent(result.content).status, 'already');
    });

    it('runs the main webpack module hook before returning exports and initializes uncached native modules', () => {
        const patch = require(
            path.join(__dirname, '..', 'scripts', 'patches', 'patch-plugin-component-registry'),
        );
        const source = [
            'var n={},e={boot:function(m){m.exports={ready:true}},"1ZEA":function(m){m.exports={a:function NativeInput(){}}}};',
            'function i(t){if(n[t])return n[t].exports;var a=n[t]={i:t,l:!1,exports:{}};e[t].call(a.exports,a,a.exports,i);a.l=!0;return a.exports;}',
            'i.e=function(){return Promise.resolve([])},i.m=e,i.c=n,i.d=function(){};',
            'function Settings(){const te=[];const Y="";Object(s.a.useState)(0);Object(s.a.useEffect)(()=>{},[]);const re=te.find(({id:e})=>Y.startsWith(e));let se=te.map(({id:e})=>e);}',
        ].join('\n');
        const result = patch.patchContent(source);
        const window = {};
        const context = { window, console, setTimeout, clearTimeout };
        require('node:vm').runInNewContext(result.content + '\ni("boot");', context);
        const found = [];
        window.ZaloPluginRegistry.registerComponent({
            id: 'native-input-runtime-test',
            moduleMatch: (id) => id === '1ZEA',
            match: (component) => component.name === 'NativeInput',
            wrap: (component, metadata) => {
                found.push(metadata.moduleId);
                return component;
            },
        });
        assert.deepEqual(found, ['1ZEA']);
        assert.equal(typeof context.i, 'function');
        assert.match(
            result.content,
            /e\[t\]\.call\(a\.exports,a,a\.exports,i\),window\.ZaloPluginRegistry&&window\.ZaloPluginRegistry\.applyModule\(a,t,i\);a\.l=!0/,
        );
        assert.doesNotMatch(
            result.content,
            /return e\[t\]\.call\(a\.exports,a,a\.exports,i\),a\.l=!0,a\.exports;i\.m=e/,
        );
    });

    it('attaches the registry to the renderer bootstrap runtime before lazy chunks register factories', () => {
        const patch = require(
            path.join(__dirname, '..', 'scripts', 'patches', 'patch-plugin-component-registry'),
        );
        const source = [
            'var r={},e={boot:function(m){m.exports={ready:true}},"1ZEA":function(m){m.exports={a:function NativeInput(){}}}};',
            'function c(t){if(r[t])return r[t].exports;var a=r[t]={i:t,l:!1,exports:{}};e[t].call(a.exports,a,a.exports,c);a.l=!0;return a.exports;}',
            'c.e=function(){return Promise.all([])},c.m=e,c.c=r,c.d=function(){};',
        ].join('\n');
        const result = patch.patchRenderContent(source);
        const window = {};
        const context = { window, console, setTimeout, clearTimeout, Promise };
        require('node:vm').runInNewContext(result.content + '\nc("boot");', context);
        const seen = [];
        window.ZaloPluginRegistry.registerComponent({
            id: 'render-native-input-runtime-test',
            moduleMatch: (id) => id === '1ZEA',
            match: (component) => component.name === 'NativeInput',
            wrap: (component, metadata) => {
                seen.push(metadata.moduleId);
                return component;
            },
        });
        assert.deepEqual(seen, ['1ZEA']);
        assert.match(
            result.content,
            /window\.ZaloPluginRegistry&&window\.ZaloPluginRegistry\.attach\(c\)/,
        );
        assert.match(
            result.content,
            /window\.ZaloPluginRegistry&&window\.ZaloPluginRegistry\.applyModule\(a,t,c\)/,
        );
    });

    it('patches the render bootstrap bundle independently and idempotently', () => {
        const patch = require(
            path.join(__dirname, '..', 'scripts', 'patches', 'patch-plugin-component-registry'),
        );
        const os = require('node:os');
        const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-render-registry-'));
        try {
            const filename = path.join(temp, 'render.test.js');
            fs.writeFileSync(
                filename,
                [
                    'var r={},e={boot:function(m){m.exports={ready:true}}};',
                    'function c(t){if(r[t])return r[t].exports;var a=r[t]={i:t,l:!1,exports:{}};e[t].call(a.exports,a,a.exports,c);a.l=!0;return a.exports;}',
                    'c.e=function(){return Promise.resolve([])},c.m=e,c.c=r,c.d=function(){};',
                ].join('\n'),
            );
            const entries = fs.readdirSync(temp);
            const readdirSync = fs.readdirSync;
            fs.readdirSync = (directory, ...args) => {
                assert.notEqual(
                    path.resolve(directory),
                    path.resolve(temp),
                    'render target lookup must reuse the group listing',
                );
                return readdirSync.call(fs, directory, ...args);
            };
            let first;
            try {
                first = patch.patchRenderBundle(temp, entries);
            } finally {
                fs.readdirSync = readdirSync;
            }
            assert.equal(first.status, 'patched');
            assert.match(
                fs.readFileSync(filename, 'utf8'),
                /ZaloPluginRegistry&&window\.ZaloPluginRegistry\.attach\(c\)/,
            );
            assert.equal(patch.patchRenderBundle(temp).status, 'already');
        } finally {
            fs.rmSync(temp, { recursive: true, force: true });
        }
    });

    it('patches compact, render and lazy Settings entry points idempotently through main(directory)', () => {
        const patch = require(
            path.join(__dirname, '..', 'scripts', 'patches', 'patch-plugin-component-registry'),
        );
        const os = require('node:os');
        const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-main-registry-'));
        const runtime = [
            'var cache={},factories={};function req(id){if(cache[id])return cache[id].exports;var mod=cache[id]={exports:{}};factories[id].call(mod.exports,mod,mod.exports,req);return mod.exports;}',
            'req.m=factories,req.c=cache,req.d=function(){};',
        ].join('\n');
        const settings =
            'function Settings(){const te=[];const prefix="";Object(React.useState)(0);Object(React.useEffect)(()=>{},[]);const active=te.find(({id:key})=>prefix.startsWith(key));return te;}';
        try {
            fs.mkdirSync(path.join(temp, 'lazy'));
            fs.writeFileSync(
                path.join(temp, 'compact-app-pc.fixture.js'),
                runtime + '\n' + settings,
            );
            fs.writeFileSync(path.join(temp, 'render.fixture.js'), runtime);
            fs.writeFileSync(
                path.join(temp, 'lazy', 'default-login-main-startup-shared-worker.fixture.js'),
                runtime + '\n' + settings,
            );

            const first = patch.main(temp);
            assert.equal(first.status, 'patched');
            assert.equal(first.renderStatus, 'patched');
            for (const file of [
                path.join(temp, 'compact-app-pc.fixture.js'),
                path.join(temp, 'render.fixture.js'),
                path.join(temp, 'lazy', 'default-login-main-startup-shared-worker.fixture.js'),
            ]) {
                const content = fs.readFileSync(file, 'utf8');
                assert.equal(content.split(patch.MARKER).length - 1, 1);
                new (require('node:vm').Script)(content);
            }

            const second = patch.main(temp);
            assert.equal(second.status, 'already');
            assert.equal(second.renderStatus, 'already');
        } finally {
            fs.rmSync(temp, { recursive: true, force: true });
        }
    });

    it('patches the lazy-login webpack runtime and registers Advanced Settings in its menu', () => {
        const patch = require(
            path.join(__dirname, '..', 'scripts', 'patches', 'patch-plugin-component-registry'),
        );
        const source = [
            'const t={};function n(a){const s=t[a];if(void 0!==s)return s.exports;const i=t[a]={exports:{}};e[a].call(i.exports,i,i.exports,n);return i.exports}n.d=(e,t)=>{};',
            'function Settings(){const te=[];const Q="";Object(o.a.useState)(0);Object(o.a.useEffect)(()=>{},[]);const ie=te.find(({id:e})=>Q.startsWith(e));let oe=te.map(({id:e})=>e);}',
        ].join('');
        const result = patch.patchContent(source);
        assert.equal(result.status, 'patched');
        assert.match(
            result.content,
            /n\.c=t;n\.m=e;window\.ZaloPluginRegistry&&window\.ZaloPluginRegistry\.attach\(n\)/,
        );
        assert.match(result.content, /ZaloPluginRegistry\.applyModule\(i,a,n\)/);
        assert.match(result.content, /__pluginSettingsRevision/);
        assert.match(result.content, /const runtimes=new Set/);
        assert.match(result.content, /for\(const runtime of runtimes\)/);
        assert.match(result.content, /runtimes.add\(runtime\)/);
        assert.equal(patch.patchContent(result.content).status, 'already');
    });

    it('batches XDG before Flatpak in compact-app-preload without changing standalone behavior', () => {
        const flatpak = require('../scripts/patches/patch-flatpak-file-transfer');
        const xdg = require('../scripts/patches/patch-xdg-user-dirs');
        const original = xdg.patchXdgUserDirs;
        const source = 'getDefaultZaloReceivedFiles createAppPathManager';
        try {
            xdg.patchXdgUserDirs = (content) => content + '|xdg';
            const expected = flatpak.patchFlatpakFileTransfer(source + '|xdg', true);
            const optimized = flatpak.patchBundleContent(source, 'compact-app-preload.js', {
                batchXdg: true,
            });
            assert.equal(optimized.content, expected);
            assert.equal(optimized.xdgStatus, 'patched');
            assert.equal(flatpak.patchFlatpakFileTransfer(source, true).includes('|xdg'), false);
        } finally {
            xdg.patchXdgUserDirs = original;
        }
    });

    it('does not count an XDG-only change as a Flatpak transformation', () => {
        const flatpak = require('../scripts/patches/patch-flatpak-file-transfer');
        const xdg = require('../scripts/patches/patch-xdg-user-dirs');
        const originalXdg = xdg.patchXdgUserDirs;
        const source = flatpak.patchFlatpakFileTransfer(
            'getDefaultZaloReceivedFiles createAppPathManager',
            true,
        );
        try {
            xdg.patchXdgUserDirs = (content) =>
                content.includes('|xdg') ? content : `${content}|xdg`;
            const result = flatpak.patchBundleContent(source, 'compact-app-preload.js', {
                batchXdg: true,
            });
            assert.equal(result.status, 'patched');
            assert.equal(result.xdgStatus, 'patched');
            assert.equal(result.flatpakStatus, 'already');
            assert.equal(result.flatpakChanged, false);
        } finally {
            xdg.patchXdgUserDirs = originalXdg;
        }
    });

    it('transforms zocr runtime source using AST with @ast-grep/napi', () => {
        const patchZocr = require(
            path.join(__dirname, '..', 'scripts', 'patches', 'patch-zocr-runtime'),
        );
        assert.strictEqual(typeof patchZocr.patch, 'function');

        const sampleSnippet = `
      Ce=["zocr-host.exe","onnxruntime.dll"];
      function getPath(e){return (0,$.join)(e,"zocr-host.exe")}
      function We(e,r){return e?(0,$.join)(r,"plugins","ocr"):(0,$.join)(Ze,"runtime")}
      switch(K){case"win32":switch(G){case"x64":break;default:k=new Error("err")}break;}
      function Ie(){return K==="win32"?ke()?"os-32bit":null:null}
      if(K==="win32"){let{engine:t,pipeTransport:i}=gr(e);return Tr.set(t,i),t}
    `;
        const patched = patchZocr.patch(sampleSnippet);
        assert.ok(
            patched.includes('process.platform==="linux"'),
            'Should insert linux platform support',
        );
        assert.ok(patched.includes('zocr-host'), 'Should replace executable name');
        assert.ok(patched.includes('__dirname,"../../ocr"'), 'Should redirect host runtime dir');
    });
});
