'use strict';

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawnSync } = require('node:child_process');
const patch = require('../scripts/patches/patch-zcall-callgate');
const { ROOT } = require('../scripts/utils/paths');

describe('zcall callgate idempotency', () => {
    it('does not scan the lazy directory when a group imports the patch module', () => {
        const app = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-callgate-import-scan-'));
        const lazy = path.join(app, 'pc-dist', 'lazy');
        fs.mkdirSync(lazy, { recursive: true });
        fs.writeFileSync(path.join(lazy, 'default-login-main-startup-shared-worker.hash.js'), '');
        const runner = String.raw`
      const fs = require('node:fs');
      const path = require('node:path');
      const lazy = path.join(process.env.ZALO_APP_DIR, 'pc-dist', 'lazy');
      const original = fs.readdirSync;
      let scans = 0;
      fs.readdirSync = function(target, ...args) { if (path.resolve(target) === lazy) scans++; return original.call(this, target, ...args); };
      const patch = require('./build/scripts/patches/patch-zcall-callgate');
      const importScans = scans;
      const targets = patch.getGlobTargets();
      process.stdout.write(JSON.stringify({ importScans, cliScans: scans - importScans, targets }));
    `;
        try {
            const result = spawnSync(process.execPath, ['-e', runner], {
                cwd: ROOT,
                env: { ...process.env, ZALO_APP_DIR: app },
                encoding: 'utf8',
            });
            assert.equal(result.status, 0, result.stderr);
            const evidence = JSON.parse(result.stdout.trim().split('\n').at(-1));
            assert.equal(evidence.importScans, 0);
            assert.equal(evidence.cliScans, 1);
            assert.ok(
                evidence.targets.some((target) =>
                    target.endsWith('default-login-main-startup-shared-worker.hash.js'),
                ),
            );
        } finally {
            fs.rmSync(app, { recursive: true, force: true });
        }
    });

    it('keeps call defaults untouched and does not duplicate the Linux kernel guard', () => {
        const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-callgate-partial-'));
        const file = path.join(dir, 'compact-app-pc.test.js');
        fs.writeFileSync(
            file,
            `${patch.PATCHED};const config={enableCall:!1,enableTag:!0,enableVideoCall:!1};`,
        );
        const runner = String.raw`require('./build/scripts/patches/patch-zcall-callgate').main().catch(error => { console.error(error.stack || error); process.exitCode = 1; });`;
        try {
            const result = spawnSync(process.execPath, ['-e', runner], {
                cwd: ROOT,
                env: { ...process.env, ZALO_CALLGATE_PATCH_FILE: file },
                encoding: 'utf8',
            });
            assert.equal(result.status, 0, result.stderr);
            const output = fs.readFileSync(file, 'utf8');
            assert.equal(output.split('"linux"!==$znode.os.platform()').length - 1, 1);
            assert.match(output, /enableCall:!1,enableTag:!0,enableVideoCall:!1/);
        } finally {
            fs.rmSync(dir, { recursive: true, force: true });
        }
    });

    it('owns the call UI gates and SQLite call settings moved out of the network patch', () => {
        const bundle = [
            'canUseIpcCall(){return x.default.enable_ipc_call&&x}',
            'isSupport(){return!!x.default.enable_mac_call&&(x.default.enableCall&&x)}',
            'isSupportVideoCall(){return this.isSupport()&&x.default.enableVideoCall}',
            'd.default.enable_ipc_call=t.setttings.features.enable_ipc_call;',
            'd.default.enable_mac_call=t.setttings.features.enable_mac_call;',
            'd.default.enable_group_call_for_user=t.setttings.features.enable_group_call_for_user;',
            'd.default.enable_group_call_entry_for_group=t.setttings.features.enable_group_call_entry_for_group;',
            'enable_group_call_for_user:0,enable_group_call_entry_for_group:0',
        ].join('');
        const patched = patch.patchCallBundleContent(bundle);
        assert.ok(
            patched.content.includes('canUseIpcCall(){return x.default.enable_ipc_call&&x}'),
            'call gate methods stay native',
        );
        assert.ok(patched.content.includes('d.default.enable_ipc_call=!0;'));
        assert.ok(patched.content.includes('d.default.enable_mac_call=!0;'));
        assert.ok(patched.content.includes('d.default.enable_group_call_for_user=!0;'));
        assert.ok(
            patched.content.includes(
                'enable_group_call_for_user:1,enable_group_call_entry_for_group:1',
            ),
        );
        assert.equal(patch.patchCallBundleContent(patched.content).changed, false);

        const renderer =
            'try{let e=1==t.settings.chat.enable_call;Xe.enableCall=e}catch(e){}' +
            'try{let e=1==t.settings.chat.enable_video_call;Xe.enableVideoCall=e}catch(e){}';
        assert.equal(
            patch.patchCallBundleContent(renderer).content,
            'try{let e=1==t.settings.chat.enable_call;Xe.enableCall=!0}catch(e){}' +
                'try{let e=1==t.settings.chat.enable_video_call;Xe.enableVideoCall=!0}catch(e){}',
        );

        const preload = [
            'try{let t=1==e.settings.chat.enable_call;rt.enableCall=t}catch(ft){}',
            'try{let t=1==e.settings.chat.enable_video_call;rt.enableVideoCall=t}catch(ft){}',
            'enable_group_call_for_user:0,enable_group_call_entry_for_group:0',
        ].join('');
        const preloadPatched = patch.patchPreloadSqliteContent(preload);
        assert.equal(
            preloadPatched.content,
            [
                'try{let t=1==e.settings.chat.enable_call;rt.enableCall=!0}catch(ft){}',
                'try{let t=1==e.settings.chat.enable_video_call;rt.enableVideoCall=!0}catch(ft){}',
                'enable_group_call_for_user:1,enable_group_call_entry_for_group:1',
            ].join(''),
        );
        assert.equal(patch.patchPreloadSqliteContent(preloadPatched.content).changed, false);
    });
});
