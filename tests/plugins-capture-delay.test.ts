'use strict';

const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const delay = require('../plugins/capture-delay');

function withSettings(settings) {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'zcap-delay-'));
    if (settings)
        fs.writeFileSync(path.join(dir, 'zalo-linux-settings.json'), JSON.stringify(settings));
    const app = { getPath: () => dir };
    return { dir, app };
}

test('reads zcapDelayWithZalo or zcapDelayWithoutZalo by capture mode', () => {
    const { dir, app } = withSettings({ zcapDelayWithZalo: 250, zcapDelayWithoutZalo: 700 });
    try {
        assert.equal(delay.readDelay(app, true), 250);
        assert.equal(delay.readDelay(app, false), 700);
    } finally {
        fs.rmSync(dir, { recursive: true, force: true });
    }
});

test('ignores plugin-era keys and clamps values', () => {
    const { dir, app } = withSettings({
        screenshotDelayWithZalo: 900,
        screenshotDelayWithoutZalo: 900,
        zcapDelayWithoutZalo: 99999,
    });
    try {
        assert.equal(delay.readDelay(app, true), 0);
        assert.equal(delay.readDelay(app, false), delay.MAX_DELAY_MS);
        assert.equal(delay.readDelay({ getPath: () => path.join(dir, 'missing') }, true), 0);
    } finally {
        fs.rmSync(dir, { recursive: true, force: true });
    }
});

test('install publishes the delay for the patched Zalo bundle', () => {
    const { dir, app } = withSettings({ zcapDelayWithZalo: 42 });
    try {
        delay.install({ app });
        assert.equal(global.__zcapDelayMs(true), 42);
        assert.equal(global.__zcapDelayMs(false), 0);
    } finally {
        delete global.__zcapDelayMs;
        fs.rmSync(dir, { recursive: true, force: true });
    }
});
