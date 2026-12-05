'use strict';

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawnSync } = require('node:child_process');
const { ROOT } = require('../scripts/utils/paths');

describe('offline startup grouped bundle ownership', () => {
    it('skips group-owned auth/preload reads in the orchestrator but preserves standalone behavior', () => {
        const app = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-offline-grouped-'));
        const mainDist = path.join(app, 'main-dist');
        const pc = path.join(app, 'pc-dist');
        const lazy = path.join(pc, 'lazy');
        fs.mkdirSync(mainDist, { recursive: true });
        fs.mkdirSync(lazy, { recursive: true });
        const bundle = path.join(lazy, 'default-login-main-startup-shared-worker.test.js');
        const preload = path.join(mainDist, 'preload-render.js');
        fs.writeFileSync(bundle, 'const auth = true;');
        fs.writeFileSync(preload, 'const preload = true;');
        fs.writeFileSync(path.join(mainDist, 'preload-shared-worker.js'), 'const shared = true;');
        fs.writeFileSync(path.join(pc, 'index.html'), '<html><head></head><body></body></html>');
        fs.writeFileSync(path.join(pc, 'login.html'), '<html><head></head><body></body></html>');

        const runner = String.raw`
      const fs = require('node:fs');
      const path = require('node:path');
      const app = process.env.ZALO_APP_DIR;
      const bundle = path.join(app, 'pc-dist/lazy/default-login-main-startup-shared-worker.test.js');
      const preload = path.join(app, 'main-dist/preload-render.js');
      const reads = new Map();
      const read = fs.readFileSync;
      fs.readFileSync = function(file, ...args) {
        if (file === bundle || file === preload) reads.set(file, (reads.get(file) || 0) + 1);
        return read.call(this, file, ...args);
      };
      const patch = require('./build/scripts/patches/patch-offline-startup');
      (async () => {
        const grouped = await patch.main({ skipGroupedBundle: true, skipGroupedPreload: true });
        let standaloneError = '';
        try { await patch.main(app); } catch (error) { standaloneError = error.message; }
        process.stdout.write(JSON.stringify({
          groupedPreload: grouped.preload,
          bundleReads: reads.get(bundle) || 0,
          preloadReads: reads.get(preload) || 0,
          standaloneError,
        }));
      })().catch(error => { console.error(error.stack || error); process.exitCode = 1; });
    `;
        try {
            const result = spawnSync(process.execPath, ['-e', runner], {
                cwd: ROOT,
                env: { ...process.env, ZALO_APP_DIR: app },
                encoding: 'utf8',
            });
            assert.equal(result.status, 0, result.stderr);
            const evidence = JSON.parse(result.stdout.trim().split('\n').at(-1));
            assert.equal(evidence.groupedPreload, 'grouped');
            assert.equal(
                evidence.bundleReads,
                1,
                'only the standalone invocation reads the auth bundle',
            );
            assert.equal(
                evidence.preloadReads,
                0,
                'neither invocation rereads the group-owned preload',
            );
            assert.match(evidence.standaloneError, /missing local preload guard/);
        } finally {
            fs.rmSync(app, { recursive: true, force: true });
        }
    });
});
