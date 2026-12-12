'use strict';

const { describe, it, afterEach } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const vm = require('node:vm');

const patch = require('../scripts/patches/patch-download-idle-timeout');

// The downloader methods the patch anchors on, as shipped in 26.11.20 main.js
// and compact-app.js (bodies trimmed to what the watchdog touches).
const DOWNLOADER =
    'const N={DOWNLOAD_SERVICE_SINGLE_CANCEL:{name:"CANCEL"},DOWNLOAD_SERVICE_SINGLE_MAX_TTFB_TIMEOUT:{name:"TTFB"},' +
    'GENERAL_MAIN_CONTROLLER_OBJ_DOWNLOAD_TIMEOUT:{name:"TIMEOUT"}};' +
    'class Other{x(){}cleanUp(){this.other=!0}}' +
    'module.exports=class{constructor(){this.downloaded=0,this.onDoneDownload=!1,this.options={}}' +
    'abort(e){e&&(this.error=e),this.shouldCancel=!0,this.onError(N.DOWNLOAD_SERVICE_SINGLE_CANCEL)}' +
    'onError(e){this.onDoneDownload||(this.onDoneDownload=!0,this.error||(this.error=e),this.failed=this.error,this.cleanUp())}' +
    'cleanTemp(e){}cleanUp(){this.clean||(this.clean=!0,this.request&&this.request.abort())}' +
    'startTTFBTimeout(){var e,t;null!==(e=this.options)&&void 0!==e&&e.maxTTFB&&(this.maxTTFBTimeout=setTimeout(()=>{this.stopTTFBTimeout(),0==this.downloaded&&this.onError(N.DOWNLOAD_SERVICE_SINGLE_MAX_TTFB_TIMEOUT)},null===(t=this.options)||void 0===t?void 0:t.maxTTFB))}' +
    'stopTTFBTimeout(){this.maxTTFBTimeout&&(clearTimeout(this.maxTTFBTimeout),this.maxTTFBTimeout=void 0)}' +
    'ping(){this.lastEventTime=Date.now()}isValidStatusCode(e){return!0}};';

type DownloaderInstance = {
    request?: { abort: () => void };
    failed?: { name?: string };
    __zflIdle?: unknown;
    startTTFBTimeout(): void;
    stopTTFBTimeout(): void;
    cleanUp(): void;
};

function load(source: string): new () => DownloaderInstance {
    const module = { exports: {} as new () => DownloaderInstance };
    vm.runInNewContext(source, {
        module,
        process,
        setInterval,
        clearInterval,
        setTimeout,
        clearTimeout,
        Date,
    });
    return module.exports;
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

describe('download idle timeout', () => {
    afterEach(() => {
        delete process.env.ZALO_DOWNLOAD_IDLE_MS;
    });

    it('patches the downloader once and stays valid JS', () => {
        const { content, status } = patch.patchContent(DOWNLOADER);
        assert.equal(status, 'patched');
        assert.doesNotThrow(() => new vm.Script(content));
        assert.ok(
            content.includes('class Other{x(){}cleanUp(){this.other=!0}}'),
            'other cleanUp untouched',
        );
        assert.deepEqual(patch.patchContent(content), { content, status: 'already' });
    });

    it('aborts a download that stops receiving data', async () => {
        process.env.ZALO_DOWNLOAD_IDLE_MS = '40';
        const Downloader = load(patch.patchContent(DOWNLOADER).content);
        const d = new Downloader();
        let aborted = false;
        d.request = {
            abort: () => {
                aborted = true;
            },
        };
        d.startTTFBTimeout();
        await sleep(150);
        assert.equal(d.failed && d.failed.name, 'TIMEOUT');
        assert.ok(aborted, 'request aborted');
        assert.equal(d.__zflIdle, null, 'watchdog stopped');
    });

    it('keeps a download alive while data arrives and stops after it finishes', async () => {
        process.env.ZALO_DOWNLOAD_IDLE_MS = '60';
        const Downloader = load(patch.patchContent(DOWNLOADER).content);
        const d = new Downloader();
        d.startTTFBTimeout();
        for (let i = 0; i < 8; i++) {
            await sleep(20);
            d.stopTTFBTimeout(); // what each data chunk calls
        }
        assert.equal(d.failed, undefined);
        d.cleanUp();
        assert.equal(d.__zflIdle, null, 'cleanUp stops the watchdog');
        await sleep(100);
        assert.equal(d.failed, undefined);
    });

    it('reports bundles without the downloader and refuses a changed one', async () => {
        assert.equal(patch.patchContent('no downloader').status, 'absent');
        const changed = DOWNLOADER.replace('}ping(){', '}touch(){');
        assert.equal(patch.patchContent(changed).status, 'missing');
        assert.throws(
            () => patch.transformContent(changed, 'compact-app.js'),
            /downloader changed in: compact-app\.js/,
        );
        assert.equal(patch.transformContent('no downloader', 'x.js'), 'no downloader');
        const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-dl-idle-'));
        fs.writeFileSync(path.join(dir, 'main.js'), changed);
        await assert.rejects(patch.main(dir), /downloader changed in: main\.js/);
    });

    it('applies to the real bundles when they are present', (t) => {
        const mainDist = path.join(__dirname, '..', 'app', 'main-dist');
        const files = ['main.js', 'compact-app.js']
            .map((f) => path.join(mainDist, f))
            .filter(fs.existsSync);
        if (!files.length) return t.skip('app/main-dist not extracted');
        for (const file of files) {
            const { content, status } = patch.patchContent(fs.readFileSync(file, 'utf8'));
            assert.ok(['patched', 'already'].includes(status), `${path.basename(file)}: ${status}`);
            assert.doesNotThrow(() => new vm.Script(content), path.basename(file));
        }
    });
});
