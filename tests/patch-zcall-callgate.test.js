'use strict';

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawnSync } = require('node:child_process');
const patch = require('../scripts/patches/patch-zcall-callgate');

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
      const patch = require('./scripts/patches/patch-zcall-callgate');
      const importScans = scans;
      const targets = patch.getGlobTargets();
      process.stdout.write(JSON.stringify({ importScans, cliScans: scans - importScans, targets }));
    `;
    try {
      const result = spawnSync(process.execPath, ['-e', runner], {
        cwd: path.resolve(__dirname, '..'),
        env: { ...process.env, ZALO_APP_DIR: app },
        encoding: 'utf8',
      });
      assert.equal(result.status, 0, result.stderr);
      const evidence = JSON.parse(result.stdout.trim().split('\n').at(-1));
      assert.equal(evidence.importScans, 0);
      assert.equal(evidence.cliScans, 1);
      assert.ok(evidence.targets.some(target => target.endsWith('default-login-main-startup-shared-worker.hash.js')));
    } finally {
      fs.rmSync(app, { recursive: true, force: true });
    }
  });

  it('patches remaining default toggles without duplicating an existing Linux kernel guard', () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-callgate-partial-'));
    const file = path.join(dir, 'compact-app-pc.test.js');
    fs.writeFileSync(file, `${patch.PATCHED};const config={enableCall:!1,enableTag:!0,enableVideoCall:!1};`);
    const runner = String.raw`require('./scripts/patches/patch-zcall-callgate').main().catch(error => { console.error(error.stack || error); process.exitCode = 1; });`;
    try {
      const result = spawnSync(process.execPath, ['-e', runner], {
        cwd: path.resolve(__dirname, '..'),
        env: { ...process.env, ZALO_CALLGATE_PATCH_FILE: file },
        encoding: 'utf8',
      });
      assert.equal(result.status, 0, result.stderr);
      const output = fs.readFileSync(file, 'utf8');
      assert.equal(output.split('"linux"!==$znode.os.platform()').length - 1, 1);
      assert.match(output, /enableCall:!0,enableTag:!0,enableVideoCall:!0/);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });
});
