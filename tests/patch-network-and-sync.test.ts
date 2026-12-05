// @ts-nocheck
'use strict';

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawnSync } = require('node:child_process');
const { ROOT } = require('../scripts/utils/paths');

describe('network and sync bundle I/O', () => {
    it('exposes byte-stable, idempotent transforms for existing PC and main groups', () => {
        const patch = require('../scripts/patches/patch-network-and-sync-fix');
        const source = [
            'case"transfer_msg":a.ModuleContainer.resolve(b.SyncController).isFeatureEnabled()?c._processSync2Ctrl(d[e]):f.SyncMessageController.handleTransferAfterLoginCtrlEvents(d[e]);break;',
            'networkConnected(){this.getStateNetwork()!==u.CONNECTED&&foo();const n=()=>{this.getStateNetwork()===u.CHECKING?x:y};t<=0?(this.getStateNetwork()===u.CONNECTED?x:y);',
            'this.stateCur=u.NOT_SET;canUseIpcCall(){return x.default.enable_ipc_call&&x}isSupport(){return!!x.default.enable_mac_call&&(x.default.enableCall&&x)}isSupportVideoCall(){return this.isSupport()&&x.default.enableVideoCall}',
            'isFeatureEnabled(){return this.syncConfigService.isFeatureEnabled()}isFeatureEnabledBySyncSource(e){return this.syncConfigService.isFeatureEnabledBySyncSource(e)}',
            'isFeatureEnabled(){return c.key("enabled").boolean}function i(){return!!a.default.tfa.enable}',
            'Xy7.getItem("off_socket")&&(Q2.setttings.features.socket={enable_chat_socket:!1})Q2.isDisabled(){return!l.default.socket.enable_chat_socket||this._isDisable}',
            'cross_setting:{offFeature:!1,isMobileSupport:!1,cfTimeout:180,noti_center_config:{disable:1,max_other_tab:100,',
            't.setttings.features.hasOwnProperty("noti_center_config")&&(d.default.noti_center_config=Object(i.a)(Object(i.a)({},d.default.noti_center_config),t.setttings.features.noti_center_config))',
        ].join('');
        const pc = patch.patchPcBundleContent(source);
        assert.equal(pc.changed, true);
        patch.verifyPcBundleContent(pc.content, 'fixture.js');
        assert.ok(
            pc.content.includes(
                'case"transfer_msg":a.ModuleContainer.resolve(b.SyncController).isFeatureEnabled()?c._processSync2Ctrl(d[e]):f.SyncMessageController.handleTransferAfterLoginCtrlEvents(d[e]);break;',
            ),
            'routing is left to Zalo',
        );
        assert.ok(
            pc.content.includes(
                'isFeatureEnabled(){return this.syncConfigService.isFeatureEnabled()}',
            ),
        );
        assert.ok(pc.content.includes('function i(){return!0}'));
        assert.ok(
            pc.content.includes('canUseIpcCall(){return x.default.enable_ipc_call&&x}'),
            'call gates stay with callgate',
        );
        assert.ok(
            pc.content.includes('networkConnected(){this.getStateNetwork()!==u.CONNECTED&&'),
            'network state methods stay native',
        );
        assert.ok(
            pc.content.includes('noti_center_config.disable=0'),
            'server config cannot re-enable the bell',
        );
        assert.ok(
            pc.content.includes(
                'Q2.setttings.features.socket=Object.assign({},Q2.setttings.features.socket,{enable_chat_socket:!0})',
            ),
        );
        assert.ok(
            pc.content.includes(
                'isDisabled(){return!l.default.socket.enable_chat_socket||this._isDisable}',
            ),
            'socket state machine stays native',
        );
        assert.equal(patch.patchPcBundleContent(pc.content).changed, false);

        const login = patch.patchDefaultLoginContent(source);
        patch.verifyPcBundleContent(login.content, 'login.js');
        assert.ok(login.content.includes('this.stateCur=u.NOT_SET'), 'state reset stays native');
        assert.equal(patch.patchDefaultLoginContent(login.content).changed, false);

        const mainSource =
            'const a=!1,s="--backupdata",c="ABORT_BACKING_UP_FOR_ALL_SESSION",l="CREATE_BACKING_UP_FOR_NO_SESSION";const u=!1}';
        const main = patch.patchMainContent(mainSource);
        patch.verifyMainContent(main.content);
        assert.equal(patch.patchMainContent(main.content).changed, false);

        const service =
            'const Gpe=-1,Vpe={[`${Kge}`]:!1,[`${$ge}`]:!1,[`${Qge}`]:!0,' +
            'isEnable(){const e=this.config.get("cross_setting.offFeature"),t=this.config.get("cross_setting.enable");return!e&&t}' +
            'isFeatureEnabled(){return this.remoteConfig.key(Kge).value}' +
            'isFeatureEnabledBySyncSource(e){if(!this.isFeatureEnabled())return!1;switch(e){default:return!0}}';
        const startup = patch.patchStartupContent(service);
        assert.ok(
            startup.content.includes(
                'const Gpe=-1,Vpe={[`${Kge}`]:!0,[`${$ge}`]:!1,[`${Qge}`]:!0,',
            ),
            'V2 flag enabled',
        );
        assert.ok(startup.content.includes('isEnable(){return !0}'), 'V1 UI gate enabled');
        assert.ok(
            startup.content.includes('isFeatureEnabled(){return this.remoteConfig.key(Kge).value}'),
            'method stays native',
        );
        assert.ok(
            startup.content.includes(
                'isFeatureEnabledBySyncSource(e){if(!this.isFeatureEnabled())',
            ),
            'source gate stays native',
        );
        assert.equal(patch.patchStartupContent(startup.content).changed, false);
    });

    it('reuses PC/lazy listings and verifies the content already read by each patch pass', () => {
        const app = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-network-sync-io-'));
        const pc = path.join(app, 'pc-dist');
        const lazy = path.join(pc, 'lazy');
        const mainDist = path.join(app, 'main-dist');
        fs.mkdirSync(lazy, { recursive: true });
        fs.mkdirSync(mainDist, { recursive: true });
        const bundleSource =
            'case"transfer_msg":a.ModuleContainer.resolve(b.SyncController).isFeatureEnabled()?c._processSync2Ctrl(d[e]):f.SyncMessageController.handleTransferAfterLoginCtrlEvents(d[e]);break;' +
            'isFeatureEnabled(){return c.key("enabled").boolean}function i(){return!!a.default.tfa.enable}';
        const content = {
            [path.join(pc, 'compact-app-pc.hash.js')]: bundleSource,
            [path.join(pc, 'search-worker.hash.js')]: 'const search = true;',
            [path.join(pc, 'sync-v2-sub-worker.hash.js')]: 'const sync = true;',
            [path.join(lazy, 'default-login-main-startup-shared-worker.hash.js')]: bundleSource,
            [path.join(mainDist, 'preload-sqlite.js')]: 'cross_setting:{enable:!0,',
            [path.join(mainDist, 'main.js')]:
                'const a=!0,b="--backupdata",c="ABORT_BACKING_UP_FOR_ALL_SESSION",d="CREATE_BACKING_UP_FOR_NO_SESSION";const e=!0',
            [path.join(mainDist, 'utility-process-sqlite.js')]:
                'const a=!0,b="--backupdata",c="ABORT_BACKING_UP_FOR_ALL_SESSION",d="CREATE_BACKING_UP_FOR_NO_SESSION";const e=!0',
        };
        for (const [file, source] of Object.entries(content)) fs.writeFileSync(file, source);

        const runner = String.raw`
      const fs = require('node:fs');
      const path = require('node:path');
      const app = process.env.ZALO_APP_DIR;
      const pc = path.join(app, 'pc-dist');
      const lazy = path.join(pc, 'lazy');
      const originalRead = fs.readFileSync, originalReaddir = fs.readdirSync;
      const reads = Object.create(null);
      let pcScans = 0, lazyScans = 0;
      fs.readdirSync = function(dir, ...args) {
        if (path.resolve(dir) === pc) pcScans++;
        if (path.resolve(dir) === lazy) lazyScans++;
        return originalReaddir.call(this, dir, ...args);
      };
      fs.readFileSync = function(file, ...args) {
        if (typeof file === 'string' && path.resolve(file).startsWith(app + path.sep)) {
          const key = path.relative(app, file);
          reads[key] = (reads[key] || 0) + 1;
        }
        return originalRead.call(this, file, ...args);
      };
      require('./build/scripts/patches/patch-network-and-sync-fix').main().then(() => {
        process.stdout.write(JSON.stringify({ pcScans, lazyScans, reads }));
      }).catch(error => { console.error(error.stack || error); process.exitCode = 1; });
    `;
        try {
            const result = spawnSync(process.execPath, ['-e', runner], {
                cwd: ROOT,
                env: { ...process.env, ZALO_APP_DIR: app },
                encoding: 'utf8',
            });
            assert.equal(result.status, 0, result.stderr);
            const evidence = JSON.parse(result.stdout.trim().split('\n').at(-1));
            assert.equal(evidence.pcScans, 1);
            assert.equal(evidence.lazyScans, 1);
            assert.deepEqual(
                Object.values(evidence.reads).sort((a, b) => a - b),
                Array(7).fill(1),
            );
        } finally {
            fs.rmSync(app, { recursive: true, force: true });
        }
    });

    it('skips group-owned bundles in the orchestrator while retaining standalone patch targets', async () => {
        const app = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-network-sync-grouped-'));
        const pc = path.join(app, 'pc-dist');
        const lazy = path.join(pc, 'lazy');
        const mainDist = path.join(app, 'main-dist');
        fs.mkdirSync(lazy, { recursive: true });
        fs.mkdirSync(mainDist, { recursive: true });
        const grouped = [
            path.join(pc, 'compact-app-pc.hash.js'),
            path.join(pc, 'search-worker.hash.js'),
            path.join(pc, 'sync-v2-sub-worker.hash.js'),
            path.join(lazy, 'default-login-main-startup-shared-worker.hash.js'),
            path.join(mainDist, 'main.js'),
        ];
        for (const file of grouped) fs.writeFileSync(file, 'group-owned');
        fs.writeFileSync(
            path.join(mainDist, 'preload-sqlite.js'),
            'x.settings.chat.enable_call;rt.enableCall=!0}x.settings.chat.enable_video_call;rt.enableVideoCall=!0}cross_setting:{enable:!0,',
        );
        fs.writeFileSync(
            path.join(mainDist, 'utility-process-sqlite.js'),
            'const a=!0,b="--backupdata",c="ABORT_BACKING_UP_FOR_ALL_SESSION",d="CREATE_BACKING_UP_FOR_NO_SESSION";const e=!0',
        );

        const runner = String.raw`
      const fs = require('node:fs');
      const path = require('node:path');
      const app = process.env.ZALO_APP_DIR;
      const grouped = new Set([
        path.join(app, 'pc-dist', 'compact-app-pc.hash.js'),
        path.join(app, 'pc-dist', 'search-worker.hash.js'),
        path.join(app, 'pc-dist', 'sync-v2-sub-worker.hash.js'),
        path.join(app, 'pc-dist', 'lazy', 'default-login-main-startup-shared-worker.hash.js'),
        path.join(app, 'main-dist', 'main.js'),
      ]);
      const read = fs.readFileSync;
      const reads = [];
      fs.readFileSync = function(file, ...args) { if (grouped.has(path.resolve(file))) reads.push(path.resolve(file)); return read.call(this, file, ...args); };
      require('./build/scripts/patches/patch-network-and-sync-fix').main({ skipGroupedTargets: true }).then(() => {
        process.stdout.write(JSON.stringify({ reads }));
      }).catch(error => { console.error(error.stack || error); process.exitCode = 1; });
    `;
        try {
            const result = spawnSync(process.execPath, ['-e', runner], {
                cwd: ROOT,
                env: { ...process.env, ZALO_APP_DIR: app },
                encoding: 'utf8',
            });
            assert.equal(result.status, 0, result.stderr);
            assert.deepEqual(JSON.parse(result.stdout.trim().split('\n').at(-1)).reads, []);
        } finally {
            fs.rmSync(app, { recursive: true, force: true });
        }
    });
});
