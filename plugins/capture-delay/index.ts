'use strict';

// Zalo's own capture flow knows whether the window is hidden, so it asks this
// process for the delay before each `zalo:capture`. The patched bundle calls
// `global.__zcapDelayMs(withZalo)` right before spawning the helper.
const { createStore } = require('../advanced-settings/store');

const MAX_DELAY_MS = 10000;

function readDelay(app, withZalo) {
    try {
        const settings = createStore(app.getPath('userData')).read();
        const value = withZalo ? settings.zcapDelayWithZalo : settings.zcapDelayWithoutZalo;
        if (!Number.isFinite(value) || value <= 0) return 0;
        return Math.min(Math.round(value), MAX_DELAY_MS);
    } catch (_) {
        return 0;
    }
}

function install({ app }) {
    global.__zcapDelayMs = (withZalo) => readDelay(app, withZalo !== false);
}

module.exports = { install, readDelay, MAX_DELAY_MS };
