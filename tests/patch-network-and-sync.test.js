'use strict';

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawnSync } = require('node:child_process');

describe('network and sync bundle I/O', () => {
  it('exposes byte-stable, idempotent transforms for existing PC and main groups', () => {
    const patch = require('../scripts/patches/patch-network-and-sync-fix');
    const source = [
      'case"transfer_msg":a.ModuleContainer.resolve(b.SyncController).isFeatureEnabled()?c._processSync2Ctrl(d[e]):f.SyncMessageController.handleTransferAfterLoginCtrlEvents(d[e]);break;',
      'networkConnected(){this.getStateNetwork()!==u.CONNECTED&&foo();const n=()=>{this.getStateNetwork()===u.CHECKING?x:y};t<=0?(this.getStateNetwork()===u.CONNECTED?x:y);',
      'this.stateCur=u.NOT_SET;canUseIpcCall(){return x.default.enable_ipc_call&&x}isSupport(){return!!x.default.enable_mac_call&&(x.default.enableCall&&x)}isSupportVideoCall(){return this.isSupport()&&x.default.enableVideoCall}',
    ].join('');
    const pc = patch.patchPcBundleContent(source);
    assert.equal(pc.changed, true);
    patch.verifyPcBundleContent(pc.content, 'fixture.js');
    assert.ok(pc.content.includes('case"transfer_msg":f.SyncMessageController.handleTransferAfterLoginCtrlEvents(d[e]);break;'));
    assert.ok(pc.content.includes('networkConnected(){this.stateCur!==u.CONNECTED&&'));
    assert.equal(patch.patchPcBundleContent(pc.content).changed, false);

    const login = patch.patchDefaultLoginContent(source);
    patch.verifyPcBundleContent(login.content, 'login.js');
    assert.ok(login.content.includes('this.stateCur=u.CONNECTED'));
    assert.equal(patch.patchDefaultLoginContent(login.content).changed, false);

    const mainSource = 'const a=!1,s="--backupdata",c="ABORT_BACKING_UP_FOR_ALL_SESSION",l="CREATE_BACKING_UP_FOR_NO_SESSION";const u=!1}';
    const main = patch.patchMainContent(mainSource);
    patch.verifyMainContent(main.content);
    assert.equal(patch.patchMainContent(main.content).changed, false);
  });

  it('reuses PC/lazy listings and verifies the content already read by each patch pass', () => {
    const app = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-network-sync-io-'));
    const pc = path.join(app, 'pc-dist');
    const lazy = path.join(pc, 'lazy');
    const mainDist = path.join(app, 'main-dist');
    fs.mkdirSync(lazy, { recursive: true });
    fs.mkdirSync(mainDist, { recursive: true });
    const content = {
      [path.join(pc, 'compact-app-pc.hash.js')]: 'isSupport(){return !0} isSupportVideoCall(){return !0} canUseIpcCall(){return !0}',
      [path.join(pc, 'search-worker.hash.js')]: 'const search = true;',
      [path.join(pc, 'sync-v2-sub-worker.hash.js')]: 'const sync = true;',
      [path.join(lazy, 'default-login-main-startup-shared-worker.hash.js')]: 'isSupport(){return !0} isSupportVideoCall(){return !0} canUseIpcCall(){return !0}',
      [path.join(mainDist, 'preload-sqlite.js')]: 'x.settings.chat.enable_call;rt.enableCall=!0}x.settings.chat.enable_video_call;rt.enableVideoCall=!0}cross_setting:{enable:!0,',
      [path.join(mainDist, 'main.js')]: 'const a=!0,b="--backupdata",c="ABORT_BACKING_UP_FOR_ALL_SESSION",d="CREATE_BACKING_UP_FOR_NO_SESSION";const e=!0',
      [path.join(mainDist, 'utility-process-sqlite.js')]: 'const a=!0,b="--backupdata",c="ABORT_BACKING_UP_FOR_ALL_SESSION",d="CREATE_BACKING_UP_FOR_NO_SESSION";const e=!0',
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
      require('./scripts/patches/patch-network-and-sync-fix').main().then(() => {
        process.stdout.write(JSON.stringify({ pcScans, lazyScans, reads }));
      }).catch(error => { console.error(error.stack || error); process.exitCode = 1; });
    `;
    try {
      const result = spawnSync(process.execPath, ['-e', runner], {
        cwd: path.resolve(__dirname, '..'),
        env: { ...process.env, ZALO_APP_DIR: app },
        encoding: 'utf8',
      });
      assert.equal(result.status, 0, result.stderr);
      const evidence = JSON.parse(result.stdout.trim().split('\n').at(-1));
      assert.equal(evidence.pcScans, 1);
      assert.equal(evidence.lazyScans, 1);
      assert.deepEqual(Object.values(evidence.reads).sort((a, b) => a - b), Array(7).fill(1));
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
    fs.writeFileSync(path.join(mainDist, 'preload-sqlite.js'),
      'x.settings.chat.enable_call;rt.enableCall=!0}x.settings.chat.enable_video_call;rt.enableVideoCall=!0}cross_setting:{enable:!0,');
    fs.writeFileSync(path.join(mainDist, 'utility-process-sqlite.js'),
      'const a=!0,b="--backupdata",c="ABORT_BACKING_UP_FOR_ALL_SESSION",d="CREATE_BACKING_UP_FOR_NO_SESSION";const e=!0');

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
      require('./scripts/patches/patch-network-and-sync-fix').main({ skipGroupedTargets: true }).then(() => {
        process.stdout.write(JSON.stringify({ reads }));
      }).catch(error => { console.error(error.stack || error); process.exitCode = 1; });
    `;
    try {
      const result = spawnSync(process.execPath, ['-e', runner], {
        cwd: path.resolve(__dirname, '..'),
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
