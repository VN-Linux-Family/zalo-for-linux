/**
 * patch-download-idle-timeout.js
 *
 * Zalo's main-process downloader (the class with startTTFBTimeout/stopTTFBTimeout,
 * used for files, photos, videos and voice) has no timeout once a request is
 * on the wire: maxTTFB is optional and only covers the first byte, and the
 * DownloadEventsChannel.TimeOut watchdog only runs for downloads that set
 * options.timeOut. When the machine sleeps mid-download the connection dies
 * silently; after resume the request never errors, never finishes, and keeps
 * its slot in the download queue. Downloads and opening full-size photos then
 * do nothing until Zalo is restarted.
 *
 * Add an idle watchdog to that class: every response and data chunk refreshes
 * a timestamp, and when nothing has arrived for DOWNLOAD_IDLE_MS (wall clock,
 * so a suspend counts) the download is aborted with Zalo's own download
 * timeout error. The UI then shows a failed download that can be retried.
 * ZALO_DOWNLOAD_IDLE_MS overrides the limit at runtime.
 */

const fs = require('fs');
const path = require('path');
const logger = require('../utils/logger');
const { APP_MAIN_DIST } = require('../utils/paths');

const FILES = ['main.js', 'compact-app.js'];
const DOWNLOAD_IDLE_MS = 60000;
const MARKER = '__zflIdleWatch';

// stopTTFBTimeout runs on every data chunk; ping on response and end.
const START = '}startTTFBTimeout(){';
const STOP = '}stopTTFBTimeout(){';
const PING = '}ping(){';
// cleanUp() alone is a method of several classes; this is the downloader's.
const CLEANUP = '}cleanUp(){this.clean||(this.clean=!0,';
// All anchors are methods of one class, a few hundred characters apart.
const CLASS_SPAN = 4000;
// The downloader's error table, e.g. this.onError(N.DOWNLOAD_SERVICE_SINGLE_MAX_TTFB_TIMEOUT).
const ERRORS = /this\.onError\(([\w$]+)\.DOWNLOAD_SERVICE_SINGLE_MAX_TTFB_TIMEOUT\)/;

function watchdog(errors) {
    const timeout = `${errors}.GENERAL_MAIN_CONTROLLER_OBJ_DOWNLOAD_TIMEOUT||${errors}.DOWNLOAD_SERVICE_SINGLE_MAX_TTFB_TIMEOUT`;
    return (
        `${MARKER}(){this.__zflIdleAt=Date.now();if(this.__zflIdle)return;` +
        `const l=Number(process.env.ZALO_DOWNLOAD_IDLE_MS)||${DOWNLOAD_IDLE_MS};` +
        'this.__zflIdle=setInterval(()=>{' +
        'if(this.onDoneDownload||this.clean)return this.__zflIdleStop();' +
        `if(Date.now()-this.__zflIdleAt>l){this.__zflIdleStop();this.abort(${timeout})}` +
        '},Math.min(5e3,l));this.__zflIdle.unref&&this.__zflIdle.unref()}' +
        '__zflIdleStop(){this.__zflIdle&&(clearInterval(this.__zflIdle),this.__zflIdle=null)}'
    );
}

// Returns { content, status }: 'patched', 'already', 'absent' (no downloader
// in this bundle) or 'missing' (the downloader changed shape).
function patchContent(content) {
    if (content.includes(MARKER)) return { content, status: 'already' };
    if (!content.includes(START)) return { content, status: 'absent' };
    const errors = content.match(ERRORS);
    const anchors = [START, STOP, PING, CLEANUP];
    const start = content.indexOf(START);
    if (
        !errors ||
        anchors.some(
            (a) =>
                content.split(a).length !== 2 || Math.abs(content.indexOf(a) - start) > CLASS_SPAN,
        ) ||
        Math.abs(errors.index - start) > CLASS_SPAN
    ) {
        return { content, status: 'missing' };
    }
    const touch = 'this.__zflIdleAt=Date.now();';
    const patched = content
        .replace(START, `}${watchdog(errors[1])}startTTFBTimeout(){this.${MARKER}();`)
        .replace(STOP, `}stopTTFBTimeout(){${touch}`)
        .replace(PING, `}ping(){${touch}`)
        .replace(CLEANUP, `}cleanUp(){this.__zflIdleStop();${CLEANUP.slice('}cleanUp(){'.length)}`);
    return { content: patched, status: 'patched' };
}

// Content step for the main.js / compact-app.js file groups.
function transformContent(content, name) {
    const result = patchContent(content);
    if (result.status === 'missing') {
        throw new Error(`Download idle-timeout patch not applied, downloader changed in: ${name}`);
    }
    return result.content;
}

async function main(mainDist = APP_MAIN_DIST) {
    const missing = [];
    let present = 0;
    for (const name of FILES) {
        const file = path.join(mainDist, name);
        if (!fs.existsSync(file)) continue;
        const { content, status } = patchContent(fs.readFileSync(file, 'utf8'));
        if (status === 'absent') continue;
        present++;
        if (status === 'missing') missing.push(name);
        else if (status === 'patched') {
            fs.writeFileSync(file, content, 'utf8');
            logger.dim(`Added download idle timeout in ${name}`);
        }
    }
    if (missing.length) {
        throw new Error(
            'Download idle-timeout patch not applied, downloader changed in: ' + missing.join(', '),
        );
    }
    if (present) logger.success(`Download idle timeout set (${DOWNLOAD_IDLE_MS / 1000}s)`);
    else logger.warn('No downloader found; download idle timeout not added');
}

if (require.main === module) {
    main().catch((error) => {
        logger.error('Download idle-timeout patch failed:', error.message);
        process.exit(1);
    });
}

module.exports = { main, patchContent, transformContent, DOWNLOAD_IDLE_MS };
