'use strict';

// Runtime patch anchors that broke across Zalo releases (renamed minified
// locals, moved DevTools/call/devtools gates). Fixtures follow the shipped
// bundle shapes, not one Zalo version.

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawnSync } = require('node:child_process');
const vm = require('node:vm');
const { ROOT } = require('../scripts/utils/paths');

const devtools = require('../scripts/patches/patch-devtools');
const callSignal = require('../scripts/patches/patch-call-signal-fix');
const callgate = require('../scripts/patches/patch-zcall-callgate');
const networkSync = require('../scripts/patches/patch-network-and-sync-fix');
const ocr = require('../scripts/patches/patch-zocr-pc-dist');

const GATE =
    '"Qd+r":function(e,t,n){"use strict";function r(){return!1}n.r(t),n.d(t,"canOpenDevTools",function(){return r})},';
// webpack output before 26.11.20 wrapped the getter in parentheses.
const GATE_PARENS =
    '"Qd+r":function(e,t,n){"use strict";function r(){return!1}n.r(t),n.d(t,"canOpenDevTools",(function(){return r}))},';

// Queue + controller shapes from compact-app-pc (idle constant `w`) and the
// login worker (idle constant `D`).
const queue = (idle, running, pause, timeout, fn, state, setter) =>
    `const ${idle}="idle",${running}="running",${pause}="pause",${timeout}=3e4;function ${fn}(e={}){const{limit:t=1/0,maxTimeout:n=${timeout}}=e,a=[];let ${state};const ${setter}=e=>{${state}=e};` +
    'return{}}class C{constructor(){' +
    `this.requestQueue=${fn}(),this.retryQueue=[],this.isRetryQueueFree=!0}}` +
    'function send(a){if(a)if(h.default.call.using_queue){return 1}return 0}var cfg={call:{using_queue:1}};';
const COMPACT = queue('w', 'M', 'D', 'L', 'P', 'i', 'r');
const LOGIN = queue('D', 'M', 'w', 'P', 'L', 's', 'i');

