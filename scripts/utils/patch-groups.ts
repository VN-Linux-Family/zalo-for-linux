'use strict';

const fs = require('fs');
const path = require('path');
const { APP_MAIN_DIST, APP_PC_DIST } = require('./paths');
const { runFileGroup } = require('./patch-pipeline');

const patchTitlebarLinux = require('../patches/patch-titlebar-linux');
const patchWindowMinHeight = require('../patches/patch-window-min-height');
const patchLinuxGuards = require('../patches/patch-linux-guards');
const patchQuitNoShow = require('../patches/patch-quit-no-show');
const patchShellOpenLinux = require('../patches/patch-shell-open-linux');
const patchAutoTheme = require('../patches/patch-auto-theme');
const patchAutoLaunch = require('../patches/patch-auto-launch');
const patchCallgate = require('../patches/patch-zcall-callgate');
const patchLanguageBridge = require('../patches/patch-zalo-language-bridge');
const patchPluginComponentRegistry = require('../patches/patch-plugin-component-registry');
const patchDiskSpace = require('../patches/patch-disk-space');
const patchZocrPcDist = require('../patches/patch-zocr-pc-dist');
const patchWcoReact = require('../patches/patch-wco-react');
const patchAppLockTitlebar = require('../patches/patch-app-lock-titlebar');
const patchOfflineStartup = require('../patches/patch-offline-startup');
const patchCallSignalFix = require('../patches/patch-call-signal-fix');
const patchOsSysInfo = require('../patches/patch-os-sys-info');
const patchZcallNative = require('../patches/patch-zcall-native');
const patchZcapLinux = require('../patches/patch-zcap-linux');
const patchScreenshotModeMenu = require('../patches/patch-screenshot-mode-menu');
const patchNotificationBadge = require('../patches/patch-notification-badge');
const patchNetworkAndSync = require('../patches/patch-network-and-sync-fix');
const patchDevtools = require('../patches/patch-devtools');
const patchDownloadIdleTimeout = require('../patches/patch-download-idle-timeout');
const { patchXdgUserDirs } = require('../patches/patch-xdg-user-dirs');

function devtoolsStep() {
    return {
        name: 'patch-devtools',
        transform: ({ content }) => {
            const result = patchDevtools.patchContent(content);
            if (result.status === 'missing') {
                throw new Error('DevTools patch not applied, canOpenDevTools changed');
            }
            return { content: result.content };
        },
    };
}

function createMainJsFinalContentSteps() {
    return [
        {
            name: 'patch-auto-launch',
            transform: ({ content }) => ({ content: patchAutoLaunch.patchAutoLaunch(content) }),
        },
    ];
}

function createMainJsTailContentSteps() {
    const mainJsPath = path.join(APP_MAIN_DIST, 'main.js');
    return [
        {
            name: 'patch-os-sys-info-main',
            transform: ({ content }) => ({
                content: patchOsSysInfo.patchMainContent(content).content,
            }),
        },
        {
            name: 'patch-zcall-native-main',
            transform: ({ content }) => ({
                content: patchZcallNative.patchMainContent(content, mainJsPath).content,
            }),
        },
        {
            name: 'patch-notification-badge-main',
            transform: ({ content }) => ({
                content: patchNotificationBadge.patchContent(content).content,
            }),
        },
        createXdgContentStep(),
        {
            name: 'patch-network-and-sync-fix-main',
            transform: ({ content }) => {
                const result = patchNetworkAndSync.patchMainContent(content);
                patchNetworkAndSync.verifyMainContent(result.content);
                return { content: result.content };
            },
        },
        {
            name: 'patch-download-idle-timeout-main',
            transform: ({ content }) => ({
                content: patchDownloadIdleTimeout.transformContent(content, 'main.js'),
            }),
        },
    ];
}

function createXdgContentStep() {
    return {
        name: 'patch-xdg-user-dirs',
        transform: ({ content }) => {
            if (
                !content.includes('getDefaultZaloReceivedFiles') ||
                !content.includes('createAppPathManager')
            ) {
                return { content };
            }
            return { content: patchXdgUserDirs(content) };
        },
    };
}

