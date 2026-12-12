'use strict';

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const patch = require('../scripts/patches/patch-zcap-linux');

const macHelper = (ids = { helper: 'e', isDev: 'd', join: 'u', electron: 'l' }) =>
    `else ${ids.helper}=${ids.isDev}()?${ids.join}.join(__dirname,"..","native","qt-call-cap-mac","ZaloHelper.app"):` +
    `${ids.join}.join(${ids.join}.dirname(${ids.electron}.getPath("exe")),"..","ZaloHelper.app"),` +
    `${ids.helper}=${ids.join}.join(${ids.helper},"Contents","MacOS","ZaloCap");return ${ids.helper}}()`;

const wrap = (body) =>
    `let t=function(){let e=null;if("win32"===process.platform){e="x"}${body};return e}();`;

// The capture module: Zalo stores the mode in `re` before calling the helper.
const captureModule =
    'let re;' +
    'function Ce(e,t,n,r="",i=""){ne?(ie=v,ne.startCapture(e,t,n,r,i)):' +
    '(ie=b,a.zsymb(21,"DRSM8g",["null captureProcess","_n1n6r"]))}' +
    'n?function(e,t,n,r="",i=""){re=R,Ce(e,t,n,r,i)}(r,i,o,s,c):function(e,t,n,r="",i=""){re=S,ce=f.hideAllChild();' +
    'const o=_e();if(o)if(o.isMinimized())Ce(e,t,n,r,i);else{const a=()=>{o.once("hide",()=>{setTimeout(()=>{Ce(e,t,n,r,i)},200)})}}}';

describe('zcap Linux loader patch', () => {
    it('inserts a two-path Linux branch before the macOS helper path', () => {
        const result = patch.patchContent(wrap(macHelper()));
        assert.equal(result.status, 'patched');
        assert.match(
            result.content,
            /else if\("linux"===process\.platform\)\{e=u\.join\(__dirname,"\.\.","native","zcap","zcap"\);if\(!require\("fs"\)\.existsSync\(e\)\)e=u\.join\(u\.dirname\(l\.getPath\("exe"\)\),"app","native","zcap","zcap"\)\}/,
        );
        assert.doesNotMatch(result.content, /_zcapPaths/);
        assert.doesNotMatch(result.content, /process\.env\.ZCAP/);
        assert.doesNotMatch(result.content, /resourcesPath/);
        // macOS fallback is kept, so other platforms still resolve their helper.
        assert.match(result.content, /"Contents","MacOS","ZaloCap"/);
    });

    it('survives minified identifier renames and whitespace changes', () => {
        const renamed = macHelper({ helper: 'c', isDev: 'x', join: 'w', electron: 'z' });
        const result = patch.patchContent(`if("win32"===process.platform){c="y"}\n${renamed}`);
        assert.equal(result.status, 'patched');
        assert.match(
            result.content,
            /if\("linux"===process.platform\)\{c=w\.join\(__dirname,"\.\.","native","zcap","zcap"\);if\(!require\("fs"\)\.existsSync\(c\)\)c=w\.join\(w\.dirname\(z\.getPath\("exe"\)\),"app","native","zcap","zcap"\)\}/,
        );
    });

    it('is idempotent after applying', () => {
        const once = patch.patchContent(wrap(macHelper())).content;
        assert.equal(patch.patchContent(once).status, 'already');
    });

    it('treats an existing zcap loader as already patched', () => {
        const legacy =
            'else if("linux"===process.platform){e=u.join(__dirname,"..","native","zcap","zcap")}else e="ZaloCap";';
        assert.equal(patch.patchContent(legacy).status, 'already');
    });

    it('wraps the capture call with the configured delay', () => {
        const result = patch.patchContent(wrap(macHelper()) + captureModule);
        assert.equal(result.status, 'patched');
        assert.equal(result.captureMode, 'patched');
        assert.match(
            result.content,
            /__zcapMs=global\.__zcapDelayMs\?global\.__zcapDelayMs\("WithoutZalo"!==re\):0/,
        );
        assert.match(result.content, /__zcapMs\?setTimeout\(__zcapRun,__zcapMs\):__zcapRun\(\)/);
        assert.match(
            result.content,
            /__zcapRun=\(\)=>\{ne\?\(ie=v,ne\.startCapture\(e,t,n,r,i\)\)/,
        );
        const again = patch.patchContent(result.content);
        assert.equal(again.status, 'already');
        assert.equal(again.captureMode, 'already');
    });

    it('leaves the capture call alone when Zalo changes it', () => {
        const result = patch.patchContent(wrap(macHelper()));
        assert.equal(result.status, 'patched');
        assert.equal(result.captureMode, 'missing');
        assert.doesNotMatch(result.content, /__zcapDelayMs/);
    });

    it('fails loudly when Zalo changes the helper spawn block', () => {
        assert.throws(
            () => patch.patchContent('const unrelated = true;'),
            /Zalo changed: helper spawn path/,
        );
    });
});

describe('zcap install', () => {
    const makeTree = () => fs.mkdtempSync(path.join(os.tmpdir(), 'zcap-install-'));

    it('copies the binary into the app layout', () => {
        const root = makeTree();
        const source = path.join(root, 'zcap');
        fs.writeFileSync(source, 'built');

        const dest = patch.install({ binary: source, destDir: path.join(root, 'app') });

        assert.equal(fs.readFileSync(dest, 'utf8'), 'built');
        fs.rmSync(root, { recursive: true, force: true });
    });

    it('fails when the resolved binary is missing', () => {
        const root = makeTree();
        assert.throws(
            () =>
                patch.install({
                    binary: path.join(root, 'missing', 'zcap'),
                    destDir: path.join(root, 'app'),
                }),
            /Missing pre-built zcap binary/,
        );
        fs.rmSync(root, { recursive: true, force: true });
    });
});
