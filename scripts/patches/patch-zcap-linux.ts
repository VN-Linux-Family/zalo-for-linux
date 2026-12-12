'use strict';

const fs = require('fs');
const path = require('path');
const logger = require('../utils/logger');

const {
    APP_MAIN_DIST,
    APP_NATIVE,
    NATIVE_ENGINES_DIR,
    ROOT,
    resolvePrebuiltBinary,
} = require('../utils/paths');
const MAIN_JS = path.join(APP_MAIN_DIST, 'main.js');

const BINARY_NAME = 'zcap';
const ZCAP_DIR = path.join(NATIVE_ENGINES_DIR, 'zcap');
const APP_ZCAP_DIR = path.join(APP_NATIVE, BINARY_NAME);

// Written by the Linux branch; its presence means the loader is already done.
const MARKER = '"native","zcap"';

// Zalo picks WithZalo/WithoutZalo before capturing but does not send the mode
// to the helper. Both the state and the capture entry point live in one
// module: wrap the capture call so it asks the host process for the delay
// before spawning the helper, after the window has been hidden.
const CAPTURE_STATE_RE = /\{([A-Za-z_$][\w$]*)=R,([A-Za-z_$][\w$]*)\([^)]*\)\}/;
const CAPTURE_CALL_RE =
    /function ([A-Za-z_$][\w$]*)\(([A-Za-z_$][\w$]*),([A-Za-z_$][\w$]*),([A-Za-z_$][\w$]*),([A-Za-z_$][\w$]*)="",([A-Za-z_$][\w$]*)=""\)\{([^}]*\.startCapture\([^}]*)\}/;
const CAPTURE_MODE_MARKER = 'global.__zcapDelayMs';

// else <e>=<d>()?<u>.join(__dirname,"..","native","qt-call-cap-mac","ZaloHelper.app"):
// <u>.join(<u>.dirname(<l>.getPath("exe")),"..","ZaloHelper.app"),
// <e>=<u>.join(<e>,"Contents","MacOS","ZaloCap");return <e>}()
const MAC_HELPER_RE = new RegExp(
    String.raw`else\s*([A-Za-z_$][\w$]*)\s*=\s*([A-Za-z_$][\w$]*)\(\)\s*\?\s*([A-Za-z_$][\w$]*)` +
        String.raw`\.join\(__dirname,\s*["']\.\.["'],\s*["']native["'],\s*["']qt-call-cap-mac["'],\s*["']ZaloHelper\.app["']\)` +
        String.raw`\s*:\s*\3\.join\(\3\.dirname\(([A-Za-z_$][\w$]*)\.getPath\(["']exe["']\)\),\s*["']\.\.["'],\s*["']ZaloHelper\.app["']\)` +
        String.raw`,\s*\1\s*=\s*\3\.join\(\1,\s*["']Contents["'],\s*["']MacOS["'],\s*["']ZaloCap["']\)\s*;\s*return\s*\1\}\(\)`,
    'g',
);

function install({ destDir = APP_ZCAP_DIR, binary = null } = {}) {
    const rootBuilt = path.join(ROOT, 'target', 'release', BINARY_NAME);
    const localBuilt = path.join(ZCAP_DIR, 'target', 'release', BINARY_NAME);
    const fallback = fs.existsSync(rootBuilt) ? rootBuilt : localBuilt;
    const source = binary || resolvePrebuiltBinary(BINARY_NAME, fallback);
    if (!source || !fs.existsSync(source)) {
        throw new Error(
            `Missing pre-built zcap binary at: ${source}. Please run "npm run build:native zcap" first.`,
        );
    }
    fs.mkdirSync(destDir, { recursive: true });
    const dest = path.join(destDir, BINARY_NAME);
    fs.copyFileSync(source, dest);
    logger.dim(`Installed zcap from ${source}`);
    return dest;
}

function buildLinuxBranch(match, helper, _isDev, join, electron) {
    const rest = match.replace(/^else\s*/, '');
    const dev = `${join}.join(__dirname,"..","native","zcap","zcap")`;
    const user = `${join}.join(${join}.dirname(${electron}.getPath("exe")),"app","native","zcap","zcap")`;
    return (
        `else if("linux"===process.platform){${helper}=${dev};` +
        `if(!require("fs").existsSync(${helper}))${helper}=${user}}` +
        `else ${rest}`
    );
}

function patchCaptureMode(content) {
    if (content.includes(CAPTURE_MODE_MARKER)) return { content, status: 'already' };
    const state = content.match(CAPTURE_STATE_RE);
    if (!state) return { content, status: 'missing' };
    const call = content.match(CAPTURE_CALL_RE);
    if (!call || call[1] !== state[2]) return { content, status: 'missing' };
    const [match, name, first, second, third, fourth, fifth, body] = call;
    const delayed =
        `function ${name}(${first},${second},${third},${fourth}="",${fifth}=""){` +
        `const __zcapRun=()=>{${body}};` +
        `const __zcapMs=global.__zcapDelayMs?global.__zcapDelayMs("WithoutZalo"!==${state[1]}):0;` +
        `__zcapMs?setTimeout(__zcapRun,__zcapMs):__zcapRun()}`;
    return { content: content.replace(match, delayed), status: 'patched' };
}

function patchContent(content) {
    let patched = content;
    let status = 'already';
    if (!content.includes(MARKER)) {
        let matched = false;
        patched = content.replace(MAC_HELPER_RE, (...args) => {
            matched = true;
            return buildLinuxBranch(args[0], args[1], args[2], args[3], args[4]);
        });
        if (!matched) {
            throw new Error('zcap loader patch not applied, Zalo changed: helper spawn path');
        }
        status = 'patched';
    }
    const mode = patchCaptureMode(patched);
    if (mode.status === 'patched') status = 'patched';
    return { content: mode.content, status, captureMode: mode.status };
}

async function main(mainJs = MAIN_JS) {
    install();
    if (!fs.existsSync(mainJs)) throw new Error('zcap loader patch: main.js not found');
    const original = fs.readFileSync(mainJs, 'utf8');
    const result = patchContent(original);
    if (result.captureMode === 'missing') {
        logger.warn(
            'zcap loader patch: Zalo changed the capture call; capture delay is not applied',
        );
    }
    if (result.content !== original) {
        fs.writeFileSync(mainJs, result.content, 'utf8');
        logger.success('zcap loader patch applied');
    } else {
        logger.dim('zcap loader patch already applied');
    }
    return true;
}

if (require.main === module) {
    main().catch((error) => {
        logger.error(error.message);
        process.exit(1);
    });
}

module.exports = { main, patchContent, install };
