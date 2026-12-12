// @ts-nocheck
const fs = require('fs');
const path = require('path');

const logger = require('../utils/logger');

const { APP_PC_DIST, APP_MAIN_DIST, resolveLazyLoginBundles } = require('../utils/paths');

const TFA_REPLACEMENTS = [
    // 2FA is exposed through the UI gate controlled by tfa.enable.
    [
        /function ([\w$]+)\(\)\{return\s*(?:!!\(navigator\.platform&&\/\^Linux\/i\.test\(navigator\.platform\)\)\|\|)?!![\w$]+\.default\.tfa\.enable\}/g,
        'function $1(){return!0}',
    ],
];
const SOCKET_REPLACEMENTS = [
    // Sync V2 request/query frames use the chat socket, so its flag stays enabled.
    [
        /[A-Za-z_$][\w$]*\.getItem\("off_socket"\)&&\(([A-Za-z_$][\w$]*)\.(setttings|config\.settings)\.features\.socket=\{enable_chat_socket:!1\}\)/g,
        '$1.$2.features.socket=Object.assign({},$1.$2.features.socket,{enable_chat_socket:!0})',
    ],
];
const BUNDLE_REPLACEMENTS = [
    ...TFA_REPLACEMENTS,
    // Disables the legacy notification-center entry after the server config merge; that flag hides the main-tab bell.
    [
        /([A-Za-z_$][\w$]*\.default\.noti_center_config)=Object\(([A-Za-z_$][\w$]*)\.a\)\(Object\(\2\.a\)\(\{\},\1\),([A-Za-z_$][\w$]*)\.setttings\.features\.noti_center_config\)(?!,\1\.disable=0)/g,
        '$1=Object($2.a)(Object($2.a)({},$1),$3.setttings.features.noti_center_config),$1.disable=0',
    ],
    ...SOCKET_REPLACEMENTS,
];
const PRELOAD_SQLITE_REPLACEMENTS = [
    [
        'cross_setting:{offFeature:!1,isMobileSupport:!1,',
        'cross_setting:{enable:!0,offFeature:!1,isMobileSupport:!0,',
    ],
];
const STARTUP_REPLACEMENTS = [
    // The Sync V2 feature flag is enabled as if the server rolled it out; routing stays native.
    [
        /([A-Za-z_$][\w$]*=\{\[`\$\{[A-Za-z_$][\w$]*\}`\]:)!1(,\[`\$\{[A-Za-z_$][\w$]*\}`\]:!1,\[`\$\{[A-Za-z_$][\w$]*\}`\]:!0,)/g,
        '$1!0$2',
    ],
    // The V1 Settings entry is enabled even when the stored flag is missing.
    [
        /isEnable\(\)\{const \w+=this\.config\.get\("cross_setting\.offFeature"\),\w+=this\.config\.get\("cross_setting\.enable"\);return!\w+&&\w+\}/g,
        'isEnable(){return !0}',
    ],
];
function patchContent(content, replacements) {
    let updated = content;
    for (const [from, to] of replacements) {
        if (typeof from === 'string')
            updated = updated.includes(from) ? updated.replaceAll(from, to) : updated;
        else {
            from.lastIndex = 0;
            if (from.test(updated)) {
                from.lastIndex = 0;
                updated = updated.replace(from, to);
            }
        }
    }
    return { content: updated, changed: updated !== content };
}
function patchPcBundleContent(content) {
    return patchContent(content, BUNDLE_REPLACEMENTS);
}
function patchDefaultLoginContent(content) {
    return patchContent(content, BUNDLE_REPLACEMENTS);
}
function patchMainContent(content) {
    return patchContent(content, [[BACKUP_FLAGS, '$1!0$2!0']]);
}
function patchStartupContent(content) {
    return patchContent(content, STARTUP_REPLACEMENTS);
}
function verifyPcBundleContent(content, label = 'PC bundle') {
    if (/\.default\.tfa\.enable/.test(content)) {
        throw new Error(`network-and-sync fix not applied, Zalo changed: ${label}: 2FA gate`);
    }
}
function verifyMainContent(content, label = 'main.js') {
    if (!content || !/const [\w$]+=!0,[\w$]+="--backupdata"/.test(content)) {
        throw new Error(`network-and-sync fix not applied, Zalo changed: ${label}: backup flags`);
    }
}

/**
 * Patch Zalo sync settings for Linux:
 * 1. Simulate a server `enable:true` for Sync V2. Zalo's own routing then picks
 *    V2 and falls back to V1 when the flag is off; no route/source gate forced.
 * 2. Keep the V1 Settings entry visible even though Linux profiles have no
 *    stored cross_setting.enable flag.
 * 3. Keep the chat zsocket enabled because Sync V2 request/query frames only
 *    travel over it; the long-polling fallback cannot send them.
 * 4. Keep the local cross_setting flags enabled in preload-sqlite.js.
 * 5. The legacy notification-center flag is forced off after the server merge, which hides the main-tab bell.
 * 6. Enable the 2FA UI gate.
 * 7. Enable the SQLite backup data adapter flags in the main process.
 */
async function main({ skipGroupedTargets = false, skipGroupedStartup = false } = {}) {
    const pcDistDir = APP_PC_DIST;
    const mainDistDir = APP_MAIN_DIST;
    const lazyDir = path.join(pcDistDir, 'lazy');

    if (!fs.existsSync(pcDistDir)) {
        logger.warn('pc-dist directory not found, skipping network-and-sync fix');
        return;
    }

    const verifiedContents = new Map();
    function patchFile(filePath, replacements) {
        if (!fs.existsSync(filePath)) {
            return false;
        }

        const original = fs.readFileSync(filePath, 'utf8');
        const result = patchContent(original, replacements);
        verifiedContents.set(filePath, result.content);

        if (result.changed) {
            fs.writeFileSync(filePath, result.content, 'utf8');
            logger.dim(`Applied network & sync fix to ${path.basename(filePath)}`);
            return true;
        }
        return false;
    }

    function findFiles(dir, pattern, entries) {
        if (!fs.existsSync(dir)) return [];
        return (entries || fs.readdirSync(dir))
            .filter((f) => pattern.test(f))
            .map((f) => path.join(dir, f));
    }

    // gwig network manager, shared by the renderer and worker bundles.
    // 1. main-startup bundle in lazy/
    const pcEntries = skipGroupedTargets ? [] : fs.readdirSync(pcDistDir);
    const lazyEntries =
        skipGroupedTargets && skipGroupedStartup
            ? []
            : fs.existsSync(lazyDir)
              ? fs.readdirSync(lazyDir)
              : [];
    const compactFiles = skipGroupedTargets
        ? []
        : findFiles(pcDistDir, /^compact-app-pc\..*\.js$/, pcEntries);
    const startupFiles = skipGroupedStartup
        ? []
        : findFiles(lazyDir, /^main-startup\..*\.js$/, lazyEntries);
    for (const f of startupFiles) {
        patchFile(f, STARTUP_REPLACEMENTS);
    }

    // 2. default-login bundle in lazy/
    const defaultLoginFiles = skipGroupedTargets
        ? []
        : resolveLazyLoginBundles(pcDistDir, lazyEntries);
    if (!skipGroupedTargets) for (const f of defaultLoginFiles) patchFile(f, BUNDLE_REPLACEMENTS);

    // 3. Other worker & renderer bundles
    const otherBundles = skipGroupedTargets
        ? []
        : [
              ...compactFiles,
              ...findFiles(pcDistDir, /^search-worker\..*\.js$/, pcEntries),
              ...findFiles(pcDistDir, /^sync-v2-sub-worker\..*\.js$/, pcEntries),
          ];
    if (!skipGroupedTargets) for (const f of otherBundles) patchFile(f, BUNDLE_REPLACEMENTS);

    // 4. preload-sqlite.js cross-sync flags are enabled.
    const preloadSqlite = path.join(mainDistDir, 'preload-sqlite.js');
    if (fs.existsSync(preloadSqlite)) {
        patchFile(preloadSqlite, PRELOAD_SQLITE_REPLACEMENTS);
    }

    // 5. SQLite backup data adapter flag is enabled in the main process.
    for (const name of skipGroupedTargets
        ? ['utility-process-sqlite.js']
        : ['main.js', 'utility-process-sqlite.js']) {
        const file = path.join(mainDistDir, name);
        if (fs.existsSync(file)) patchFile(file, [[BACKUP_FLAGS, '$1!0$2!0']]);
    }

    verify(pcDistDir, mainDistDir, defaultLoginFiles, {
        compactFiles,
        contents: verifiedContents,
        skipGroupedTargets,
    });
    logger.success('Network and sync patches applied');
}

const BACKUP_FLAGS =
    /(const [\w$]+=)!1(,[\w$]+="--backupdata",[\w$]+="ABORT_BACKING_UP_FOR_ALL_SESSION",[\w$]+="CREATE_BACKING_UP_FOR_NO_SESSION";const [\w$]+=)!1/;

// A missing sync/2FA marker makes the build fail instead of shipping a changed bundle.
function verify(
    pcDistDir,
    mainDistDir,
    defaultLoginFiles,
    { compactFiles, contents = new Map(), skipGroupedTargets = false } = {},
) {
    const read = (file) => {
        if (contents.has(file)) return contents.get(file);
        return fs.existsSync(file) ? fs.readFileSync(file, 'utf8') : null;
    };
    const missing = [];

    if (!skipGroupedTargets) {
        const compact =
            compactFiles ||
            fs
                .readdirSync(pcDistDir)
                .filter((f) => /^compact-app-pc\..*\.js$/.test(f))
                .map((f) => path.join(pcDistDir, f));
        const bundles = [...compact, ...defaultLoginFiles];
        if (!bundles.length) missing.push('compact-app-pc / default-login bundles not found');
        for (const file of bundles) {
            const content = read(file);
            if (content === null) {
                missing.push(`${path.basename(file)}: file not found`);
                continue;
            }
            if (/\.default\.tfa\.enable/.test(content))
                missing.push(`${path.basename(file)}: 2FA gate`);
        }
    }

    // The file is optional in partial standalone runs and required when present.
    const sqlite = read(path.join(mainDistDir, 'preload-sqlite.js'));
    if (sqlite !== null && !sqlite.includes('cross_setting:{enable:!0,')) {
        missing.push('preload-sqlite.js: cross_setting');
    }

    for (const name of skipGroupedTargets
        ? ['utility-process-sqlite.js']
        : ['main.js', 'utility-process-sqlite.js']) {
        const content = read(path.join(mainDistDir, name));
        if (content !== null && !/const [\w$]+=!0,[\w$]+="--backupdata"/.test(content)) {
            missing.push(`${name}: backup flags`);
        }
    }

    if (missing.length) {
        throw new Error('network-and-sync fix not applied, Zalo changed: ' + missing.join('; '));
    }
}

if (require.main === module) {
    main();
}

module.exports = {
    main,
    BACKUP_FLAGS,
    patchContent,
    patchPcBundleContent,
    patchDefaultLoginContent,
    patchMainContent,
    patchStartupContent,
    STARTUP_REPLACEMENTS,
    verifyPcBundleContent,
    verifyMainContent,
};
