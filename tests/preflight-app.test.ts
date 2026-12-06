'use strict';

const { test } = require('node:test');
const assert = require('node:assert');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

const { PLATFORM_GUARD } = require('../scripts/patches/patch-linux-guards');

function loadPreflight(appDir) {
    process.env.ZALO_APP_DIR = appDir;
    delete require.cache[require.resolve('../scripts/utils/paths')];
    delete require.cache[require.resolve('../scripts/preflight-app')];
    return require('../scripts/preflight-app');
}

function makeApp(mainContent) {
    const appDir = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-preflight-'));
    const mainDist = path.join(appDir, 'main-dist');
    fs.mkdirSync(mainDist, { recursive: true });
    const mainJs = path.join(mainDist, 'main.js');
    fs.writeFileSync(mainJs, mainContent, 'utf8');
    return { appDir, mainJs };
}

function patchedContent() {
    return `${PLATFORM_GUARD}global.ZCALL_ENGINE_JS = 'patched';`;
}

test('missingMarkers reports the Linux guard and native-call patch', () => {
    const { missingMarkers } = loadPreflight(process.cwd());
    assert.deepEqual(missingMarkers('raw bundle'), ['linux-codesign-guard', 'zcall-native']);
    assert.deepEqual(missingMarkers(`${PLATFORM_GUARD} ZCALL_ENGINE_JS`), []);
});

test('ensurePatched applies patches once and is idempotent afterwards', async () => {
    const { appDir, mainJs } = makeApp('raw bundle');
    const { ensurePatched } = loadPreflight(appDir);
    let calls = 0;

    let applied = await ensurePatched({
        applyPatches: async () => {
            calls++;
            fs.writeFileSync(mainJs, patchedContent(), 'utf8');
        },
    });
    assert.equal(applied, true);
    assert.equal(calls, 1);

    applied = await ensurePatched({
        applyPatches: async () => {
            calls++;
        },
    });
    assert.equal(applied, false);
    assert.equal(calls, 1);
});

test('ensurePatched rejects when patches leave markers missing', async () => {
    const { appDir } = makeApp('raw bundle');
    const { ensurePatched } = loadPreflight(appDir);

    await assert.rejects(
        ensurePatched({ applyPatches: async () => {} }),
        /still missing platform patches after apply/,
    );
});

test('ensurePatched reports a missing app bundle', async () => {
    const appDir = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-preflight-empty-'));
    const { ensurePatched } = loadPreflight(appDir);

    await assert.rejects(
        ensurePatched({ applyPatches: async () => {} }),
        /Run "npm run prepare-app"/,
    );
});
