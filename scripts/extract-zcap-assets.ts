/**
 * extract-zcap-assets.js
 *
 * The screenshot helper's fonts, icons, and texts, taken from Zalo's own macOS
 * screenshot helper (Zalo.app/Contents/ZaloHelper.app/Contents/MacOS/ZaloCap),
 * into app/native/zcap/assets/. Nothing is committed: everything comes from
 * the DMG at build time.
 *
 * ZaloCap compiles its files in with Qt's resource system (rcc, format 3), the
 * same as ZaloCall. qInitResources_images, qInitResources_msc_icons and
 * qInitResources_text_resources each hand tree/names/data to
 * qRegisterResourceData(3, ...); the reader lives in extract-zcall-assets.js.
 */

const fs = require('fs-extra');
const path = require('path');
const logger = require('./utils/logger');

const { TEMP_DIR, APP_DIR } = require('./utils/paths');
const { x86Slice, machO, resourceTables, readTree } = require('./extract-zcall-assets');

const OUT_DIR = path.join(APP_DIR, 'native', 'zcap', 'assets');

// What the screenshot helper needs: the build fails if one is missing.
const REQUIRED = [
    'fonts/Segoe-UI-Variable-Static-Small.ttf',
    'icons/ocr.svg',
    'msc_icons/crop-icon.svg',
];

function findBinary(dir, name = 'ZaloCap') {
    if (!fs.existsSync(dir)) return null;
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
        const fullPath = path.join(dir, entry.name);
        if (entry.isDirectory()) {
            const res = findBinary(fullPath, name);
            if (res) return res;
        } else if (entry.name === name) {
            return fullPath;
        }
    }
    return null;
}

async function main(options: { outDir?: string; binary?: string } = {}) {
    const outDir = (options && options.outDir) || OUT_DIR;
    const binary = (options && options.binary) || findBinary(TEMP_DIR);

    if (!binary) {
        throw new Error(
            'ZaloCap not extracted from the DMG (temp/Zalo*/Zalo.app/Contents/ZaloHelper.app/Contents/MacOS/ZaloCap)',
        );
    }

    const b = x86Slice(fs.readFileSync(binary), 'ZaloCap');
    const m = machO(b, 'ZaloCap');
    const symbols = m.list().filter((s) => /^__Z\d+qInitResources_/.test(s.name));
    if (symbols.length === 0) throw new Error('no qInitResources functions in ZaloCap');

    const files = new Map();
    for (const symbol of symbols) {
        for (const file of readTree(b, resourceTables(b, m, symbol.name)))
            files.set(file.name, file.bytes);
    }

    const base = path.resolve(outDir);
    fs.removeSync(outDir);
    for (const [name, bytes] of files) {
        const target = path.resolve(outDir, name);
        if (!target.startsWith(base + path.sep))
            throw new Error('resource path escapes output: ' + name);
        fs.outputFileSync(target, bytes);
    }

    const missing = REQUIRED.filter((name) => !files.has(name));
    if (missing.length) throw new Error('zcap assets missing: ' + missing.join(', '));
    logger.success(`zcap assets: ${files.size} files from ZaloCap`);
}

module.exports = { main, findBinary };

if (require.main === module) {
    main().catch((e) => {
        logger.error(e.message);
        process.exit(1);
    });
}
