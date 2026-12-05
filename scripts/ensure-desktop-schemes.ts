#!/usr/bin/env node
'use strict';

/**
 * ensure-desktop-schemes.js
 *
 * Declares the URL scheme handler in the AppDir desktop entry before the
 * AppImage is repacked. Runs from build-stage2.sh after trim-appdir.js and is
 * idempotent.
 *
 * The desktop entry ships with the app; electron-builder may already declare
 * the scheme, but quick-sharun repacks the desktop file found in the AppDir,
 * so enforce the MimeType and URL placeholder here.
 */

const fs = require('fs-extra');
const path = require('path');
const logger = require('./utils/logger');

const { DIST_DIR } = require('./utils/paths');

const DESKTOP_SCHEMES = ['zalo'];

async function ensureDesktopSchemes(appDir, schemes = DESKTOP_SCHEMES) {
    const entries = await fs.readdir(appDir).catch(() => []);
    const wanted = schemes.map((scheme) => `x-scheme-handler/${scheme}`);
    const changed = [];

    for (const entry of entries) {
        if (!entry.endsWith('.desktop')) continue;

        const full = path.join(appDir, entry);
        const original = await fs.readFile(full, 'utf8');
        let text = original;
        const mimeMatch = text.match(/^MimeType=(.*)$/m);
        const types = mimeMatch
            ? mimeMatch[1]
                  .split(';')
                  .map((type) => type.trim())
                  .filter(Boolean)
            : [];
        const missing = wanted.filter((type) => !types.includes(type));

        if (missing.length) {
            const line = `MimeType=${[...types, ...missing].join(';')};`;
            text = mimeMatch
                ? text.replace(/^MimeType=.*$/m, line)
                : text.replace(/^\[Desktop Entry\]\s*$/m, (header) => `${header}\n${line}`);
        }

        // A scheme handler without a URL placeholder never receives the link.
        if (/^Exec=/m.test(text) && !/^Exec=.*%[a-zA-Z]/m.test(text)) {
            text = text.replace(/^Exec=(.*)$/m, 'Exec=$1 %U');
        }

        if (text !== original) {
            await fs.writeFile(full, text);
            changed.push(entry);
        }
    }

    if (changed.length) {
        logger.dim(`Declared ${wanted.join(', ')} in ${changed.join(', ')}`);
    }
    return changed;
}

/**
 * @param {string} [appDir] Extracted AppDir; defaults to $APPDIR or
 *   dist/squashfs-root so the script is also runnable on its own.
 * @returns {Promise<{ changed: string[] }>}
 */
async function main(appDir) {
    const dir = path.resolve(appDir || process.env.APPDIR || path.join(DIST_DIR, 'squashfs-root'));

    if (!(await fs.pathExists(dir))) {
        logger.warn(`AppDir not found, skipping desktop schemes: ${dir}`);
        return { changed: [] };
    }

    logger.info(`Ensuring desktop schemes: ${dir}`);
    const changed = await ensureDesktopSchemes(dir);
    logger.success(
        changed.length
            ? `Updated desktop entry: ${changed.join(', ')}`
            : 'Desktop scheme already declared',
    );
    return { changed };
}

if (require.main === module) {
    main(process.argv[2]).catch((err) => {
        logger.error('ensure-desktop-schemes failed:', err.message);
        process.exit(1);
    });
}

module.exports = { main, ensureDesktopSchemes, DESKTOP_SCHEMES };