function createMainPreloadOfflineContentSteps() {
    return [
        {
            name: 'patch-offline-startup-preload',
            transform: ({ content }) => ({
                content: patchOfflineStartup.patchPreloadContent(content).content,
            }),
        },
        createXdgContentStep(),
    ];
}

const PC_DIST_TARGETS = {
    'compact-app-pc': {
        pattern: path.join(APP_PC_DIST, 'compact-app-pc.*.js'),
        withLanguageBridge: true,
        requireCallgate: true,
    },
    'lazy-login': {
        resolve: (entries) =>
            patchAppLockTitlebar.resolvePrimaryLoginSharedWorkerTarget(APP_PC_DIST, entries),
        pattern: path.join(APP_PC_DIST, 'lazy', 'default-login-main-startup-shared-worker.*.js'),
        withLanguageBridge: true,
        requireCallgate: true,
    },
    'search-worker': {
        pattern: path.join(APP_PC_DIST, 'search-worker.*.js'),
        withLanguageBridge: false,
        requireCallgate: false,
    },
    'sync-v2-sub-worker': {
        pattern: path.join(APP_PC_DIST, 'sync-v2-sub-worker.*.js'),
        withLanguageBridge: false,
        requireCallgate: false,
    },
};

function runPcDistBundleGroup(bundleKey) {
    const spec = PC_DIST_TARGETS[bundleKey];
    if (!spec) {
        throw new Error(`Unknown pc-dist bundle key: ${bundleKey}`);
    }

    // Native Settings and its controls execute in render.*.js, not in the
    // compact-app-pc bundle. Keep the renderer bootstrap patched whenever the
    // generic PC bundle patch group is applied, otherwise a clean rebuild can
    // silently drop the runtime that publishes native component exports.
    const pcEntries = bundleKey === 'lazy-login' ? undefined : fs.readdirSync(APP_PC_DIST);
    if (bundleKey === 'compact-app-pc')
        patchPluginComponentRegistry.patchRenderBundle(APP_PC_DIST, pcEntries);
    const lazyDirectory = path.join(APP_PC_DIST, 'lazy');
    const lazyEntries =
        bundleKey === 'lazy-login' && fs.existsSync(lazyDirectory)
            ? fs.readdirSync(lazyDirectory, { withFileTypes: true })
            : undefined;
    const targetPath = spec.resolve
        ? spec.resolve(lazyEntries)
        : patchCallgate.resolveGlobTarget(spec.pattern, pcEntries);
    if (!targetPath) {
        throw new Error(`pc-dist target not found for ${bundleKey}: ${spec.pattern}`);
    }

    const contentSteps = [];
    if (bundleKey === 'compact-app-pc' || bundleKey === 'lazy-login') {
        contentSteps.push({
            name: 'patch-plugin-component-registry',
            transform: ({ content }) => {
                const result = patchPluginComponentRegistry.patchContent(content);
                return { content: result.content };
            },
        });
    }
    if (spec.withLanguageBridge) {
        contentSteps.push({
            name: 'patch-zalo-language-bridge',
            transform: ({ content }) => {
                if (content.includes(patchLanguageBridge.EVENT_BRIDGE)) return { content };
                const res = patchLanguageBridge.patchContent(content);
                return { content: res.content };
            },
        });
    }
    const xdgStep = createXdgContentStep();

    contentSteps.push(
        {
            name: 'patch-zcall-callgate',
            transform: ({ content }) => {
                const support = patchCallgate.patchCallBundleContent(content);
                let updated = support.content;
                if (patchCallgate.isFullyPatched(updated)) {
                    return { content: updated };
                }
                if (!spec.requireCallgate && !patchCallgate.hasCallgateTargetSignature(content)) {
                    return { content: updated };
                }
                const snippetRes = patchCallgate.patchCallgateViaSnippetAst(updated);
                if (snippetRes.editCount > 0) return { content: snippetRes.content };
                const { parseAst, applyEdits } = require('./ast-transform');
                try {
                    const root = parseAst(updated);
                    const { edits } = patchCallgate.collectCallgateEdits(updated, root);
                    if (edits.length > 0) return { content: applyEdits(root, edits) };
                } catch (_) {}
                if (!updated.includes(patchCallgate.ORIGINAL)) {
                    if (support.changed) return { content: updated };
                    throw new Error(
                        `callgate patch not applied: ${path.basename(targetPath)}: kernel gate`,
                    );
                }
                updated = updated.split(patchCallgate.ORIGINAL).join(patchCallgate.PATCHED);
                return { content: updated };
            },
        },
        {
            name: 'patch-disk-space',
            transform: ({ content }) => ({ content: patchDiskSpace.patchDiskSpace(content) }),
        },
        {
            name: 'patch-zocr-pc-dist',
            transform: ({ content }) => {
                if (!content.includes('ocr-text-overlay')) return { content };
                return { content: patchZocrPcDist.patch(content) };
            },
        },
    );

    if (bundleKey === 'compact-app-pc' || bundleKey === 'lazy-login') {
        // These patches share this bundle's existing read/transform/write pass.
        contentSteps.push(
            {
                name: 'patch-wco-react',
                transform: ({ content }) =>
                    patchWcoReact.hasThemeHookSignature(content)
                        ? { content: patchWcoReact.patchReactContent(content).content }
                        : { content },
            },
            {
                name: 'patch-app-lock-titlebar',
                transform: ({ content }) => ({
                    content: patchAppLockTitlebar.patchContent(content).content,
                }),
            },
        );
        if (bundleKey === 'lazy-login') {
            contentSteps.push({
                name: 'patch-offline-startup-auth',
                transform: ({ content }) => ({
                    content: patchOfflineStartup.patchAuthBundle(content),
                }),
            });
        }
        contentSteps.push({
            name: 'patch-screenshot-mode-menu',
            transform: ({ content, targetPath }) => {
                const result = patchScreenshotModeMenu.patchContent(content);
                if (result.status === 'missing') {
                    throw new Error(
                        `screenshot mode menu patch not applied, Zalo changed: ${path.basename(targetPath)}`,
                    );
                }
                return { content: result.content };
            },
        });
        contentSteps.push({
            name: 'patch-call-signal-fix',
            transform: ({ content, targetPath }) => {
                const result = patchCallSignalFix.patchContent(content);
                if (result.missing.length) {
                    throw new Error(
                        `call-signal fix not applied, Zalo changed: ${path.basename(targetPath)}: ${result.missing.join(', ')}`,
                    );
                }
                return { content: result.content };
            },
        });
        contentSteps.push(xdgStep);
    } else {
        contentSteps.push(xdgStep);
    }

    contentSteps.push({
        name: 'patch-network-and-sync-fix',
        transform: ({ content, targetPath }) => {
            const result =
                bundleKey === 'lazy-login'
                    ? patchNetworkAndSync.patchDefaultLoginContent(content)
                    : patchNetworkAndSync.patchPcBundleContent(content);
            if (bundleKey === 'compact-app-pc' || bundleKey === 'lazy-login') {
                patchNetworkAndSync.verifyPcBundleContent(
                    result.content,
                    path.basename(targetPath),
                );
            }
            return { content: result.content };
        },
    });

    const result = runFileGroup({ targetPath, contentSteps });
    if (bundleKey === 'lazy-login') {
        for (const fallbackPath of patchWcoReact.findLoginStartupFallbackTargets(
            lazyDirectory,
            lazyEntries,
        )) {
            runFileGroup({
                targetPath: fallbackPath,
                contentSteps: [
                    {
                        name: 'patch-wco-react',
                        transform: ({ content }) => ({
                            content: patchWcoReact.patchLoginStartupContent(content).content,
                        }),
                    },
                ],
            });
        }
        for (const entry of lazyEntries || []) {
            if (!entry.isFile() || !/^main-startup\.[^.]+\.js$/.test(entry.name)) continue;
            runFileGroup({
                targetPath: path.join(lazyDirectory, entry.name),
                contentSteps: [
                    xdgStep,
                    {
                        name: 'patch-network-and-sync-fix-startup',
                        transform: ({ content }) => ({
                            content: patchNetworkAndSync.patchStartupContent(content).content,
                        }),
                    },
                ],
            });
        }
    }
    return result;
}

