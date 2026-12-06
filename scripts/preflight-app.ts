'use strict';

const fs = require('fs');
const path = require('path');
const logger = require('./utils/logger');
const { APP_MAIN_DIST } = require('./utils/paths');
const { PLATFORM_GUARD } = require('./patches/patch-linux-guards');

const MAIN_JS = path.join(APP_MAIN_DIST, 'main.js');
const ZCALL_MARKER = 'process.env.TMPDIR';

/**
 * Markers written by apply-patches that a launchable app bundle must carry.
 * `PLATFORM_GUARD` stops Zalo's macOS codesign probe on Linux; the ZCall marker
 * proves the whole main-dist group (calls, shell, offline hooks) ran.
 */
function missingMarkers(content: string) {
    const missing = [];
    if (!content.includes(PLATFORM_GUARD)) missing.push('linux-codesign-guard');
    if (!content.includes(ZCALL_MARKER)) missing.push('zcall-native');
    return missing;
}

/**
 * Patch app/ in place when it is still the raw extracted bundle.
 * Returns true when patches were applied, false when the bundle was ready.
 */
async function ensurePatched(
    options: { applyPatches?: () => Promise<void> } = {},
): Promise<boolean> {
    const applyPatches = options.applyPatches;
    if (!fs.existsSync(MAIN_JS)) {
        throw new Error(`App bundle not found: ${MAIN_JS}. Run "npm run prepare-app" first.`);
    }
    const missing = missingMarkers(fs.readFileSync(MAIN_JS, 'utf8'));
    if (!missing.length) return false;

    logger.warn(`app/ is missing platform patches (${missing.join(', ')}); applying patches...`);
    const apply = applyPatches || require('./apply-patches').main;
    try {
        await apply();
    } catch (error) {
        const message = error instanceof Error ? error.message : String(error);
        throw new Error(`Patching app/ failed: ${message}. Run "npm run prepare-app" and retry.`);
    }
    const after = missingMarkers(fs.readFileSync(MAIN_JS, 'utf8'));
    if (after.length) {
        throw new Error(`app/ still missing platform patches after apply: ${after.join(', ')}`);
    }
    logger.success('App bundle patched');
    return true;
}

if (require.main === module) {
    ensurePatched().catch((error) => {
        logger.error('App preflight failed:', error.message);
        process.exit(1);
    });
}

module.exports = { main: ensurePatched, ensurePatched, missingMarkers };
