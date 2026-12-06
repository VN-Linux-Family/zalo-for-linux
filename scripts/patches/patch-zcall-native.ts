// @ts-nocheck
/**
 * patch-zcall-native.js
 *
 * Runs Zalo's calls on the native Linux engine (zcall-native/).
 *
 * Zalo's main process starts a call helper (ZaloCall.exe on Windows,
 * ZaloHelper.app on macOS) and talks to it over two AES-encrypted JSON
 * channels: named pipes on Windows and AF_UNIX sockets elsewhere. On Linux
 * this patch only points the helper path at app/native/zcall/zcall (the
 * prebuilt Rust engine Zalo starts and supervises itself) and keeps the
 * existing TMPDIR socket paths. Transport crypto, message handling and
 * renderer IPC are untouched; Windows and macOS keep their branches.
 *
 * The Rust engine acknowledges each received frame on the send channel and
 * accepts makeCall before init, so the former init-ordering and send-queue
 * patches are not needed.
 */

const fs = require('fs-extra');
const path = require('path');
const logger = require('../utils/logger');

const {
    ROOT,
    APP_DIR,
    APP_MAIN_DIST,
    ZCALL_DIR,
    resolvePrebuiltBinary,
} = require('../utils/paths');
const MAIN_JS = path.join(APP_MAIN_DIST, 'main.js');

// [what, from, to]: `from` is a string or a RegExp on Zalo's minified
// main-dist/main.js. `n("...")` is the bundle's require, `i` its spawn.
//
// Minifier variable names (win32 flag, ports, servers, child process)
// vary across Zalo releases. Patterns use dynamic identifier matching ([$\w]+)
// anchored to unchanging string literals/telemetry tags to remain resilient.
function getSteps() {
    return [
        [
            'unix socket paths with TMPDIR support',
            /([$\w]+)="win32"===n\("([^"]+)"\)\.platform\(\),([$\w]+)=\1\?"\\\\\\\\.\\\\pipe\\\\PipeZCallSend":"\/tmp\/socketzalosend2021",([$\w]+)=\1\?"\\\\\\\\.\\\\pipe\\\\PipeZCallRecv":"\/tmp\/socketzalorecv2021"/,
            '$1="win32"===n("$2").platform(),' +
                '$3=$1?"\\\\\\\\.\\\\pipe\\\\PipeZCallSend":(process.env.TMPDIR&&(()=>{try{a.mkdirSync(process.env.TMPDIR,{recursive:!0})}catch(_){}})(),(process.env.TMPDIR||"/tmp").replace(/\\/+$/,"")+"/socketzalosend2021"),' +
                '$4=$1?"\\\\\\\\.\\\\pipe\\\\PipeZCallRecv":(process.env.TMPDIR||"/tmp").replace(/\\/+$/,"")+"/socketzalorecv2021"',
        ],
        [
            'engine path on Linux',
            /:\(([$\w]+)=[$\w]+\(\)\?[$\w]+\.join\(__dirname,"..","native","qt-call-cap-mac","ZaloHelper\.app"\)/,
            ':("linux"===process.platform?$1=o.join(__dirname,"..","native","zcall","zcall"):($1=u()?o.join(__dirname,"..","native","qt-call-cap-mac","ZaloHelper.app")',
        ],
        [
            'engine path on Linux (close)',
            /([$\w]+=[$\w]+\.join\([$\w]+,"Contents","MacOS","ZaloCall"\)\)),([$\w]+)\}\(\);/,
            '$1),$2}();',
        ],
        // Off Windows the "sending" flag is only cleared when the helper writes on
        // the send channel, which it hardly ever does: every message after the
        // first stalled. Clear it shortly after each write.
        [
            'send queue stall',
            /,([$\w]+)=e=>\{if\(([$\w]+)\)if\(([$\w]+)\)[\s\S]{0,1000}?\3=!0,([$\w]+)\.write\(([$\w]+)\)/,
            '$&,setTimeout((()=>{$3=!1,$1($4)}),100)',
        ],
    ];
}

function foundIn(content, from) {
    if (typeof from === 'string') return content.includes(from);
    from.lastIndex = 0;
    const ok = from.test(content);
    from.lastIndex = 0;
    return ok;
}

function deployZcallBinary() {
    const rootBinary = path.join(ROOT, 'target', 'release', 'zcall');
    const localBinary = path.join(ZCALL_DIR, 'target', 'release', 'zcall');
    const fallbackBinary = fs.existsSync(rootBinary) ? rootBinary : localBinary;
    const sourceBinary = resolvePrebuiltBinary('zcall', fallbackBinary);

    const appCallDir = path.join(APP_DIR, 'native', 'zcall');
    fs.ensureDirSync(appCallDir);
    const targetBin = path.join(appCallDir, 'zcall');

    if (!fs.existsSync(sourceBinary)) {
        throw new Error(
            'Missing pre-built Rust zcall binary at: ' +
                sourceBinary +
                '. Build it with npm run build:native -- zcall.',
        );
    }
    const stat = fs.statSync(sourceBinary);
    if (!stat.isFile()) throw new Error('Rust zcall binary is not a regular file: ' + sourceBinary);
    if (sourceBinary !== targetBin) fs.copyFileSync(sourceBinary, targetBin);
    fs.chmodSync(targetBin, 0o755);
    const deployed = fs.statSync(targetBin);
    if (!deployed.isFile() || (deployed.mode & 0o111) === 0) {
        throw new Error('Deployed Rust zcall binary is not executable: ' + targetBin);
    }
    logger.success('Deployed native Rust zcall engine to ' + path.relative(ROOT, targetBin));
    return targetBin;
}

function patchMainContent(content, mainJs = MAIN_JS) {
    if (content.includes('process.env.TMPDIR')) return { content, status: 'already' };
    const steps = getSteps();
    const missing = [];
    for (const [what, from, to] of steps) {
        if (!foundIn(content, from)) {
            missing.push(what);
            continue;
        }
        content =
            typeof from === 'string' ? content.split(from).join(to) : content.replace(from, to);
    }
    if (missing.length)
        throw new Error('native call patch not applied, Zalo changed: ' + missing.join('; '));
    const vm = require('vm');
    new vm.Script(content, { filename: mainJs });
    return { content, status: 'patched' };
}

async function main(mainJs = MAIN_JS, { skipGroupedMainJs = false } = {}) {
    deployZcallBinary();
    if (skipGroupedMainJs) return true;
    if (!fs.existsSync(mainJs)) throw new Error('native call patch: main.js not found');
    const original = fs.readFileSync(mainJs, 'utf8');
    const result = patchMainContent(original, mainJs);
    if (result.content !== original) {
        fs.writeFileSync(mainJs, result.content, 'utf8');
        logger.success('native call patch applied');
    } else {
        logger.dim('native call patch already applied');
    }
    return true;
}

if (require.main === module) main(process.argv[2]);

module.exports = { main, getSteps, patchMainContent, deployZcallBinary };
