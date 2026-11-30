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
  IPC_CHANNEL,
  MAIN_MARKER,
  THEME_HOOK_MARKER,
  findThemeHookModuleId,
  findCompactTargets,
  findLazyTargets,
  findLoginStartupFallbackTargets,
} = require('../scripts/patches/patch-wco-react');
const { resolveLazyLoginBundles } = require('../scripts/utils/paths');

const THEME_HOOK_MODULE = 'var modules={"theme-module-v2":function(e,t,n){const a=n("react");function getThemeSetting(){return {theme:"dark"}}const events={SETTING_UPDATED:"app_theme_setting_updated"};const THEME={DARK:"dark"};const useTheme=()=>{const[state,setState]=Object(a.useState)(()=>getThemeSetting());Object(a.useEffect)(()=>events.SETTING_UPDATED);const{theme:o}=state||{};return{themeSetting:state,theme:o,themeSettingOpt:1,token:null,isDark:o===THEME.DARK}};return useTheme()}};'
const withThemeHook = source => `${THEME_HOOK_MODULE}${source}`;

describe('patch-wco-react', () => {
  it('adds the main-process WCO theme IPC listener once', () => {
    const original = 'const { ipcMain, BrowserWindow } = require("electron");';
    const first = patchMainContent(original);
    assert.equal(first.status, 'patched');
    assert.ok(first.content.includes(IPC_CHANNEL));
    assert.ok(first.content.includes('setTitleBarOverlay'));
    assert.doesNotThrow(() => new vm.Script(first.content));
    assert.equal(patchMainContent(first.content).status, 'already');
  });

  it('validates WCO theme IPC colors and skips unsupported or destroyed windows', () => {
    const original = 'const { ipcMain, BrowserWindow } = require("electron");';
    const first = patchMainContent(original);
    let channel;
    let listener;
    const applied = [];
    const windows = [
      { isDestroyed: () => false, setTitleBarOverlay: value => applied.push(value) },
      { isDestroyed: () => true, setTitleBarOverlay: () => assert.fail('destroyed window must be skipped') },
      { isDestroyed: () => false, __zaloPhotoViewer: true, setTitleBarOverlay: () => assert.fail('photo viewer must be skipped') },
      { isDestroyed: () => false },
      { isDestroyed: () => false, setTitleBarOverlay: () => { throw new Error('window closed during update'); } },
    ];
    const ipcMain = { on: (name, callback) => { channel = name; listener = callback; } };
    const BrowserWindow = { getAllWindows: () => windows };
    vm.runInNewContext(first.content, { require: name => {
      assert.equal(name, 'electron');
      return { ipcMain, BrowserWindow };
    } });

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
    const original = 'const api={getAppVisibilityStatus:{apiKey:"visibility",type:h.a.REQUEST},other:{apiKey:"x",type:h.a.RAW_SEND}};';
    const result = patchPreloadContent(original);
    assert.equal(result.status, 'patched');
    assert.ok(result.content.includes(`setWcoTheme:{apiKey:"${IPC_CHANNEL}",type:h.a.RAW_SEND}`));
    assert.equal(patchPreloadContent(result.content).status, 'already');
  });

  it('preserves preload API uniqueness checks when the key appears in strings or multiple maps', () => {
    const map = '{getAppVisibilityStatus:{apiKey:"visibility",type:h.a.REQUEST}}';
    const withStringDecoy = `const marker="getAppVisibilityStatus";const api=${map};`;
    assert.match(patchPreloadContent(withStringDecoy).content, /setWcoTheme/);
    assert.throws(() => patchPreloadContent(`const first=${map};const second=${map};`), /expected one preload API map, found 2/);
  });

  it('syncs WCO from Zalo theme state inside the theme hook before titlebar render', () => {
    const result = patchReactContent(THEME_HOOK_MODULE);
    assert.equal(result.status, 'patched');
    assert.ok(result.content.includes('window.$zapp.setWcoTheme(o===THEME.DARK?\"#ffffff\":\"#000000\")'));
    assert.ok(result.content.indexOf('useWcoThemeSync') === -1);
    assert.ok(result.content.includes('__zaloWcoThemeHookSync'));
    assert.ok(result.content.indexOf('useEffect)(()=>{if(window.$zapp') < result.content.indexOf('return{themeSetting'));
    assert.doesNotThrow(() => new Function(result.content));
    assert.equal(patchReactContent(result.content).status, 'already');
  });

  it('discovers compact-app-pc bundles by filename pattern rather than a build hash', () => {
    const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'wco-targets-'));
    try {
      fs.writeFileSync(path.join(directory, 'compact-app-pc.new-build-hash.js'), '');
      fs.writeFileSync(path.join(directory, 'compact-app-pc.another.hash.js'), '');
      fs.writeFileSync(path.join(directory, 'default-login.js'), '');
      fs.mkdirSync(path.join(directory, 'nested'));
      fs.writeFileSync(path.join(directory, 'nested', 'compact-app-pc.nested.js'), '');
      assert.deepEqual(findCompactTargets(directory).map(file => path.basename(file)), [
        'compact-app-pc.another.hash.js',
        'compact-app-pc.new-build-hash.js',
      ]);
    } finally {
      fs.rmSync(directory, { recursive: true, force: true });
    }
  });

  it('reuses the lazy directory listing for the login worker and WCO fallback targets', () => {
    const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'wco-lazy-targets-'));
    const lazy = path.join(directory, 'lazy');
    try {
      fs.mkdirSync(lazy);
      fs.writeFileSync(path.join(lazy, 'default-login-main-startup-shared-worker.hash.js'), '');
      fs.writeFileSync(path.join(lazy, 'login-startup.hash.js'), '');
      const entries = fs.readdirSync(lazy, { withFileTypes: true });
      const readdirSync = fs.readdirSync;
      fs.readdirSync = (target, ...args) => {
        assert.notEqual(path.resolve(target), path.resolve(lazy), 'lazy root must not be scanned twice');
        return readdirSync.call(fs, target, ...args);
      };
      try {
        assert.deepEqual(resolveLazyLoginBundles(directory, entries.map(entry => entry.name)), [
          path.join(lazy, 'default-login-main-startup-shared-worker.hash.js'),
        ]);
        assert.deepEqual(resolveLazyLoginBundles(directory, ['default-login-main-startup-shared-worker-znotification.legacy.js']), [
          path.join(lazy, 'default-login-main-startup-shared-worker-znotification.legacy.js'),
        ]);
        assert.deepEqual(findLazyTargets(lazy, entries).map(file => path.basename(file)).sort(), [
          'default-login-main-startup-shared-worker.hash.js', 'login-startup.hash.js',
        ]);
        assert.deepEqual(findLoginStartupFallbackTargets(lazy, entries).map(file => path.basename(file)), [
          'login-startup.hash.js',
        ]);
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
      'var modules={"slider-module":function(e,t,n){const a=n("react");a.useState(0);a.useEffect(()=>{});},'
    );
    assert.equal(findThemeHookModuleId(adjacentModules), 'theme-module-v2');
  });

  it('rejects bundles without the theme-hook signature before AST discovery', () => {
    assert.throws(() => findThemeHookModuleId('const unrelated = "useState useEffect";'), /found 0/);
    assert.throws(() => patchReactContent('const unrelated = "useState useEffect";'), /found 0/);
  });

  it('keeps the login-startup fallback optional without hiding ambiguous theme hooks', () => {
    const unrelated = 'const startup = true;';
    assert.deepEqual(patchLoginStartupContent(unrelated), { content: unrelated, status: 'skipped' });
    assert.equal(patchLoginStartupContent(THEME_HOOK_MODULE).status, 'patched');
    assert.throws(() => patchLoginStartupContent(
      THEME_HOOK_MODULE + THEME_HOOK_MODULE.replace('theme-module-v2', 'another-theme-module').replace('theme:"dark"', 'theme:"light"')
    ), /expected one unique Zalo theme hook implementation/);
  });

  it('preserves standalone CLI coverage without scheduling main() as a cross-cutting rerun', () => {
    const app = fs.mkdtempSync(path.join(os.tmpdir(), 'wco-standalone-'));
    const mainDist = path.join(app, 'main-dist');
    const pcDist = path.join(app, 'pc-dist');
    const lazy = path.join(pcDist, 'lazy');
    fs.mkdirSync(mainDist, { recursive: true });
    fs.mkdirSync(lazy, { recursive: true });
    const theme = withThemeHook('');
    fs.writeFileSync(path.join(mainDist, 'main.js'), 'const { ipcMain, BrowserWindow } = require("electron");');
    fs.writeFileSync(path.join(mainDist, 'preload-render.js'), 'const api={getAppVisibilityStatus:{apiKey:"visibility",type:h.a.REQUEST}};');
    fs.writeFileSync(path.join(pcDist, 'compact-app-pc.fixture.js'), theme);
    fs.writeFileSync(path.join(lazy, 'default-login-main-startup-shared-worker.fixture.js'), theme);
    const fallback = 'const loginStartup = true;';
    fs.writeFileSync(path.join(lazy, 'login-startup.fixture.js'), fallback);
    try {
      const result = spawnSync(process.execPath, ['scripts/patches/patch-wco-react.js'], {
        cwd: path.resolve(__dirname, '..'),
        env: { ...process.env, ZALO_APP_DIR: app },
        encoding: 'utf8',
      });
      assert.equal(result.status, 0, result.stderr);
      assert.ok(fs.readFileSync(path.join(mainDist, 'main.js'), 'utf8').includes(IPC_CHANNEL));
      assert.ok(fs.readFileSync(path.join(mainDist, 'preload-render.js'), 'utf8').includes('setWcoTheme'));
      assert.ok(fs.readFileSync(path.join(pcDist, 'compact-app-pc.fixture.js'), 'utf8').includes(THEME_HOOK_MARKER));
      assert.ok(fs.readFileSync(path.join(lazy, 'default-login-main-startup-shared-worker.fixture.js'), 'utf8').includes(THEME_HOOK_MARKER));
      assert.equal(fs.readFileSync(path.join(lazy, 'login-startup.fixture.js'), 'utf8'), fallback);
      const secondPass = spawnSync(process.execPath, ['-e', String.raw`
        const fs=require('node:fs'),path=require('node:path');
        const app=process.argv[1];process.env.ZALO_APP_DIR=app;
        const main=path.join(app,'main-dist','main.js'),read=fs.readFileSync;let mainReads=0;
        fs.readFileSync=function(file,...args){if(path.resolve(String(file))===main)mainReads++;return read.call(this,file,...args)};
        require('./scripts/patches/patch-wco-react').main().then(()=>process.stdout.write(JSON.stringify({mainReads}))).catch(error=>{process.stderr.write(error.stack);process.exitCode=1});
      `, app], {
        cwd: path.resolve(__dirname, '..'),
        encoding: 'utf8',
      });
      assert.equal(secondPass.status, 0, secondPass.stderr);
      assert.equal(JSON.parse(secondPass.stdout.trim().split('\n').at(-1)).mainReads, 1,
        'idempotent standalone WCO pass must not reread main.js for final verification');
      const applyPatches = require('../scripts/apply-patches');
      assert.ok(!applyPatches.CROSS_CUTTING_PATCHES.includes('patch-wco-react'));
    } finally {
      fs.rmSync(app, { recursive: true, force: true });
    }
  });

  it('falls back to full AST discovery when the theme event is nested in another closure', () => {
    const nested = THEME_HOOK_MODULE.replace(
      'const events={SETTING_UPDATED:"app_theme_setting_updated"};',
      'const events=(()=>({SETTING_UPDATED:"app_theme_setting_updated"}))();'
    );
    assert.equal(findThemeHookModuleId(nested), 'theme-module-v2');
    assert.equal(patchReactContent(nested).status, 'patched');
  });

  it('discovers the theme hook by behavior instead of a fixed webpack module ID', () => {
    assert.equal(findThemeHookModuleId(THEME_HOOK_MODULE), 'theme-module-v2');
    assert.equal(findThemeHookModuleId(`${THEME_HOOK_MODULE}${THEME_HOOK_MODULE.replace('theme-module-v2', 'another-theme-module')}`), 'theme-module-v2');
  });

});
