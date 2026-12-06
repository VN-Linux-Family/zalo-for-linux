// @ts-nocheck
'use strict';

const fs = require('fs');
const path = require('path');
const logger = require('../utils/logger');
const { APP_MAIN_DIST } = require('../utils/paths');

// Zalo reports 23 for macOS and 25 for Linux. main.js is the bundle that
// starts the native call engine, so only its platform probe is spoofed.
const LINUX_SWITCH = 'case"LINUX":return 25;';
const MACOS_SWITCH = 'case"LINUX":return 23;';
const MAIN_JS = path.join(APP_MAIN_DIST, 'main.js');

function patchContent(content) {
    if (content.includes(MACOS_SWITCH)) return { content, status: 'already' };
    if (!content.includes(LINUX_SWITCH)) return { content, status: 'missing' };
    return { content: content.split(LINUX_SWITCH).join(MACOS_SWITCH), status: 'patched' };
}

async function main() {
    if (!fs.existsSync(MAIN_JS)) {
        logger.warn('main.js not found, skipping platform ID patch');
        return;
    }
    const content = fs.readFileSync(MAIN_JS, 'utf8');
    const result = patchContent(content);
    if (result.status === 'patched') {
        fs.writeFileSync(MAIN_JS, result.content, 'utf8');
        logger.dim('Patched call bundle platform ID (25 -> 23, macOS)');
    } else {
        logger.dim('Call bundle platform ID already reports macOS');
    }
}

if (require.main === module) {
    main();
}

module.exports = { main, patchContent, MAIN_JS, LINUX_SWITCH, MACOS_SWITCH };
