'use strict';

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawnSync } = require('node:child_process');
const { patchContent, patchStylesheetContent, patchStylesheets, iterateFiles, ORIGINAL_RULE, LOGIN_TITLEBAR_RULE } = require('../scripts/patches/patch-titlebar-linux-css');
const { patchStylesheet } = require('../scripts/patches/patch-app-lock-titlebar');

describe('patch-titlebar-linux-css', () => {
  it('applies the login settings-button adjustment to the original Zalo CSS', () => {
    const result = patchContent(ORIGINAL_RULE);
    assert.equal(result.status, 'patched');
    assert.equal(result.content, ORIGINAL_RULE + LOGIN_TITLEBAR_RULE);
  });

  it('is idempotent for the final patched bundle', () => {
    const first = patchContent(ORIGINAL_RULE);
    const second = patchContent(first.content);
    assert.equal(second.status, 'already');
    assert.equal(second.content, first.content);
  });

  it('fails closed if the original Zalo CSS rule changes', () => {
    assert.throws(() => patchContent('.titlebar{left:70px}'), /expected original Zalo titlebar rule not found/);
  });

  it('preserves the standalone CLI contract without requiring or applying App Lock CSS', () => {
    const app = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-titlebar-cli-'));
    const pcDist = path.join(app, 'pc-dist');
    fs.mkdirSync(pcDist);
    const stylesheet = path.join(pcDist, 'compact-app-pc.fixture.css');
    fs.writeFileSync(stylesheet, ORIGINAL_RULE);
    try {
      const result = spawnSync(process.execPath, ['scripts/patches/patch-titlebar-linux-css.js'], {
        cwd: path.resolve(__dirname, '..'),
        env: { ...process.env, ZALO_APP_DIR: app },
        encoding: 'utf8',
      });
      assert.equal(result.status, 0, result.stderr);
      assert.equal(fs.readFileSync(stylesheet, 'utf8'), patchContent(ORIGINAL_RULE).content);
      assert.doesNotMatch(fs.readFileSync(stylesheet, 'utf8'), /app-lock-titlebar/);
    } finally {
      fs.rmSync(app, { recursive: true, force: true });
    }
  });

  it('walks nested CSS files lazily without materializing a path list', () => {
    const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-titlebar-css-'));
    try {
      fs.mkdirSync(path.join(directory, 'nested'));
      fs.writeFileSync(path.join(directory, 'root.css'), 'root');
      fs.writeFileSync(path.join(directory, 'nested', 'child.css'), 'child');
      fs.writeFileSync(path.join(directory, 'nested', 'ignored.js'), 'ignored');
      assert.deepEqual([...iterateFiles(directory, '.css')].map(file => path.relative(directory, file)).sort(), [
        'nested/child.css', 'root.css',
      ]);
    } finally {
      fs.rmSync(directory, { recursive: true, force: true });
    }
  });

  it('applies Linux titlebar and App Lock CSS in their original order in one file pass', () => {
    const result = patchStylesheetContent(ORIGINAL_RULE, 'compact-app-pc.test.css', true);
    assert.equal(result.titlebarTarget, true);
    assert.equal(result.appLockTarget, true);
    assert.equal(result.content, patchStylesheet(ORIGINAL_RULE + LOGIN_TITLEBAR_RULE).content);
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
    for (const file of files) fs.writeFileSync(file, file.includes('unrelated') ? 'unchanged' : ORIGINAL_RULE);
    const reads = new Map(), writes = new Map(), readdir = new Map();
    const readFileSync = fs.readFileSync, writeFileSync = fs.writeFileSync, readdirSync = fs.readdirSync;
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
        titlebarTargets: 4, compactAppLockCss: true, defaultLoginAppLockCss: true,
      });
      assert.deepEqual([...reads.values()], [1, 1, 1, 1, 1]);
      assert.equal(writes.size, 4);
      assert.ok([...writes.values()].every(count => count === 1));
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
    assert.deepEqual([...reads.values()], [1, 1, 1, 1, 1]);
    assert.equal(writes.size, 0, 'the second pass must not rewrite patched stylesheets');
    assert.equal(readdir.get(directory), 1);
    assert.equal(readdir.get(nested), 1);
  });
});