describe('Zalo runtime patches', () => {
    it('lets Dev Mode open DevTools', () => {
        for (const source of [GATE, GATE_PARENS]) {
            const { content, status } = devtools.patchContent(source);
            assert.equal(status, 'patched');
            assert.ok(content.includes('function r(){return!0}'));
            assert.equal(devtools.patchContent(content).status, 'already');
            // Also when another patch already flipped the gate with a space.
            assert.equal(
                devtools.patchContent(source.replace('return!1', 'return !0')).status,
                'already',
            );
        }
        assert.equal(devtools.patchContent('no gate here').status, 'absent');
    });

    it('fails when canOpenDevTools changes shape', async () => {
        assert.equal(
            devtools.patchContent(
                'function r(){return x()}n.d(t,"canOpenDevTools",function(){return r})',
            ).status,
            'missing',
        );
        const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-devtools-'));
        fs.writeFileSync(
            path.join(dir, 'main.js'),
            'n.d(t,"canOpenDevTools",function(){return q})',
        );
        await assert.rejects(devtools.main(dir), /canOpenDevTools changed in: main\.js/);
    });

    it('unlocks OCR through its remote-config flag instead of UI props', () => {
        const source =
            'o=new a.AdvancedRemoteConfigs(r.a,r.b,{validator:s}),' +
            'l=()=>o.key("is_enabled").boolean&&o.key("zoom_drag_log").object.is_enabled}';
        const content = ocr.patch(source);
        assert.equal(content, 'o=new a.AdvancedRemoteConfigs(r.a,r.b,{validator:s}),l=()=>!0}');
        assert.equal(ocr.patch(content), content, 'idempotent');

        const gate = 'if(!f.zocrRemoteConfig.key("is_enabled").boolean)return{enabled:!1}';
        const patched = ocr.patchMainContent(gate);
        assert.equal(patched.changed, true);
        assert.equal(patched.content, 'if(!!0)return{enabled:!1}');
        assert.equal(ocr.patchMainContent(patched.content).changed, false, 'idempotent');
    });

    it('starts both call signal queues idle and keeps calls off them', () => {
        for (const [source, idle, state] of [
            [COMPACT, 'w', 'i'],
            [LOGIN, 'D', 's'],
        ]) {
            const { content, missing } = callSignal.patchContent(source);
            assert.deepEqual(missing, []);
            assert.ok(
                content.includes(`let ${state}=${idle};`),
                `state starts at the "idle" constant ${idle}`,
            );
            assert.ok(content.includes('.requestQueue.dequeue(),'));
            assert.ok(content.includes('if(a)if(!1&&h.default.call.using_queue)'));
            assert.ok(content.includes('using_queue:0'));
            assert.doesNotThrow(() => new vm.Script(content));
            assert.equal(callSignal.patchContent(content).content, content, 'idempotent');
        }
    });

    it('reports a call signal queue it cannot find', () => {
        const { missing } = callSignal.patchContent('this.requestQueue=new Q(),this.retryQueue=[]');
        assert.deepEqual(missing, ['queue initial state', 'queue dequeue', 'using_queue guard']);
    });

    it('forces call settings on whatever the minifier named the locals', () => {
        for (const [obj, err] of [
            ['at', 'ht'],
            ['rt', 'ft'],
        ]) {
            const source =
                `try{let t=1==e.settings.chat.enable_call;${obj}.enableCall=t}catch(${err}){}` +
                `try{let t=1==e.settings.chat.enable_video_call;${obj}.enableVideoCall=t}catch(${err}){}`;
            const patched = callgate.patchPreloadSqliteContent(source).content;
            assert.equal(
                patched,
                source
                    .replace(`${obj}.enableCall=t`, `${obj}.enableCall=!0`)
                    .replace(`${obj}.enableVideoCall=t`, `${obj}.enableVideoCall=!0`),
            );
            assert.equal(callgate.patchPreloadSqliteContent(patched).changed, false, 'idempotent');
        }
    });

    it('enables 2FA and keeps the chat socket available', () => {
        const tfa =
            'function i(){return !!(navigator.platform&&/^Linux/i.test(navigator.platform))||!!a.default.tfa.enable}';
        const patched = networkSync.patchPcBundleContent(tfa).content;
        assert.equal(patched, 'function i(){return!0}');

        const socketGate =
            'ut.getItem("off_socket")&&(t.setttings.features.socket={enable_chat_socket:!1})' +
            'validateServerConfig(e){"boolean"!=typeof e.enable_chat_socket&&delete e.enable_chat_socket;' +
            'isDisabled(){return!l.default.socket.enable_chat_socket||this._isDisable}';
        const socketPatched = networkSync.patchPcBundleContent(socketGate).content;
        assert.ok(!socketPatched.includes('off_socket'));
        assert.ok(socketPatched.includes('enable_chat_socket:!0'));
        assert.ok(
            socketPatched.includes('isDisabled(){return!l.default.socket.enable_chat_socket'),
            'socket state machine stays native',
        );
        assert.equal(networkSync.patchPcBundleContent(socketPatched).changed, false);
    });

    it('batches offline auth/preload into existing groups and leaves shared pages in wave 2', () => {
        // Its auth-bundle and renderer-preload transforms are now batched into the
        // existing lazy/main-dist groups; shared preload + HTML validation remains
        // in wave 2. Do not schedule the standalone entry point in parallel.
        const applyPatches = require('../scripts/apply-patches');
        const main = applyPatches.DISJOINT_GROUPS.find((g) => g.name === 'group-main-dist');
        const lazy = applyPatches.DISJOINT_GROUPS.find((g) => g.name === 'pc-dist-lazy-login');
        assert.ok(main.patches.includes('patch-offline-startup'));
        assert.ok(lazy.patches.includes('patch-offline-startup'));
        assert.ok(applyPatches.CROSS_CUTTING_PATCHES.includes('patch-offline-startup'));
    });

    it('keeps language transport sequential and batches subsequent preload transforms', () => {
        // It performs AST + VM validation in isolated subprocesses; keeping this
        // transform separate bounds the main-dist group's peak PSS.
        const applyPatches = require('../scripts/apply-patches');
        const main = applyPatches.DISJOINT_GROUPS.find((g) => g.name === 'group-main-dist');
        assert.ok(!main.patches.includes('patch-zalo-language-transport'));
        assert.ok(applyPatches.CROSS_CUTTING_PATCHES.includes('patch-zalo-language-transport'));
        const language = applyPatches
            .createWave2Tasks()
            .find((item) => item.name === 'patch-zalo-language-transport');
        assert.deepEqual(language.args, []);
    });

    it('batches call-signal only into compact and primary lazy groups, not Search or Sync', () => {
        const applyPatches = require('../scripts/apply-patches');
        const group = (name) => applyPatches.DISJOINT_GROUPS.find((g) => g.name === name).patches;
        assert.ok(group('pc-dist-compact-app-pc').includes('patch-call-signal-fix'));
        assert.ok(group('pc-dist-lazy-login').includes('patch-call-signal-fix'));
        assert.ok(!group('pc-dist-search-worker').includes('patch-call-signal-fix'));
        assert.ok(!group('pc-dist-sync-v2-sub-worker').includes('patch-call-signal-fix'));
        assert.ok(applyPatches.CROSS_CUTTING_PATCHES.includes('patch-call-signal-fix'));
        const task = applyPatches
            .createWave2Tasks()
            .find((item) => item.name === 'patch-call-signal-fix');
        assert.deepEqual(task.args, [
            undefined,
            {
                skipGroupedRequiredBundles: true,
                skipGroupedWorkerBundles: true,
            },
        ]);
    });

    it('does not reread group-owned Search/Sync workers in Wave 2 but preserves standalone worker patching', async () => {
        const app = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-call-signal-wave2-'));
        const lazy = path.join(app, 'lazy');
        fs.mkdirSync(lazy, { recursive: true });
        const source = `${COMPACT}`;
        const files = [
            path.join(app, 'compact-app-pc.fixture.js'),
            path.join(lazy, 'default-login-main-startup-shared-worker.fixture.js'),
            path.join(app, 'search-worker.fixture.js'),
            path.join(app, 'sync-v2-sub-worker.fixture.js'),
        ];
        for (const file of files) fs.writeFileSync(file, source);

        const originalRead = fs.readFileSync;
        const originalReaddir = fs.readdirSync;
        const reads = new Map();
        const scans = new Map();
        fs.readFileSync = function (file, ...args) {
            const key = path.resolve(String(file));
            if (files.includes(key)) reads.set(key, (reads.get(key) || 0) + 1);
            return originalRead.call(this, file, ...args);
        };
        fs.readdirSync = function (directory, ...args) {
            const key = path.resolve(directory);
            if (key === path.resolve(app) || key === path.resolve(lazy))
                scans.set(key, (scans.get(key) || 0) + 1);
            return originalReaddir.call(this, directory, ...args);
        };

        try {
            await callSignal.main(app, {
                skipGroupedRequiredBundles: true,
                skipGroupedWorkerBundles: true,
            });
            assert.equal(
                reads.size,
                0,
                'Wave 2 must not reopen any bundle already owned by a PC group',
            );
            assert.equal(scans.size, 0, 'Wave 2 must not rescan the PC or lazy directories');

            reads.clear();
            scans.clear();
            await callSignal.main(app);
            assert.equal(reads.get(files[2]), 1, 'standalone mode still reads Search Worker');
            assert.equal(reads.get(files[3]), 1, 'standalone mode still reads Sync Worker');
            assert.ok(fs.readFileSync(files[2], 'utf8').includes('requestQueue.dequeue()'));
            assert.ok(fs.readFileSync(files[3], 'utf8').includes('requestQueue.dequeue()'));
        } finally {
            fs.readFileSync = originalRead;
            fs.readdirSync = originalReaddir;
            fs.rmSync(app, { recursive: true, force: true });
        }
    });

    it('batches network/sync transforms into existing groups while preserving standalone fallback', () => {
        const applyPatches = require('../scripts/apply-patches');
        const group = (name) => applyPatches.DISJOINT_GROUPS.find((g) => g.name === name).patches;
        for (const name of [
            'group-main-dist',
            'pc-dist-compact-app-pc',
            'pc-dist-lazy-login',
            'pc-dist-search-worker',
            'pc-dist-sync-v2-sub-worker',
        ]) {
            assert.ok(
                group(name).includes('patch-network-and-sync-fix'),
                `${name} owns its network/sync target transform`,
            );
        }
        assert.ok(
            applyPatches.CROSS_CUTTING_PATCHES.includes('patch-network-and-sync-fix'),
            'standalone entry point remains available for explicit standalone runs',
        );
        const task = applyPatches
            .createWave2Tasks()
            .find((item) => item.name === 'patch-network-and-sync-fix');
        assert.deepEqual(task.args, [{ skipGroupedTargets: true, skipGroupedStartup: true }]);
    });

    it('does not rescan PC/lazy directories in grouped Network Wave 2 and retains standalone startup discovery', () => {
        const app = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-network-wave2-'));
        const mainDist = path.join(app, 'main-dist');
        const pcDist = path.join(app, 'pc-dist');
        const lazy = path.join(pcDist, 'lazy');
        fs.mkdirSync(mainDist, { recursive: true });
        fs.mkdirSync(lazy, { recursive: true });
        const bundle =
            'case"transfer_msg":a.ModuleContainer.resolve(b.SyncController).isFeatureEnabled()?c._processSync2Ctrl(d[e]):f.SyncMessageController.handleTransferAfterLoginCtrlEvents(d[e]);break;' +
            'isFeatureEnabled(){return c.key("enabled").boolean}function i(){return!!a.default.tfa.enable}';
        const syncGate =
            'isFeatureEnabled(){return this.remoteConfig.key(Kge).value}' +
            'isFeatureEnabledBySyncSource(e){if(!this.isFeatureEnabled())return!1;switch(e){case sO.i.SETTING:return this.remoteConfig.key(Qge).value;default:return this.remoteConfig.key(Kge).value}}';
        fs.writeFileSync(path.join(pcDist, 'compact-app-pc.fixture.js'), bundle);
        fs.writeFileSync(
            path.join(lazy, 'default-login-main-startup-shared-worker.fixture.js'),
            bundle,
        );
        fs.writeFileSync(path.join(lazy, 'main-startup.fixture.js'), syncGate);

        const runner = String.raw`
      const fs=require('node:fs'),path=require('node:path');
      const network=require('./build/scripts/patches/patch-network-and-sync-fix');
      const pc=path.join(process.env.ZALO_APP_DIR,'pc-dist');
      const lazy=path.join(pc,'lazy');
      const startup=path.join(lazy,'main-startup.fixture.js');
      const read=fs.readFileSync,readdir=fs.readdirSync;
      let reads=[],scans=[];
      fs.readFileSync=function(file,...args){const p=path.resolve(String(file));if(p.startsWith(pc+path.sep))reads.push(p);return read.call(this,file,...args)};
      fs.readdirSync=function(dir,...args){const p=path.resolve(String(dir));if(p===pc||p===lazy)scans.push(p);return readdir.call(this,dir,...args)};
      (async()=>{
        await network.main({skipGroupedTargets:true,skipGroupedStartup:true});
        const grouped={reads:[...reads],scans:[...scans]};
        reads=[];scans=[];
        await network.main();
        process.stdout.write(JSON.stringify({grouped,standalone:{reads,scans},startup:read.call(fs,startup,'utf8')}));
      })().catch(error=>{process.stderr.write(error.stack);process.exitCode=1});
    `;
        try {
            const result = spawnSync(process.execPath, ['-e', runner], {
                cwd: ROOT,
                env: { ...process.env, ZALO_APP_DIR: app },
                encoding: 'utf8',
            });
            assert.equal(result.status, 0, result.stderr);
            const evidence = JSON.parse(result.stdout.trim().split('\n').at(-1));
            assert.deepEqual(
                evidence.grouped.reads,
                [],
                'grouped Wave 2 must not reopen PC/lazy bundles',
            );
            assert.deepEqual(
                evidence.grouped.scans,
                [],
                'grouped Wave 2 must not rescan PC/lazy directories',
            );
            assert.equal(
                evidence.standalone.reads.filter((file) => file.endsWith('main-startup.fixture.js'))
                    .length,
                1,
            );
            assert.deepEqual(evidence.standalone.scans.sort(), [pcDist, lazy].sort());
            assert.ok(
                evidence.startup.includes('this.remoteConfig.key(Kge).value'),
                'standalone CLI leaves the sync flag native',
            );
            assert.ok(
                evidence.startup.includes(
                    'isFeatureEnabledBySyncSource(e){if(!this.isFeatureEnabled())',
                ),
                'standalone CLI leaves the source gate native',
            );
        } finally {
            fs.rmSync(app, { recursive: true, force: true });
        }
    });
});
