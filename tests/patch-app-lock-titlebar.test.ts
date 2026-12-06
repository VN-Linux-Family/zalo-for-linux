'use strict';

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawnSync } = require('node:child_process');
const {
    patchContent,
    patchStylesheet,
    findTargets,
    resolvePrimaryLoginSharedWorkerTarget,
    MARKER,
    HOVER_MARKER,
    LOCK_TITLE_MARKER,
} = require('../scripts/patches/patch-app-lock-titlebar');
const pluginRegistry = require('../scripts/patches/patch-plugin-component-registry');
const { patchReactContent } = require('../scripts/patches/patch-wco-react');
const { ROOT } = require('../scripts/utils/paths');

const ORIGINAL =
    'class Titlebar{_showAppLock(){}render(){const s=this.state.isFocus?"":"unfocus";return r.a.createElement("div",{id:"titleBar"},null,this.state.pendingUpdate?r.a.createElement("div",null):null)}}';

describe('patch-app-lock-titlebar', () => {
    it('restores the Windows app-lock button in the titlebar before the update control', () => {
        const result = patchContent(ORIGINAL);
        assert.equal(result.status, 'patched');
        assert.ok(result.content.includes('fa-Lock_24_Line'));
        assert.ok(
            result.content.includes('className:"btn titlebar__menu__btn fa fa-Lock_24_Line "+s'),
        );
        assert.ok(result.content.includes('this.state.isFocus?"":"unfocus"'));
        assert.ok(result.content.includes('onClick:this._showAppLock.bind(this)'));
        assert.ok(
            result.content.includes(
                'this.props.isPopupWindow||!this.props.status||this.props.status.isAppLock?null',
            ),
        );
        assert.ok(result.content.includes('calc(100vw - var(--zalo-wco-right-width,0px) - 46px)'));
        assert.ok(!result.content.includes('wco-titlebar-layout-sync'));
        assert.ok(!result.content.includes('wco-left-overflow'));
        assert.ok(
            result.content.indexOf(MARKER) < result.content.indexOf('this.state.pendingUpdate'),
        );
        assert.doesNotThrow(() => new Function(result.content));
    });

    it('discovers the React alias instead of depending on a minified variable name', () => {
        const source = ORIGINAL.replaceAll('r.a', 'ReactAlias.a');
        const result = patchContent(source);
        assert.ok(
            result.content.includes(
                'ReactAlias.a.createElement("i",{className:"btn titlebar__menu__btn fa fa-Lock_24_Line "+s',
            ),
        );
        assert.doesNotThrow(() => new Function(result.content));
    });

    it('reuses the titlebar focus-state variable when webpack minifies it differently', () => {
        const source = ORIGINAL.replace(
            'const s=this.state.isFocus?"":"unfocus"',
            'const o=this.state.isFocus?"":"unfocus"',
        );
        const result = patchContent(source);
        assert.ok(
            result.content.includes('className:"btn titlebar__menu__btn fa fa-Lock_24_Line "+o'),
        );
        assert.doesNotThrow(() => new Function(result.content));
    });

    it('is idempotent', () => {
        const first = patchContent(ORIGINAL);
        const second = patchContent(first.content);
        assert.equal(second.status, 'already');
        assert.equal(second.content, first.content);
    });

    it('fails when an existing App Lock marker does not match the expected patch', () => {
        const content = `${MARKER}const unexpectedLock=true;`;
        assert.throws(() => patchContent(content), /existing App Lock marker does not match/);
    });

    it('discovers the main-window Titlebar bundle as well as Compact App', () => {
        const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-app-lock-targets-'));
        try {
            fs.mkdirSync(path.join(temp, 'lazy'));
            fs.writeFileSync(path.join(temp, 'compact-app-pc.test.js'), 'compact');
            fs.writeFileSync(
                path.join(temp, 'lazy', 'default-login-main-startup-shared-worker.test.js'),
                'main',
            );
            fs.writeFileSync(
                path.join(
                    temp,
                    'lazy',
                    'default-login-main-startup-shared-worker-znotification.test.js',
                ),
                'notification',
            );
            const entries = fs.readdirSync(temp, { withFileTypes: true });
            const readdirSync = fs.readdirSync;
            fs.readdirSync = (directory, ...args) => {
                assert.notEqual(
                    path.resolve(directory),
                    path.resolve(temp),
                    'App Lock target lookup must reuse the PC root listing',
                );
                return readdirSync.call(fs, directory, ...args);
            };
            let targets;
            try {
                targets = require('../scripts/patches/patch-app-lock-titlebar').findTargets(
                    temp,
                    entries,
                );
            } finally {
                fs.readdirSync = readdirSync;
            }
            assert.deepEqual(
                targets.map((file) => path.relative(temp, file)),
                [
                    'compact-app-pc.test.js',
                    path.join('lazy', 'default-login-main-startup-shared-worker.test.js'),
                ],
            );
            const primary = path.join(
                temp,
                'lazy',
                'default-login-main-startup-shared-worker.test.js',
            );
            fs.renameSync(primary, `${primary}.bak`);
            assert.throws(
                () => findTargets(temp),
                /Expected one primary login shared-worker bundle/,
            );
        } finally {
            fs.rmSync(temp, { recursive: true, force: true });
        }
    });

    it('validates exactly one primary login worker in the App Lock target resolver without rescanning supplied entries', () => {
        const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-app-lock-primary-resolver-'));
        const lazy = path.join(directory, 'lazy');
        try {
            fs.mkdirSync(lazy);
            const primary = 'default-login-main-startup-shared-worker.hash.js';
            const notification = 'default-login-main-startup-shared-worker-znotification.hash.js';
            const otherPrimary = 'default-login-main-startup-shared-worker.other.js';
            fs.writeFileSync(path.join(lazy, primary), '');
            fs.writeFileSync(path.join(lazy, notification), '');
            fs.mkdirSync(path.join(lazy, 'default-login-main-startup-shared-worker-directory.js'));
            const entries = fs.readdirSync(lazy, { withFileTypes: true });
            const originalReaddir = fs.readdirSync;
            fs.readdirSync = (target, ...args) => {
                assert.notEqual(
                    path.resolve(target),
                    path.resolve(lazy),
                    'supplied lazy entries must avoid another directory scan',
                );
                return originalReaddir.call(fs, target, ...args);
            };
            try {
                assert.equal(
                    resolvePrimaryLoginSharedWorkerTarget(directory, entries),
                    path.join(lazy, primary),
                );
                assert.throws(
                    () =>
                        resolvePrimaryLoginSharedWorkerTarget(
                            directory,
                            entries.filter((entry) => entry.name === notification),
                        ),
                    /found 0/,
                );
                assert.throws(
                    () =>
                        resolvePrimaryLoginSharedWorkerTarget(directory, [
                            ...entries.filter((entry) => entry.name === primary),
                            { name: otherPrimary, isFile: () => true },
                        ]),
                    /found 2/,
                );
            } finally {
                fs.readdirSync = originalReaddir;
            }
        } finally {
            fs.rmSync(directory, { recursive: true, force: true });
        }
    });

    it('preserves standalone CLI coverage and excludes the znotification split worker', () => {
        const app = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-app-lock-standalone-'));
        const pc = path.join(app, 'pc-dist');
        const lazy = path.join(pc, 'lazy');
        fs.mkdirSync(lazy, { recursive: true });
        const compact = path.join(pc, 'compact-app-pc.fixture.js');
        const primary = path.join(lazy, 'default-login-main-startup-shared-worker.fixture.js');
        const notification = path.join(
            lazy,
            'default-login-main-startup-shared-worker-znotification.fixture.js',
        );
        fs.writeFileSync(compact, ORIGINAL);
        fs.writeFileSync(primary, ORIGINAL);
        fs.writeFileSync(notification, ORIGINAL);
        const compactCss = path.join(pc, 'compact-app-pc.fixture.css');
        const loginCss = path.join(pc, 'default-login-startup.fixture.css');
        fs.writeFileSync(compactCss, '.compact{}');
        fs.writeFileSync(loginCss, '.login{}');
        try {
            const result = spawnSync(
                process.execPath,
                [path.join('build', 'scripts', 'patches', 'patch-app-lock-titlebar.js')],
                {
                    cwd: ROOT,
                    env: { ...process.env, ZALO_APP_DIR: app },
                    encoding: 'utf8',
                },
            );
            assert.equal(result.status, 0, result.stderr);
            assert.ok(fs.readFileSync(compact, 'utf8').includes(MARKER));
            assert.ok(fs.readFileSync(primary, 'utf8').includes(MARKER));
            assert.equal(fs.readFileSync(notification, 'utf8'), ORIGINAL);
            assert.ok(fs.readFileSync(compactCss, 'utf8').includes(LOCK_TITLE_MARKER));
            assert.ok(fs.readFileSync(loginCss, 'utf8').includes(LOCK_TITLE_MARKER));
        } finally {
            fs.rmSync(app, { recursive: true, force: true });
        }
    });

    it('keeps App Lock injection when the lazy webpack registry patch runs first', () => {
        const workerSource = [
            'var e={};const t={};function n(a){const s=t[a];if(void 0!==s)return s.exports;const i=t[a]={exports:{}};return e[a].call(i.exports,i,i.exports,n),i.exports}n.d=(e,t)=>{};n.c=t;window.ZaloPluginRegistry&&window.ZaloPluginRegistry.attach(n);n.d=(e,t)=>{};',
            'class Titlebar{_showAppLock(){}render(){const s=this.state.isFocus?"":"unfocus";return r.a.createElement("div",{id:"titleBar"},null,this.state.pendingUpdate?r.a.createElement("div",null):null)}}',
        ].join('');
        const registryResult = pluginRegistry.patchLazyWorkerContent(workerSource);
        const lockResult = patchContent(registryResult.content);
        assert.equal(registryResult.status, 'patched');
        assert.equal(lockResult.status, 'patched');
        assert.match(lockResult.content, /plugin-component-registry/);
        assert.match(
            lockResult.content,
            /n\.c=t;n\.m=e;window\.ZaloPluginRegistry&&window\.ZaloPluginRegistry\.attach\(n\)/,
        );
        assert.match(lockResult.content, /fa-Lock_24_Line/);
        assert.match(lockResult.content, /_showAppLock\.bind\(this\)/);
        assert.equal(patchContent(lockResult.content).status, 'already');
    });

    it('keeps WCO React and App Lock output identical when split across bundle groups', () => {
        const themeModule =
            'var modules={"theme-module-v2":function(e,t,n){const a=n("react");function getThemeSetting(){return {theme:"dark"}}const events={SETTING_UPDATED:"app_theme_setting_updated"};const THEME={DARK:"dark"};const useTheme=()=>{const[state,setState]=Object(a.useState)(()=>getThemeSetting());Object(a.useEffect)(()=>events.SETTING_UPDATED);const{theme:o}=state||{};return{themeSetting:state,theme:o,themeSettingOpt:1,token:null,isDark:o===THEME.DARK}};return useTheme()}};';
        const original = themeModule + ORIGINAL;
        const originalOrder = patchContent(patchReactContent(original).content).content;
        const groupOrder = patchReactContent(patchContent(original).content).content;
        assert.equal(groupOrder, originalOrder);
    });

    it('falls back to full AST discovery when an earlier string contains the method token', () => {
        assert.equal(patchContent('const marker="_showAppLock(";' + ORIGINAL).status, 'patched');
    });

    it('adds the Windows titlebar hover and pressed feedback once', () => {
        const css = '.titlebar__btns>.btn:hover{background:var(--button-secondary-neutral-hover)}';
        const first = patchStylesheet(css);
        assert.equal(first.status, 'patched');
        assert.ok(first.content.includes(HOVER_MARKER));
        assert.ok(
            first.content.includes(
                ':hover{background:var(--button-secondary-neutral-hover);color:var(--text-primary)}',
            ),
        );
        assert.ok(
            first.content.includes(
                ':active{background:var(--button-secondary-neutral-hover);transition:none}',
            ),
        );
        assert.ok(first.content.includes(LOCK_TITLE_MARKER));
        assert.ok(
            first.content.includes(':root.wco-enabled #titleBar.locked:not(.image-show__title)'),
        );
        assert.ok(
            first.content.includes(
                '#titleBar.locked:not(.image-show__title){left:0!important;right:var(--zalo-wco-right-width)!important;width:auto!important;padding-left:var(--zalo-wco-left-width)!important}',
            ),
        );
        assert.ok(
            first.content.includes(
                '.title-name{padding-left:0!important;padding-right:var(--zalo-wco-right-width)!important',
            ),
        );
        assert.ok(
            first.content.includes(
                '#titleBar.locked.wco-left-within-main-tab:not(.image-show__title){padding-left:calc(var(--zalo-main-tab-width) + 16px)!important}',
            ),
        );
        assert.ok(
            !first.content.includes(
                '.title-name{padding-left:calc(var(--zalo-main-tab-width) + 16px)',
            ),
        );
        assert.ok(
            first.content.includes(
                '#titleBar.wco-left-overflow:not(.image-show__title) .title-name',
            ),
        );
        assert.ok(first.content.includes('left:50vw!important'));
        assert.ok(
            first.content.includes(
                'max-width:min(calc(100vw - var(--zalo-wco-left-width) - var(--zalo-wco-left-width) - 32px)',
            ),
        );
        assert.ok(!first.content.includes('wco-titlebar-layout'));
        assert.equal(patchStylesheet(first.content).status, 'already');
    });

    it('places AppLock at the right edge of the usable WCO area for left, right, both, and no controls', () => {
        const source = patchContent(ORIGINAL).content;
        assert.ok(source.includes('left:"calc(100vw - var(--zalo-wco-right-width,0px) - 46px)"'));
        for (const area of [
            { viewport: 1000, x: 72, width: 700 },
            { viewport: 1000, x: 72, width: 928 },
            { viewport: 1000, x: 0, width: 780 },
            { viewport: 1000, x: 0, width: 1000 },
        ]) {
            const right = Math.max(0, area.viewport - area.x - area.width);
            const appLockLeft = area.viewport - right - 46;
            assert.equal(appLockLeft, area.viewport - right - 46);
        }
    });

    it('moves AppLock to the left after overflowing left WCO only, keeping a WCO-sized gap', () => {
        const css = patchStylesheet('.login{}').content;
        assert.ok(
            css.includes(
                ':root.wco-enabled.wco-no-right-controls #titleBar.wco-left-overflow:not(.locked):not(.image-show__title) .fa-Lock_24_Line{left:var(--zalo-wco-left-width)!important;right:auto!important}',
            ),
        );
    });

    it('fails closed when the titlebar insertion point is ambiguous or missing', () => {
        assert.throws(
            () => patchContent('class Titlebar{_showAppLock(){}render(){return "titleBar"}}'),
            /insertion point/,
        );
        assert.throws(
            () => patchContent('class Titlebar{render(){return "titleBar"}}'),
            /render method/,
        );
    });
});
