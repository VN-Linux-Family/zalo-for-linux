'use strict';

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawnSync } = require('node:child_process');
const {
    patchContent,
    patchWcoTitlebarStylesheet,
    patchStylesheetContent,
    patchStylesheets,
    iterateFiles,
    ORIGINAL_RULE,
    LOGIN_TITLEBAR_RULE,
    WCO_LAYOUT_MARKER,
    WCO_LAYOUT_RULE,
} = require('../scripts/patches/patch-titlebar-linux-css');
const { patchStylesheet } = require('../scripts/patches/patch-app-lock-titlebar');
const { ROOT } = require('../scripts/utils/paths');

describe('patch-titlebar-linux-css', () => {
    it('applies the login settings-button adjustment to the original Zalo CSS', () => {
        const result = patchContent(ORIGINAL_RULE);
        assert.equal(result.status, 'patched');
        assert.ok(result.content.includes(ORIGINAL_RULE + LOGIN_TITLEBAR_RULE));
        assert.ok(result.content.includes(WCO_LAYOUT_RULE));
    });

    it('is idempotent for the final patched bundle', () => {
        const first = patchContent(ORIGINAL_RULE);
        const second = patchContent(first.content);
        assert.equal(second.status, 'already');
        assert.equal(second.content, first.content);
    });

    it('fails closed if the original Zalo CSS rule changes', () => {
        assert.throws(
            () => patchContent('.titlebar{left:70px}'),
            /expected original Zalo titlebar rule not found/,
        );
    });

    it('extends overflow titlebar across the usable window without absolute stacking and keeps Login menu left by default', () => {
        const css = patchContent(ORIGINAL_RULE).content;
        assert.ok(
            css.includes(
                '--zalo-wco-left-width:0px;--zalo-wco-right-width:0px;--zalo-main-tab-width:0px',
            ),
        );
        assert.ok(
            css.includes(
                ':root.wco-enabled #titleBar.wco-left-overflow:not(.locked):not(.image-show__title){left:0!important;right:0!important;width:auto!important;max-width:none!important;box-sizing:border-box!important;position:relative!important;z-index:12!important;overflow:visible!important;padding-left:calc(var(--zalo-wco-left-width) + 16px)!important}',
            ),
        );
        assert.doesNotMatch(css, /#titleBar\.wco-left-overflow[^}]*position:absolute/);
        assert.doesNotMatch(
            WCO_LAYOUT_RULE,
            /#main-tab|nav__tabs__header/,
            'the titlebar may paint over main-tab only in its 32px row; it must not change main-tab or header layout',
        );
        assert.match(
            WCO_LAYOUT_RULE,
            /position:relative!important;z-index:12!important/,
            'overflow titlebar remains in flow and paints above main-tab',
        );
        assert.ok(
            css.includes(
                ':root.wco-enabled #titleBar.wco-main-titlebar:not(.wco-left-overflow):not(.locked):not(.image-show__title){right:0!important;box-sizing:border-box!important;width:calc(100% - 70px)!important}',
            ),
        );
        assert.doesNotMatch(
            css,
            /#titleBar\.wco-main-titlebar:not\(\.wco-left-overflow\)[^}]*width:auto/,
            'left:70px with width:auto overflows the app by the nav width; focus scrolling then hides the sidebar',
        );
        assert.ok(
            css.includes(
                ':root.wco-enabled #titleBar.wco-left-overflow:not(.locked):not(.image-show__title){left:0!important;right:0!important;width:auto!important;',
            ),
        );
        assert.doesNotMatch(
            WCO_LAYOUT_RULE,
            /width:calc\([^}]*--zalo-wco-right-width/,
            'the titlebar must reach the window right edge without subtracting the WCO width',
        );
        assert.ok(
            css.includes(
                '.login-title-bar__setting-button{left:0!important;right:auto!important;top:0!important;z-index:1000!important;pointer-events:auto!important;-webkit-app-region:no-drag!important}',
            ),
        );
        assert.ok(
            css.includes(
                '.login-title-bar__setting-button *{pointer-events:auto!important;-webkit-app-region:no-drag!important}',
            ),
        );
        assert.ok(
            css.includes(
                ':root.wco-no-right-controls .login-title-bar__setting-button{left:auto!important;right:0!important;top:0!important}',
            ),
        );
        assert.ok(
            css.includes(
                ':root.wco-login-menu-below .login-title-bar__setting-button{top:var(--zalo-wco-height,0px)!important}',
            ),
        );
        assert.doesNotMatch(css, /login-title-bar__setting-button:has\(/);
        assert.doesNotMatch(css, /\.title-name\{color:#fff!important\}/);
        assert.ok(css.includes(LOGIN_TITLEBAR_RULE));
    });

    it('accepts original Zalo Login selectors and recognizes the exact final WCO rule', () => {
        assert.equal(patchWcoTitlebarStylesheet(WCO_LAYOUT_RULE).status, 'already');
        const originalLoginCss = `${ORIGINAL_RULE}.login-title-bar__setting-button{top:0;padding:0;position:fixed;-webkit-app-region:no-drag}`;
        const patched = patchContent(originalLoginCss);
        assert.equal(patched.status, 'patched');
        assert.ok(
            patched.content.includes(
                '.login-title-bar__setting-button{top:0;padding:0;position:fixed;-webkit-app-region:no-drag}',
            ),
        );
        assert.ok(patched.content.includes(LOGIN_TITLEBAR_RULE));
    });

    it('fails when an existing WCO stylesheet marker does not match the expected patch', () => {
        const content = `${WCO_LAYOUT_MARKER}:root{--unexpected-layout:1}`;
        assert.throws(
            () => patchWcoTitlebarStylesheet(content),
            /existing WCO marker does not match/,
        );
    });

    it('accepts the original Login setting-button selector', () => {
        const originalLoginCss = `${ORIGINAL_RULE}.login-title-bar__setting-button{top:0;padding:0;position:fixed;-webkit-app-region:no-drag}`;
        const result = patchStylesheetContent(originalLoginCss, 'login-startup.test.css', true);
        assert.equal(result.titlebarTarget, true);
        assert.equal(result.appLockTarget, true);
        assert.ok(result.content.includes(LOGIN_TITLEBAR_RULE));
        assert.ok(result.content.includes(WCO_LAYOUT_RULE));
        assert.ok(result.content.includes('/* app-lock-title-layout */'));
    });

    it('preserves the standalone CLI contract without requiring or applying App Lock CSS', () => {
        const app = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-titlebar-cli-'));
        const pcDist = path.join(app, 'pc-dist');
        fs.mkdirSync(pcDist);
        const stylesheet = path.join(pcDist, 'compact-app-pc.fixture.css');
        fs.writeFileSync(stylesheet, ORIGINAL_RULE);
        try {
            const result = spawnSync(
                process.execPath,
                [path.join('build', 'scripts', 'patches', 'patch-titlebar-linux-css.js')],
                {
                    cwd: ROOT,
                    env: { ...process.env, ZALO_APP_DIR: app },
                    encoding: 'utf8',
                },
            );
            assert.equal(result.status, 0, result.stderr);
            assert.equal(fs.readFileSync(stylesheet, 'utf8'), patchContent(ORIGINAL_RULE).content);
            assert.doesNotMatch(fs.readFileSync(stylesheet, 'utf8'), /app-lock-titlebar/);
        } finally {
            fs.rmSync(app, { recursive: true, force: true });
        }
    });

    it('adds Login WCO geometry to startup CSS even when it has no main titlebar rule', () => {
        const result = patchStylesheetContent(
            '.login-startup{}',
            'default-login-startup.test.css',
            true,
        );
        assert.equal(result.titlebarTarget, false);
        assert.equal(result.appLockTarget, true);
        assert.ok(result.content.includes(LOGIN_TITLEBAR_RULE));
        assert.ok(result.content.includes(WCO_LAYOUT_RULE));
    });

    it('walks nested CSS files lazily without materializing a path list', () => {
        const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-titlebar-css-'));
        try {
            fs.mkdirSync(path.join(directory, 'nested'));
            fs.writeFileSync(path.join(directory, 'root.css'), 'root');
            fs.writeFileSync(path.join(directory, 'nested', 'child.css'), 'child');
            fs.writeFileSync(path.join(directory, 'nested', 'ignored.js'), 'ignored');
            assert.deepEqual(
                [...iterateFiles(directory, '.css')]
                    .map((file) => path.relative(directory, file))
                    .sort(),
                ['nested/child.css', 'root.css'],
            );
        } finally {
            fs.rmSync(directory, { recursive: true, force: true });
        }
    });

    it('applies Linux titlebar and App Lock CSS in their original order in one file pass', () => {
        const result = patchStylesheetContent(ORIGINAL_RULE, 'compact-app-pc.test.css', true);
        assert.equal(result.titlebarTarget, true);
        assert.equal(result.appLockTarget, true);
        assert.equal(result.content, patchStylesheet(patchContent(ORIGINAL_RULE).content).content);
        assert.equal(patchStylesheetContent(ORIGINAL_RULE, 'nested.css').appLockTarget, false);
    });

    it('reads each stylesheet once and writes each changed stylesheet once', () => {
        const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-titlebar-css-io-'));
        const nested = path.join(directory, 'nested');
        fs.mkdirSync(nested);
        const files = [
            path.join(directory, 'compact-app-pc.test.css'),
            path.join(directory, 'default-login-startup.test.css'),
            path.join(directory, 'login-startup.test.css'),
            path.join(directory, 'unrelated.css'),
            path.join(nested, 'nested.css'),
        ];
        for (const file of files)
            fs.writeFileSync(file, file.includes('unrelated') ? 'unchanged' : ORIGINAL_RULE);
        const reads = new Map(),
            writes = new Map(),
            readdir = new Map();
        const readFileSync = fs.readFileSync,
            writeFileSync = fs.writeFileSync,
            readdirSync = fs.readdirSync;
        fs.readFileSync = (file, ...args) => {
            reads.set(file, (reads.get(file) || 0) + 1);
            return readFileSync.call(fs, file, ...args);
        };
        fs.writeFileSync = (file, ...args) => {
            writes.set(file, (writes.get(file) || 0) + 1);
            return writeFileSync.call(fs, file, ...args);
        };
        fs.readdirSync = (dir, ...args) => {
            readdir.set(dir, (readdir.get(dir) || 0) + 1);
            return readdirSync.call(fs, dir, ...args);
        };
        try {
            assert.deepEqual(patchStylesheets(directory), {
                titlebarTargets: 3,
                compactAppLockCss: true,
                defaultLoginAppLockCss: true,
            });
            assert.deepEqual([...reads.values()], [1, 1, 1]);
            assert.equal(
                reads.size,
                3,
                'only the three known top-level Zalo titlebar CSS bundles are read',
            );
            assert.equal(writes.size, 3);
            assert.ok([...writes.values()].every((count) => count === 1));
            reads.clear();
            writes.clear();
            readdir.clear();
            patchStylesheets(directory);
        } finally {
            fs.readFileSync = readFileSync;
            fs.writeFileSync = writeFileSync;
            fs.readdirSync = readdirSync;
            fs.rmSync(directory, { recursive: true, force: true });
        }
        assert.deepEqual([...reads.values()], [1, 1, 1]);
        assert.equal(reads.size, 3);
        assert.equal(writes.size, 0, 'the second pass must not rewrite patched stylesheets');
        assert.equal(readdir.get(directory), 1);
        assert.equal(
            readdir.has(nested),
            false,
            'the CSS patcher must not recursively scan unrelated directories',
        );
    });
});
