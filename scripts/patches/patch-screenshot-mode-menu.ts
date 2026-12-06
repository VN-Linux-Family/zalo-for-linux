'use strict';

const fs = require('fs');
const path = require('path');
const logger = require('../utils/logger');

const { APP_PC_DIST } = require('../utils/paths');

// Zalo's screenshot-mode menu is a selector: choosing a mode must only store
// it, never start a capture. The bundled handler also calls the capture
// starter (directly or through a React state callback), so clicking the
// checkmark spawned a screenshot. Replace the whole branch with storage plus
// the state setter.
//
// Original: n!==state?(ctl&&!ctl.isChildWindow()&&store.g.setCaptureWithZalo(user.user.userId,n),setter(n,cb=>{start(cb)})):start(n)
// Now: (ctl&&!ctl.isChildWindow()&&store.g.setCaptureWithZalo(user.user.userId,n),setter(n)/*zcap-mode-only*/)
const MODE_CALLBACK_RE =
    /([A-Za-z_$][\w$]*)!==([A-Za-z_$][\w$]*)\?\(([A-Za-z_$][\w$]*)&&!\3\.isChildWindow\(\)&&([A-Za-z_$][\w$]*)\.g\.setCaptureWithZalo\(([A-Za-z_$][\w$]*)\.user\.userId,\1\),([A-Za-z_$][\w$]*)\(\1,([A-Za-z_$][\w$]*)=>\{([A-Za-z_$][\w$]*)\(\7\)\}\)\):([A-Za-z_$][\w$]*)\(\1\)/;
const MARKER = '/*zcap-mode-only*/';
const STORAGE_CALL = '.setCaptureWithZalo(';

function modeOnly(mode, controller, storage, user, setter) {
    return (
        `(${controller}&&!${controller}.isChildWindow()&&` +
        `${storage}.g.setCaptureWithZalo(${user}.user.userId,${mode}),` +
        `${setter}(${mode})${MARKER})`
    );
}

function patchContent(content) {
    if (content.includes(MARKER)) return { content, status: 'already' };
    if (!content.includes(STORAGE_CALL)) return { content, status: 'absent' };

    if (!MODE_CALLBACK_RE.test(content)) return { content, status: 'missing' };
    const patched = content.replace(
        MODE_CALLBACK_RE,
        (match, mode, _state, controller, storage, user, setter, _callback, _start) =>
            modeOnly(mode, controller, storage, user, setter),
    );
    return { content: patched, status: 'patched' };
}

function patchFile(file) {
    const source = fs.readFileSync(file, 'utf8');
    const result = patchContent(source);
    if (result.status === 'patched') fs.writeFileSync(file, result.content);
    return result.status;
}

function main() {
    const targets = [];
    if (fs.existsSync(APP_PC_DIST)) {
        for (const name of fs.readdirSync(APP_PC_DIST)) {
            if (/^compact-app-pc\..*\.js$/.test(name)) targets.push(path.join(APP_PC_DIST, name));
        }
    }
    const lazyDir = path.join(APP_PC_DIST, 'lazy');
    if (fs.existsSync(lazyDir)) {
        for (const name of fs.readdirSync(lazyDir)) {
            if (/^default-login-main-startup-shared-worker\..*\.js$/.test(name)) {
                targets.push(path.join(lazyDir, name));
            }
        }
    }
    for (const file of targets) {
        const status = patchFile(file);
        logger.dim(`screenshot mode menu: ${path.basename(file)} ${status}`);
    }
    return targets.length > 0;
}

if (require.main === module) {
    try {
        main();
    } catch (error) {
        logger.error(error.message);
        process.exit(1);
    }
}

module.exports = { main, patchContent, MODE_CALLBACK_RE, MARKER };
