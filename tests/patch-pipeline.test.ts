'use strict';

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { spawnSync } = require('node:child_process');
const { ROOT } = require('../scripts/utils/paths');

const applyPatches = require('../scripts/apply-patches');
const astTransform = require('../scripts/utils/ast-transform');
const {
    runFileGroup,
    computeConcurrencyLimit,
    runBoundedPool,
    DEFAULT_MAX_WORKERS,
} = require('../scripts/utils/patch-pipeline');

describe('Shared-File AST Patch Pipeline & Bounded Pool', () => {
    it('INV-1: registers every patch in every group that executes it', () => {
        const scheduled = [];
        for (const entry of applyPatches.DISJOINT_GROUPS) {
            if (entry.type === 'group') {
                for (const item of entry.items) scheduled.push(item.name);
            } else if (entry.type === 'fn' && Array.isArray(entry.patches)) {
                scheduled.push(...entry.patches);
            } else if (entry.type === 'patch') {
                scheduled.push(entry.name);
            }
        }
        for (const name of applyPatches.CROSS_CUTTING_PATCHES) {
            scheduled.push(name);
        }

        const registrations = new Map();
        for (const name of scheduled) registrations.set(name, (registrations.get(name) || 0) + 1);
        for (const name of scheduled)
            assert.ok(applyPatches.PATCHES.includes(name), `Unregistered patch found: ${name}`);
        assert.deepStrictEqual(
            new Set(scheduled),
            new Set(applyPatches.PATCHES),
            'Scheduled patches must match PATCHES exactly',
        );
        const group = (name) =>
            applyPatches.DISJOINT_GROUPS.find((entry) => entry.name === name).patches;
        assert.deepStrictEqual(group('group-compact-app'), [
            'patch-auto-launch',
            'patch-quit-no-show',
            'patch-shell-open-linux',
            'patch-xdg-user-dirs',
            'patch-flatpak-file-transfer',
            'patch-devtools',
        ]);
        for (const name of [
            'patch-wco-react',
            'patch-offline-startup',
            'patch-xdg-user-dirs',
            'patch-network-and-sync-fix',
            'patch-flatpak-file-transfer',
            'patch-devtools',
        ]) {
            assert.ok(
                group('group-main-dist').includes(name),
                `${name} main/preload transform must be registered in the main-dist group`,
            );
        }
        assert.deepStrictEqual(group('pc-dist-compact-app-pc'), [
            'patch-plugin-component-registry',
            'patch-zalo-language-bridge',
            'patch-zcall-callgate',
            'patch-disk-space',
            'patch-zocr-pc-dist',
            'patch-wco-react',
            'patch-app-lock-titlebar',
            'patch-call-signal-fix',
            'patch-xdg-user-dirs',
            'patch-network-and-sync-fix',
        ]);
        assert.deepStrictEqual(group('pc-dist-lazy-login'), [
            'patch-plugin-component-registry',
            'patch-zalo-language-bridge',
            'patch-zcall-callgate',
            'patch-disk-space',
            'patch-zocr-pc-dist',
            'patch-wco-react',
            'patch-app-lock-titlebar',
            'patch-offline-startup',
            'patch-call-signal-fix',
            'patch-xdg-user-dirs',
            'patch-network-and-sync-fix',
        ]);
        assert.deepStrictEqual(group('pc-dist-search-worker'), [
            'patch-zcall-callgate',
            'patch-disk-space',
            'patch-zocr-pc-dist',
            'patch-xdg-user-dirs',
            'patch-network-and-sync-fix',
        ]);
        assert.deepStrictEqual(group('pc-dist-sync-v2-sub-worker'), group('pc-dist-search-worker'));
        assert.strictEqual(registrations.get('patch-app-lock-titlebar'), 2);
        assert.strictEqual(registrations.get('patch-wco-react'), 3);
        assert.strictEqual(registrations.get('patch-xdg-user-dirs'), 7);
        assert.strictEqual(registrations.get('patch-call-signal-fix'), 3);
        assert.strictEqual(registrations.get('patch-network-and-sync-fix'), 6);
        assert.strictEqual(registrations.get('patch-flatpak-file-transfer'), 2);
        assert.strictEqual(registrations.get('patch-devtools'), 2);
        assert.strictEqual(registrations.get('patch-offline-startup'), 3);
        assert.strictEqual(registrations.get('patch-zalo-language-transport'), 1);
        assert.ok(!applyPatches.CROSS_CUTTING_PATCHES.includes('patch-app-lock-titlebar'));
        assert.ok(!applyPatches.CROSS_CUTTING_PATCHES.includes('patch-wco-react'));
        for (const name of ['patch-auto-launch', 'patch-quit-no-show', 'patch-shell-open-linux']) {
            assert.strictEqual(
                registrations.get(name),
                2,
                `${name} must cover main.js and compact-app.js groups`,
            );
        }
    });

    it('passes the grouped-target exclusion only to the orchestrated XDG workflow', () => {
        const tasks = applyPatches.createWave2Tasks();
        const xdg = tasks.find((task) => task.name === 'patch-xdg-user-dirs');
        const offline = tasks.find((task) => task.name === 'patch-offline-startup');
        const callSignal = tasks.find((task) => task.name === 'patch-call-signal-fix');
        const flatpak = tasks.find((task) => task.name === 'patch-flatpak-file-transfer');
        const networkSync = tasks.find((task) => task.name === 'patch-network-and-sync-fix');
        const language = tasks.find((task) => task.name === 'patch-zalo-language-transport');
        assert.deepEqual(xdg.args, [
            {
                excludeGroupedPcBundles: true,
                excludeGroupedMainDistBundles: true,
                excludeGroupedCompactApp: true,
                excludeFlatpakCompactAppPreload: true,
            },
        ]);
        assert.deepEqual(offline.args, [{ skipGroupedBundle: true, skipGroupedPreload: true }]);
        assert.deepEqual(callSignal.args, [
            undefined,
            { skipGroupedRequiredBundles: true, skipGroupedWorkerBundles: true },
        ]);
        assert.deepEqual(networkSync.args, [
            { skipGroupedTargets: true, skipGroupedStartup: true },
        ]);
        assert.deepEqual(language.args, [undefined, { batchFlatpak: true, batchXdg: true }]);
        assert.ok(
            !flatpak,
            'Flatpak preload work is batched into the sequential language child processes',
        );
        assert.ok(!tasks.some((task) => task.name === 'patch-devtools'));
    });

    it('INV-2 & INV-3: runFileGroup parses AST once for batched astSteps and is idempotent', () => {
        const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-pipeline-test-'));
        const targetPath = path.join(tmpDir, 'bundle.js');
        fs.writeFileSync(
            targetPath,
            'const cfg = { enableCall: !1, enableVideoCall: !1 };',
            'utf8',
        );

        try {
            const astSteps = [
                {
                    name: 'enable-call',
                    isAlreadyPatched: (content) => content.includes('enableCall: !0'),
                    collectEdits: ({ root }) => {
                        const p = root
                            .findAll({
                                rule: {
                                    kind: 'pair',
                                    has: { field: 'key', regex: '^enableCall$' },
                                },
                            })
                            .find((n) => n.field('value')?.text() === '!1');
                        return { edits: p ? [p.replace('enableCall: !0')] : [] };
                    },
                },
                {
                    name: 'enable-video',
                    isAlreadyPatched: (content) => content.includes('enableVideoCall: !0'),
                    collectEdits: ({ root }) => {
                        const p = root
                            .findAll({
                                rule: {
                                    kind: 'pair',
                                    has: { field: 'key', regex: '^enableVideoCall$' },
                                },
                            })
                            .find((n) => n.field('value')?.text() === '!1');
                        return { edits: p ? [p.replace('enableVideoCall: !0')] : [] };
                    },
                },
            ];

            const first = runFileGroup({ targetPath, astSteps });
            assert.strictEqual(first.changed, true);
            assert.strictEqual(first.parseCount, 1);
            assert.deepStrictEqual(first.applied, ['enable-call', 'enable-video']);
            assert.strictEqual(
                fs.readFileSync(targetPath, 'utf8'),
                'const cfg = { enableCall: !0, enableVideoCall: !0 };',
            );

            // Idempotent second run skips parseAst completely
            const second = runFileGroup({ targetPath, astSteps });
            assert.strictEqual(second.changed, false);
            assert.strictEqual(second.parseCount, 0);
            assert.deepStrictEqual(second.applied, []);
        } finally {
            fs.rmSync(tmpDir, { recursive: true, force: true });
        }
    });

    it('reuses a pre-scanned directory listing when resolving another bundle in the same group', () => {
        const callgate = require('../scripts/patches/patch-zcall-callgate');
        const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-group-targets-'));
        try {
            fs.writeFileSync(path.join(directory, 'compact-app-pc.hash.js'), '');
            const entries = fs.readdirSync(directory);
            const readdirSync = fs.readdirSync;
            fs.readdirSync = (target, ...args) => {
                assert.notEqual(
                    path.resolve(target),
                    path.resolve(directory),
                    'bundle lookup must reuse the group listing',
                );
                return readdirSync.call(fs, target, ...args);
            };
            try {
                assert.equal(
                    callgate.resolveGlobTarget(
                        path.join(directory, 'compact-app-pc.*.js'),
                        entries,
                    ),
                    path.join(directory, 'compact-app-pc.hash.js'),
                );
            } finally {
                fs.readdirSync = readdirSync;
            }
        } finally {
            fs.rmSync(directory, { recursive: true, force: true });
        }
    });

    it('reuses one PC directory listing for Search Worker target and callgate resolution', () => {
        const app = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-search-group-scan-'));
        const pc = path.join(app, 'pc-dist');
        fs.mkdirSync(pc, { recursive: true });
        fs.writeFileSync(path.join(pc, 'search-worker.hash.js'), 'const worker = true;');
        const runner = String.raw`
      const fs = require('node:fs');
      const path = require('node:path');
      const pc = path.join(process.env.ZALO_APP_DIR, 'pc-dist');
      const original = fs.readdirSync;
      let scans = 0;
      fs.readdirSync = function(target, ...args) { if (path.resolve(target) === pc) scans++; return original.call(this, target, ...args); };
      require('./build/scripts/utils/patch-groups').runPcDistBundleGroup('search-worker');
      process.stdout.write(JSON.stringify({ scans }));
    `;
        try {
            const result = spawnSync(process.execPath, ['-e', runner], {
                cwd: ROOT,
                env: { ...process.env, ZALO_APP_DIR: app },
                encoding: 'utf8',
            });
            assert.equal(result.status, 0, result.stderr);
            assert.equal(JSON.parse(result.stdout.trim().split('\n').at(-1)).scans, 1);
        } finally {
            fs.rmSync(app, { recursive: true, force: true });
        }
    });

    it('treats callgate as patched once the kernel guard is installed', () => {
        const callgate = require('../scripts/patches/patch-zcall-callgate');
        const kernelOnly = `${callgate.PATCHED} enableCall:!1,enableTag:!0,enableVideoCall:!1`;
        const spacedKernelOnly = `${callgate.PATCHED} enableCall : !1,enableTag:!0,enableVideoCall : !1`;
        assert.equal(callgate.isFullyPatched(kernelOnly), true);
        assert.equal(callgate.isFullyPatched(spacedKernelOnly), true);
        assert.equal(callgate.hasCallgateTargetSignature('const worker = true;'), false);
        assert.equal(callgate.hasCallgateTargetSignature('const enableCall = !1;'), false);
        assert.equal(
            callgate.hasCallgateTargetSignature('const cfg = { enable_group_call_for_user: 0 };'),
            true,
        );
    });

    it('does not silently treat the legacy znotification worker as an App Lock titlebar target', () => {
        const app = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-lazy-legacy-'));
        const lazy = path.join(app, 'pc-dist', 'lazy');
        fs.mkdirSync(lazy, { recursive: true });
        fs.writeFileSync(
            path.join(lazy, 'default-login-main-startup-shared-worker-znotification.legacy.js'),
            '',
        );
        try {
            const result = spawnSync(
                process.execPath,
                [
                    '-e',
                    "require('./build/scripts/utils/patch-groups').runPcDistBundleGroup('lazy-login')",
                ],
                {
                    cwd: ROOT,
                    env: { ...process.env, ZALO_APP_DIR: app },
                    encoding: 'utf8',
                },
            );
            assert.notEqual(result.status, 0);
            assert.match(result.stderr, /Expected one primary login shared-worker bundle, found 0/);
        } finally {
            fs.rmSync(app, { recursive: true, force: true });
        }
    });

    it('runs WCO before App Lock in one bundle read/write pass', () => {
        const { runFileGroup } = require('../scripts/utils/patch-pipeline');
        const wco = require('../scripts/patches/patch-wco-react');
        const appLock = require('../scripts/patches/patch-app-lock-titlebar');
        const file = path.join(
            fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-titlebar-group-')),
            'bundle.js',
        );
        const theme =
            'var modules={"theme-module-v2":function(e,t,n){const a=n("react");function getThemeSetting(){return {theme:"dark"}}const events={SETTING_UPDATED:"app_theme_setting_updated"};const THEME={DARK:"dark"};const useTheme=()=>{const[state,setState]=Object(a.useState)(()=>getThemeSetting());Object(a.useEffect)(()=>events.SETTING_UPDATED);const{theme:o}=state||{};return{themeSetting:state,theme:o,themeSettingOpt:1,token:null,isDark:o===THEME.DARK}};return useTheme()}};';
        const source =
            theme +
            'class Titlebar{_showAppLock(){}render(){const s=this.state.isFocus?"":"unfocus";return r.a.createElement("div",{id:"titleBar"},null,this.state.pendingUpdate?r.a.createElement("div",null):null)}}';
        fs.writeFileSync(file, source);
        const readFileSync = fs.readFileSync,
            writeFileSync = fs.writeFileSync;
        let reads = 0,
            writes = 0;
        fs.readFileSync = (...args) => {
            if (args[0] === file) reads++;
            return readFileSync.call(fs, ...args);
        };
        fs.writeFileSync = (...args) => {
            if (args[0] === file) writes++;
            return writeFileSync.call(fs, ...args);
        };
        try {
            const result = runFileGroup({
                targetPath: file,
                contentSteps: [
                    {
                        name: 'patch-wco-react',
                        transform: ({ content }) => ({
                            content: wco.patchReactContent(content).content,
                        }),
                    },
                    {
                        name: 'patch-app-lock-titlebar',
                        transform: ({ content }) => ({
                            content: appLock.patchContent(content).content,
                        }),
                    },
                ],
            });
            assert.equal(result.applied.join(','), 'patch-wco-react,patch-app-lock-titlebar');
            assert.equal(
                readFileSync.call(fs, file, 'utf8'),
                appLock.patchContent(wco.patchReactContent(source).content).content,
            );
            assert.equal(reads, 1);
            assert.equal(writes, 1);
        } finally {
            fs.readFileSync = readFileSync;
            fs.writeFileSync = writeFileSync;
            fs.rmSync(path.dirname(file), { recursive: true, force: true });
        }
    });

    it('batches compact-app auto-launch, quit and shell transforms in baseline order', () => {
        const app = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-compact-group-io-'));
        const mainDist = path.join(app, 'main-dist');
        fs.mkdirSync(mainDist);
        const target = path.join(mainDist, 'compact-app.js');
        fs.writeFileSync(
            target,
            'function quit(){return x || this.mainWindow.show();}const shell="Mz8P:function shell.openPath";',
        );
        const runner = String.raw`
      const fs = require('node:fs');
      const auto = require('./build/scripts/patches/patch-auto-launch');
      const quit = require('./build/scripts/patches/patch-quit-no-show');
      const shell = require('./build/scripts/patches/patch-shell-open-linux');
      const flatpak = require('./build/scripts/patches/patch-flatpak-file-transfer');
      auto.patchAutoLaunch = content => content.includes('|auto') ? content : content + '|auto';
      const isQuitPatched = quit.isAlreadyPatched;
      quit.isAlreadyPatched = content => content.includes('|quit') || isQuitPatched(content);
      quit.patchQuitContent = content => content + '|quit';
      shell.patchShellOpenLinux = content => content.includes('|shell') ? content : content + '|shell';
      flatpak.patchBundleContent = content => ({ content: content.includes('|flatpak') ? content : content + '|flatpak' });
      let reads = 0, writes = 0;
      const read = fs.readFileSync, write = fs.writeFileSync;
      const target = require('node:path').join(process.env.ZALO_APP_DIR, 'main-dist', 'compact-app.js');
      fs.readFileSync = function(file, ...args) { if (file === target) reads++; return read.call(this, file, ...args); };
      fs.writeFileSync = function(file, ...args) { if (file === target) writes++; return write.call(this, file, ...args); };
      const run = require('./build/scripts/utils/patch-groups').runCompactAppGroup;
      const first = run();
      const firstCounts = { reads, writes, applied: first.applied };
      reads = 0;
      writes = 0;
      const second = run();
      process.stdout.write(JSON.stringify({ first: firstCounts, second: { reads, writes, applied: second.applied } }));
    `;
        try {
            const result = spawnSync(process.execPath, ['-e', runner], {
                cwd: ROOT,
                env: { ...process.env, ZALO_APP_DIR: app },
                encoding: 'utf8',
            });
            assert.equal(result.status, 0, result.stderr);
            const evidence = JSON.parse(result.stdout);
            assert.equal(evidence.first.reads, 1);
            assert.equal(evidence.first.writes, 1);
            assert.deepEqual(evidence.first.applied, [
                'patch-quit-no-show',
                'patch-auto-launch',
                'patch-quit-no-show-fallback',
                'patch-shell-open-linux',
                'patch-flatpak-file-transfer',
            ]);
            assert.ok(fs.readFileSync(target, 'utf8').includes('|auto|quit|shell|flatpak'));
            assert.equal(evidence.second.reads, 1);
            assert.equal(evidence.second.writes, 0);
            assert.deepEqual(evidence.second.applied, []);
        } finally {
            fs.rmSync(app, { recursive: true, force: true });
        }
    });

    it('batches main.js auto-launch and clipboard transforms after WCO in one file pass', () => {
        const app = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-main-group-io-'));
        const mainDist = path.join(app, 'main-dist');
        fs.mkdirSync(mainDist);
        const target = path.join(mainDist, 'main.js');
        fs.writeFileSync(target, 'source');
        const runner = String.raw`
      const fs = require('node:fs');
      const auto = require('./build/scripts/patches/patch-auto-launch');
      const paste = require('./build/scripts/patches/patch-pasting-img');
      auto.patchAutoLaunch = content => content + '|auto';
      paste.patchMainContent = content => ({ content: content + '|paste', status: 'patched' });
      let reads = 0, writes = 0;
      const read = fs.readFileSync, write = fs.writeFileSync;
      const target = require('node:path').join(process.env.ZALO_APP_DIR, 'main-dist', 'main.js');
      fs.readFileSync = function(file, ...args) { if (file === target) reads++; return read.call(this, file, ...args); };
      fs.writeFileSync = function(file, ...args) { if (file === target) writes++; return write.call(this, file, ...args); };
      const steps = require('./build/scripts/utils/patch-groups').createMainJsFinalContentSteps();
      const result = require('./build/scripts/utils/patch-pipeline').runFileGroup({ targetPath: target, contentSteps: steps });
      process.stdout.write(JSON.stringify({ reads, writes, applied: result.applied }));
    `;
        try {
            const result = spawnSync(process.execPath, ['-e', runner], {
                cwd: ROOT,
                env: { ...process.env, ZALO_APP_DIR: app },
                encoding: 'utf8',
            });
            assert.equal(result.status, 0, result.stderr);
            const evidence = JSON.parse(result.stdout);
            assert.equal(evidence.reads, 1);
            assert.equal(evidence.writes, 1);
            assert.deepEqual(evidence.applied, ['patch-auto-launch', 'patch-pasting-img-main']);
            assert.equal(fs.readFileSync(target, 'utf8'), 'source|auto|paste');
        } finally {
            fs.rmSync(app, { recursive: true, force: true });
        }
    });

    it('batches native-loader and badge main.js transforms after the existing main bundle steps', () => {
        const app = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-main-tail-io-'));
        const mainDist = path.join(app, 'main-dist');
        fs.mkdirSync(mainDist);
        const target = path.join(mainDist, 'main.js');
        fs.writeFileSync(target, 'source');
        const runner = String.raw`
      const fs = require('node:fs');
      const os = require('./build/scripts/patches/patch-os-sys-info');
      const zcall = require('./build/scripts/patches/patch-zcall-native');
      const badge = require('./build/scripts/patches/patch-notification-badge');
      const flatpak = require('./build/scripts/patches/patch-flatpak-file-transfer');
      const network = require('./build/scripts/patches/patch-network-and-sync-fix');
      network.patchMainContent = content => ({ content: content + '|network' });
      network.verifyMainContent = () => {};
      os.patchMainContent = content => ({ content: content + '|os' });
      zcall.patchMainContent = content => ({ content: content + '|zcall' });
      badge.patchContent = content => ({ content: content + '|badge' });
      flatpak.patchBundleContent = content => ({ content: content + '|flatpak' });
      let reads = 0, writes = 0;
      const read = fs.readFileSync, write = fs.writeFileSync;
      const target = require('node:path').join(process.env.ZALO_APP_DIR, 'main-dist', 'main.js');
      fs.readFileSync = function(file, ...args) { if (file === target) reads++; return read.call(this, file, ...args); };
      fs.writeFileSync = function(file, ...args) { if (file === target) writes++; return write.call(this, file, ...args); };
      const steps = require('./build/scripts/utils/patch-groups').createMainJsTailContentSteps();
      const result = require('./build/scripts/utils/patch-pipeline').runFileGroup({ targetPath: target, contentSteps: steps });
      process.stdout.write(JSON.stringify({ reads, writes, applied: result.applied }));
    `;
        try {
            const result = spawnSync(process.execPath, ['-e', runner], {
                cwd: ROOT,
                env: { ...process.env, ZALO_APP_DIR: app },
                encoding: 'utf8',
            });
            assert.equal(result.status, 0, result.stderr);
            const evidence = JSON.parse(result.stdout.trim().split('\n').at(-1));
            assert.equal(evidence.reads, 1);
            assert.equal(evidence.writes, 1);
            assert.deepEqual(evidence.applied, [
                'patch-os-sys-info-main',
                'patch-zcall-native-main',
                'patch-notification-badge-main',
                'patch-network-and-sync-fix-main',
                'patch-flatpak-file-transfer-main',
            ]);
            assert.equal(fs.readFileSync(target, 'utf8'), 'source|os|zcall|badge|network|flatpak');
        } finally {
            fs.rmSync(app, { recursive: true, force: true });
        }
    });

    it('batches Flatpak and immediately-following DevTools transforms without changing their output order', () => {
        const flatpak = require('../scripts/patches/patch-flatpak-file-transfer');
        const devtools = require('../scripts/patches/patch-devtools');
        const source = 'function r(){return!1}n.r(t),n.d(t,"canOpenDevTools",function(){return r})';
        const baselineFlatpak = flatpak.patchFlatpakFileTransfer(source, false);
        const baseline = devtools.patchContent(baselineFlatpak);
        const optimized = flatpak.patchBundleContent(source, 'main.js', { batchDevtools: true });
        assert.equal(optimized.content, baseline.content);
        assert.equal(optimized.devtoolsStatus, 'patched');
        assert.equal(
            flatpak.patchFlatpakFileTransfer(source, false).includes('return!0'),
            false,
            'standalone Flatpak transform must not implicitly apply DevTools',
        );
    });

    it('batches auto-theme, clipboard and WCO preload transforms in baseline order', () => {
        const autoTheme = require('../scripts/patches/patch-auto-theme');
        const pastingImg = require('../scripts/patches/patch-pasting-img');
        const wco = require('../scripts/patches/patch-wco-react');
        const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-preload-group-'));
        const file = path.join(directory, 'preload-render.js');
        const source = `const api={getAppVisibilityStatus:{apiKey:"visibility",type:h.a.REQUEST}};${pastingImg.BUNDLE_MARKER};`;
        const baseline = wco.patchPreloadContent(
            pastingImg.patchContent(autoTheme.patchPreloadContent(source).content).content,
        ).content;
        fs.writeFileSync(file, source);
        const readFileSync = fs.readFileSync,
            writeFileSync = fs.writeFileSync;
        let reads = 0,
            writes = 0;
        fs.readFileSync = (target, ...args) => {
            if (target === file) reads++;
            return readFileSync.call(fs, target, ...args);
        };
        fs.writeFileSync = (target, ...args) => {
            if (target === file) writes++;
            return writeFileSync.call(fs, target, ...args);
        };
        try {
            const steps = [
                {
                    name: 'patch-auto-theme-preload',
                    transform: ({ content }) => ({
                        content: autoTheme.patchPreloadContent(content).content,
                    }),
                },
                {
                    name: 'patch-pasting-img-preload',
                    transform: ({ content }) => ({
                        content: pastingImg.patchContent(content).content,
                    }),
                },
                {
                    name: 'patch-wco-react-preload',
                    transform: ({ content }) => ({
                        content: wco.patchPreloadContent(content).content,
                    }),
                },
            ];
            const first = runFileGroup({ targetPath: file, contentSteps: steps });
            assert.deepEqual(
                first.applied,
                steps.map((step) => step.name),
            );
            assert.equal(readFileSync.call(fs, file, 'utf8'), baseline);
            assert.equal(reads, 1);
            assert.equal(writes, 1);
            reads = 0;
            writes = 0;
            const second = runFileGroup({ targetPath: file, contentSteps: steps });
            assert.equal(second.changed, false);
            assert.deepEqual(second.applied, []);
            assert.equal(reads, 1);
            assert.equal(writes, 0);
        } finally {
            fs.readFileSync = readFileSync;
            fs.writeFileSync = writeFileSync;
            fs.rmSync(directory, { recursive: true, force: true });
        }
    });

    it('batches offline preload after WCO in baseline order', () => {
        const app = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-preload-final-io-'));
        const mainDist = path.join(app, 'main-dist');
        fs.mkdirSync(mainDist);
        const target = path.join(mainDist, 'preload-render.js');
        fs.writeFileSync(target, 'source');
        const runner = String.raw`
      const fs = require('node:fs');
      const offline = require('./build/scripts/patches/patch-offline-startup');
      offline.patchPreloadContent = content => ({ content: content + '|offline', status: 'patched' });
      let reads = 0, writes = 0;
      const read = fs.readFileSync, write = fs.writeFileSync;
      const target = require('node:path').join(process.env.ZALO_APP_DIR, 'main-dist', 'preload-render.js');
      fs.readFileSync = function(file, ...args) { if (file === target) reads++; return read.call(this, file, ...args); };
      fs.writeFileSync = function(file, ...args) { if (file === target) writes++; return write.call(this, file, ...args); };
      const steps = require('./build/scripts/utils/patch-groups').createMainPreloadOfflineContentSteps();
      const result = require('./build/scripts/utils/patch-pipeline').runFileGroup({ targetPath: target, contentSteps: steps });
      process.stdout.write(JSON.stringify({ reads, writes, applied: result.applied }));
    `;
        try {
            const result = spawnSync(process.execPath, ['-e', runner], {
                cwd: ROOT,
                env: { ...process.env, ZALO_APP_DIR: app },
                encoding: 'utf8',
            });
            assert.equal(result.status, 0, result.stderr);
            const evidence = JSON.parse(result.stdout);
            assert.equal(evidence.reads, 1);
            assert.equal(evidence.writes, 1);
            assert.deepEqual(evidence.applied, ['patch-offline-startup-preload']);
            assert.equal(fs.readFileSync(target, 'utf8'), 'source|offline');
        } finally {
            fs.rmSync(app, { recursive: true, force: true });
        }
    });

    it('batches XDG transformation into the existing main.js file pass', () => {
        const app = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-xdg-grouped-io-'));
        const mainDist = path.join(app, 'main-dist');
        fs.mkdirSync(mainDist);
        const target = path.join(mainDist, 'main.js');
        fs.writeFileSync(target, 'getDefaultZaloReceivedFiles createAppPathManager');
        const runner = String.raw`
      const fs = require('node:fs');
      const xdg = require('./build/scripts/patches/patch-xdg-user-dirs');
      xdg.patchXdgUserDirs = content => content + '|xdg';
      let reads = 0, writes = 0;
      const read = fs.readFileSync, write = fs.writeFileSync;
      const target = require('node:path').join(process.env.ZALO_APP_DIR, 'main-dist', 'main.js');
      fs.readFileSync = function(file, ...args) { if (file === target) reads++; return read.call(this, file, ...args); };
      fs.writeFileSync = function(file, ...args) { if (file === target) writes++; return write.call(this, file, ...args); };
      const step = require('./build/scripts/utils/patch-groups').createXdgContentStep();
      const result = require('./build/scripts/utils/patch-pipeline').runFileGroup({ targetPath: target, contentSteps: [step] });
      process.stdout.write(JSON.stringify({ reads, writes, applied: result.applied }));
    `;
        try {
            const result = spawnSync(process.execPath, ['-e', runner], {
                cwd: ROOT,
                env: { ...process.env, ZALO_APP_DIR: app },
                encoding: 'utf8',
            });
            assert.equal(result.status, 0, result.stderr);
            const evidence = JSON.parse(result.stdout.trim().split('\n').at(-1));
            assert.equal(evidence.reads, 1);
            assert.equal(evidence.writes, 1);
            assert.deepEqual(evidence.applied, ['patch-xdg-user-dirs']);
            assert.equal(
                fs.readFileSync(target, 'utf8'),
                'getDefaultZaloReceivedFiles createAppPathManager|xdg',
            );
        } finally {
            fs.rmSync(app, { recursive: true, force: true });
        }
    });

    it('INV-4: computeConcurrencyLimit bounds workers by free RAM and maxWorkers cap', () => {
        assert.strictEqual(
            computeConcurrencyLimit({
                maxWorkers: 3,
                freeMemBytes: 400 * 1024 * 1024,
                cpuCount: 16,
            }),
            1,
        );
        assert.strictEqual(
            computeConcurrencyLimit({
                maxWorkers: 3,
                freeMemBytes: 1600 * 1024 * 1024,
                cpuCount: 16,
            }),
            2,
        );
        assert.strictEqual(
            computeConcurrencyLimit({
                maxWorkers: DEFAULT_MAX_WORKERS,
                freeMemBytes: 8192 * 1024 * 1024,
                cpuCount: 16,
            }),
            DEFAULT_MAX_WORKERS,
        );
    });

    it('INV-6: runBoundedPool aborts fail-fast when a task fails and tracks progress', async () => {
        const executed = [];
        const progressEvents = [];
        const tasks = [
            { name: 't1', label: 't1' },
            { name: 't2', label: 't2' },
            { name: 't3', label: 't3' },
            { name: 't4', label: 't4' },
        ];

        await assert.rejects(
            () =>
                runBoundedPool(tasks, {
                    maxWorkers: 2,
                    onProgress: (done, total, task) =>
                        progressEvents.push({ done, total, name: task.name }),
                    executor: async (task) => {
                        executed.push(task.name);
                        if (task.name === 't2') {
                            throw new Error('simulated patch failure');
                        }
                        return { ok: true, logs: [] };
                    },
                }),
            /simulated patch failure/,
        );

        assert.ok(executed.includes('t2'));
        assert.ok(progressEvents.length <= tasks.length);
    });

    it('serializes tasks sharing a heavy-bundle resource group without blocking other work', async () => {
        const activeHeavy = new Set();
        let maxHeavy = 0;
        const completed = [];
        const tasks = [
            { name: 'compact-app-pc', resourceGroup: 'large-pc-dist-ast' },
            { name: 'lazy-login', resourceGroup: 'large-pc-dist-ast' },
            { name: 'small-independent-task' },
        ];
        await runBoundedPool(tasks, {
            maxWorkers: 3,
            executor: async (task) => {
                const heavy = task.resourceGroup === 'large-pc-dist-ast';
                if (heavy) {
                    assert.equal(activeHeavy.size, 0, 'large PC bundle AST jobs must not overlap');
                    activeHeavy.add(task.name);
                    maxHeavy = Math.max(maxHeavy, activeHeavy.size);
                }
                await new Promise((resolve) => setTimeout(resolve, 10));
                if (heavy) activeHeavy.delete(task.name);
                completed.push(task.name);
                return { ok: true };
            },
        });
        assert.equal(maxHeavy, 1);
        assert.deepEqual(new Set(completed), new Set(tasks.map((task) => task.name)));
    });

    it('Snippet AST extractor skips braces inside strings, templates, comments, and regex literals (including after keywords)', () => {
        const src = [
            'const a = "{"; const b = \'}\';',
            'const r = /\\{fake\\}/g;',
            'function f() { return /\\}/; }',
            'function div(a) { return a++/2; }',
            'const t = `hello ${"}" + `${1}` /* } */} {world}`;',
            'const m = new class { foo() { return "}{"; } changeToLang() { /* } */ return 1; } };',
        ].join('\n');

        const clsIdx = src.indexOf('new class {');
        const openIdx = src.indexOf('{', clsIdx);
        const block = astTransform.extractBlockFrom(src, openIdx, {
            includePrefixRe: /new\s+class\s*$/,
        });
        assert.ok(block, 'extractBlockFrom should find the class block');
        assert.ok(block.snippet.startsWith('new class {'));
        assert.ok(block.snippet.endsWith('}'));
        assert.ok(block.snippet.includes('changeToLang()'));

        const anchorIdx = src.indexOf('return 1;');
        const enclosed = astTransform.extractEnclosingBlock(src, anchorIdx, { levels: 1 });
        assert.ok(enclosed, 'extractEnclosingBlock should find method body');
        assert.ok(enclosed.snippet.includes('return 1;'));
    });

    it('INV-6 (real worker_threads): runBoundedPool fails fast and terminates active workers on worker error', async () => {
        const tasks = [
            { type: 'patch', name: '__non_existent_patch_for_test__', label: 'failing-worker' },
            { type: 'patch', name: 'patch-sqlite3', label: 'sqlite3' },
        ];
        await assert.rejects(
            () => runBoundedPool(tasks, { maxWorkers: 2, verbose: false }),
            /Cannot find module|failed/,
        );
    });
});