async function runMainDistGroup() {
    const mainJsPath = path.join(APP_MAIN_DIST, 'main.js');
    if (fs.existsSync(mainJsPath)) {
        runFileGroup({
            targetPath: mainJsPath,
            astSteps: [
                {
                    name: 'patch-titlebar-linux',
                    isAlreadyPatched: (content) =>
                        content.includes('__zaloPhotoViewer=!0') &&
                        content.includes('titleBarOverlay:"linux"===process.platform'),
                    collectEdits: ({ content, root }) =>
                        patchTitlebarLinux.collectEdits(content, root),
                },
                {
                    name: 'patch-window-min-height',
                    isAlreadyPatched: (content) => patchWindowMinHeight.isAlreadyPatched(content),
                    collectEdits: ({ content, root }) =>
                        patchWindowMinHeight.collectEdits(content, root),
                },
                {
                    name: 'patch-linux-guards',
                    isAlreadyPatched: (content) =>
                        content.includes(patchLinuxGuards.PLATFORM_GUARD),
                    collectEdits: ({ content, root }) =>
                        patchLinuxGuards.collectEdits(content, root),
                },
                {
                    name: 'patch-quit-no-show',
                    isAlreadyPatched: patchQuitNoShow.isAlreadyPatched,
                    collectEdits: ({ content, root }) =>
                        patchQuitNoShow.collectEdits(content, root),
                },
                {
                    name: 'patch-shell-open-linux',
                    isAlreadyPatched: (content) =>
                        /if\("linux"===process\.platform&&([A-Za-z_$][\w$]*)\.isDirectory\(\)\)return [A-Za-z_$][\w$]*\(([A-Za-z_$][\w$]*)\)/.test(
                            content,
                        ),
                    collectEdits: ({ content, root }) =>
                        patchShellOpenLinux.collectEdits(content, root),
                },
                {
                    name: 'patch-auto-theme',
                    isAlreadyPatched: (content) => content.includes('zalo-linux-theme-change'),
                    collectEdits: ({ content, root }) =>
                        patchAutoTheme.collectMainEdits(content, root),
                },
            ],
            contentSteps: [
                {
                    name: 'patch-titlebar-content',
                    transform: ({ content }) => ({
                        content: patchTitlebarLinux.patchTitlebarContent(content),
                    }),
                },
                {
                    name: 'patch-window-min-height-fallback',
                    transform: ({ content }) => ({
                        content: patchWindowMinHeight.patchInitSizeFallback(content),
                    }),
                },
                {
                    name: 'patch-quit-no-show-fallback',
                    transform: ({ content }) => {
                        if (patchQuitNoShow.isAlreadyPatched(content)) return { content };
                        return { content: patchQuitNoShow.patchQuitContent(content) };
                    },
                },
                {
                    name: 'patch-shell-open-linux-fallback',
                    transform: ({ content }) => {
                        if (
                            /if\("linux"===process\.platform&&([A-Za-z_$][\w$]*)\.isDirectory\(\)\)return [A-Za-z_$][\w$]*\(([A-Za-z_$][\w$]*)\)/.test(
                                content,
                            )
                        ) {
                            return { content };
                        }
                        return { content: patchShellOpenLinux.patchShellOpenLinux(content) };
                    },
                },
                {
                    name: 'patch-wco-react-main',
                    transform: ({ content }) => ({
                        content: patchWcoReact.patchMainContent(content).content,
                    }),
                },
                {
                    name: 'patch-zcap-linux',
                    transform: ({ content }) => {
                        patchZcapLinux.install();
                        return { content: patchZcapLinux.patchContent(content).content };
                    },
                },
                {
                    name: 'patch-zocr-main-flag',
                    transform: ({ content }) => ({
                        content: patchZocrPcDist.patchMainContent(content).content,
                    }),
                },
                devtoolsStep(),
                ...createMainJsFinalContentSteps(),
                ...createMainJsTailContentSteps(),
            ],
        });
    }

    const preloadPath = path.join(APP_MAIN_DIST, 'preload-render.js');
    runFileGroup({
        targetPath: preloadPath,
        contentSteps: [
            {
                name: 'patch-auto-theme-preload',
                transform: ({ content }) => ({
                    content: patchAutoTheme.patchPreloadContent(content).content,
                }),
            },
            {
                name: 'patch-wco-react-preload',
                transform: ({ content }) => ({
                    content: patchWcoReact.patchPreloadContent(content).content,
                }),
            },
            ...createMainPreloadOfflineContentSteps(),
        ],
    });

    // Call settings live in the SQLite preload, not in the renderer bundles.
    const preloadSqlitePath = path.join(APP_MAIN_DIST, 'preload-sqlite.js');
    if (fs.existsSync(preloadSqlitePath)) {
        runFileGroup({
            targetPath: preloadSqlitePath,
            contentSteps: [
                {
                    name: 'patch-zcall-callgate-preload',
                    transform: ({ content }) => ({
                        content: patchCallgate.patchPreloadSqliteContent(content).content,
                    }),
                },
            ],
        });
    }

    // Remaining non-AST main-dist patches. compact-app.js has its own disjoint group.
    const remaining = [
        { name: 'patch-db-cross-v4', args: [] },
        { name: 'patch-os-sys-info', args: [{ skipGroupedMainJs: true }] },
        { name: 'patch-zcall-native', args: [undefined, { skipGroupedMainJs: true }] },
        { name: 'patch-notification-badge', args: [{ skipGroupedMainJs: true }] },
        { name: 'patch-zadark-keep', args: [] },
    ];
    for (const { name, args } of remaining) {
        await Promise.resolve(require(`../patches/${name}`).main(...args));
    }
}

function runCompactAppGroup() {
    const compactAppPath = path.join(APP_MAIN_DIST, 'compact-app.js');
    if (!fs.existsSync(compactAppPath)) return;
    return runFileGroup({
        targetPath: compactAppPath,
        astSteps: [
            {
                name: 'patch-window-min-height',
                isAlreadyPatched: (content) =>
                    !content.includes('SizeConstants:') ||
                    patchWindowMinHeight.isAlreadyPatched(content),
                collectEdits: ({ content, root }) =>
                    patchWindowMinHeight.collectEdits(content, root),
            },
            {
                name: 'patch-quit-no-show',
                isAlreadyPatched: patchQuitNoShow.isAlreadyPatched,
                collectEdits: ({ content, root }) => patchQuitNoShow.collectEdits(content, root),
            },
        ],
        contentSteps: [
            {
                name: 'patch-window-min-height-fallback',
                transform: ({ content }) => ({
                    content: patchWindowMinHeight.patchInitSizeFallback(content),
                }),
            },
            {
                name: 'patch-auto-launch',
                transform: ({ content }) => ({ content: patchAutoLaunch.patchAutoLaunch(content) }),
            },
            {
                name: 'patch-quit-no-show-fallback',
                transform: ({ content }) =>
                    patchQuitNoShow.isAlreadyPatched(content)
                        ? { content }
                        : { content: patchQuitNoShow.patchQuitContent(content) },
            },
            {
                name: 'patch-shell-open-linux',
                transform: ({ content }) => {
                    if (!content.includes('Mz8P:function') || !content.includes('shell.openPath'))
                        return { content };
                    return { content: patchShellOpenLinux.patchShellOpenLinux(content) };
                },
            },
            createXdgContentStep(),
            {
                name: 'patch-zocr-main-flag',
                transform: ({ content }) => ({
                    content: patchZocrPcDist.patchMainContent(content).content,
                }),
            },
            devtoolsStep(),
            {
                name: 'patch-download-idle-timeout',
                transform: ({ content }) => ({
                    content: patchDownloadIdleTimeout.transformContent(content, 'compact-app.js'),
                }),
            },
        ],
    });
}

module.exports = {
    PC_DIST_TARGETS,
    createMainJsFinalContentSteps,
    createMainJsTailContentSteps,
    createXdgContentStep,
    createMainPreloadOfflineContentSteps,
    runPcDistBundleGroup,
    runMainDistGroup,
    runCompactAppGroup,
};
