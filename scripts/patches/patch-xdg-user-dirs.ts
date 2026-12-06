const fs = require('fs-extra');
const path = require('path');
const logger = require('../utils/logger');

const { APP_DIR, APP_MAIN_DIST, APP_PC_DIST } = require('../utils/paths');
const BUNDLE_DIRS = [APP_MAIN_DIST, APP_PC_DIST];

const PATH_MODULE_EXPORT_PATTERN =
    /n\.d\(t,"gethomeDirSyncAlt",(?:\()?function\(\)\{return [A-Za-z_$][\w$]*\}\)?,/;
const LOCALIZED_EXPORTS =
    'n.d(t,"getdocumentsDir",(function(){return zflGetDocumentsDir})),' +
    'n.d(t,"getdocumentsDirSync",(function(){return zflGetDocumentsDirSync})),' +
    'n.d(t,"getdownloadsDir",(function(){return zflGetDownloadsDir})),' +
    'n.d(t,"getdownloadsDirSync",(function(){return zflGetDownloadsDirSync})),' +
    'n.d(t,"resolveLocalizedUserPath",(function(){return zflResolveLocalizedUserPath})),';

function addLocalizedPathExports(content) {
    if (content.includes('"getdownloadsDir"')) return content;

    const match = content.match(PATH_MODULE_EXPORT_PATTERN);
    if (!match) {
        throw new Error('App path module export anchor not found.');
    }

    const insertAt = match.index + match[0].length;
    return content.slice(0, insertAt) + LOCALIZED_EXPORTS + content.slice(insertAt);
}

function addLocalizedPathHelpers(content) {
    if (content.includes('zflGetDownloadsDir=async()=>')) return content;

    const managerAndPathPattern =
        /const ([A-Za-z_$][\w$]*)=[^,;]*createAppPathManager\(\),([A-Za-z_$][\w$]*)=([^,;]+),/;
    const match = content.match(managerAndPathPattern);
    if (!match) {
        throw new Error('App path manager anchor not found.');
    }

    const [anchor, manager, pathApi, pathValue] = match;
    const helpers =
        `const ${manager}=${anchor.slice(anchor.indexOf('=') + 1, anchor.indexOf(','))},` +
        `${pathApi}=${pathValue},` +
        `zflGetDocumentsDir=async()=>${pathApi}.join(await ${manager}.getPath("documents"),${pathApi}.sep),` +
        `zflGetDocumentsDirSync=()=>${pathApi}.join(${manager}.getPathSync("documents"),${pathApi}.sep),` +
        `zflGetDownloadsDir=async()=>${pathApi}.join(await ${manager}.getPath("downloads"),${pathApi}.sep),` +
        `zflGetDownloadsDirSync=()=>${pathApi}.join(${manager}.getPathSync("downloads"),${pathApi}.sep),` +
        `zflResolveLocalizedUserPath=e=>{` +
        `if(${pathApi}.isAbsolute(e))return ${pathApi}.resolve(e);` +
        `const t=e.split(/[\\\\/]+/),n=t[0].toLowerCase();` +
        `return"documents"===n?${pathApi}.resolve(zflGetDocumentsDirSync(),...t.slice(1)):` +
        `"downloads"===n?${pathApi}.resolve(zflGetDownloadsDirSync(),...t.slice(1)):` +
        `${pathApi}.resolve(${manager}.getPathSync("home"),e)` +
        `},`;

    return content.replace(anchor, helpers);
}

function patchStoredUserPath(content) {
    const serviceStart = content.indexOf('VVt6:function');
    if (serviceStart === -1) {
        throw new Error('Received-files path service not found.');
    }

    const servicePrefix = content.slice(serviceStart, serviceStart + 1200);
    const pathModuleMatch = servicePrefix.match(/([A-Za-z_$][\w$]*)=n\("IpzU"\)/);
    if (!pathModuleMatch) {
        throw new Error('Path module import not found in the received-files path service.');
    }
    const pathModule = pathModuleMatch[1];
    const localizedPath = `Object(${pathModule}.resolveLocalizedUserPath)(t.path)`;

    if (servicePrefix.includes(localizedPath)) return content;

    // Also matches an older broken version of this patch which hard-coded the
    // minified alias `r`. That alias is a local store getter in some bundles.
    const existingLocalizedPattern =
        /Object\([A-Za-z_$][\w$]*\.resolveLocalizedUserPath\)\(t\.path\)/;
    if (servicePrefix.match(existingLocalizedPattern)) {
        return (
            content.slice(0, serviceStart) +
            content.slice(serviceStart).replace(existingLocalizedPattern, localizedPath)
        );
    }

    const storedPathPattern =
        /([A-Za-z_$][\w$]*)=([A-Za-z_$][\w$]*)\.resolve\(([A-Za-z_$][\w$]*),t\.path\)/;
    const match = servicePrefix.match(storedPathPattern);
    if (!match) {
        throw new Error('Stored received-files path anchor not found.');
    }

    return (
        content.slice(0, serviceStart) +
        content.slice(serviceStart).replace(storedPathPattern, `$1=${localizedPath}`)
    );
}

function patchDefaultDocumentsPath(content) {
    if (!content.includes(',"Documents","Zalo Received Files",')) return content;

    const asyncPattern =
        /([A-Za-z_$][\w$]*)\.join\(await ([A-Za-z_$][\w$]*)\(\),"Documents","Zalo Received Files",\1\.sep\)/g;
    const syncPattern =
        /([A-Za-z_$][\w$]*)\.join\(([A-Za-z_$][\w$]*)\(\),"Documents","Zalo Received Files",\1\.sep\)/g;

    const managerMatch = content.match(/const ([A-Za-z_$][\w$]*)=[^,;]*createAppPathManager\(\)/);
    if (!managerMatch) {
        throw new Error('App path manager not found while patching the default Documents path.');
    }
    const manager = managerMatch[1];

    let asyncCount = 0;
    let syncCount = 0;
    content = content.replace(asyncPattern, (match, pathApi) => {
        asyncCount += 1;
        return `${pathApi}.join(await ${manager}.getPath("documents"),"Zalo Received Files",${pathApi}.sep)`;
    });
    content = content.replace(syncPattern, (match, pathApi) => {
        syncCount += 1;
        return `${pathApi}.join(${manager}.getPathSync("documents"),"Zalo Received Files",${pathApi}.sep)`;
    });

    if (asyncCount !== 1 || syncCount !== 2) {
        throw new Error(
            `Expected one async and two sync Documents paths, found ${asyncCount} and ${syncCount}.`,
        );
    }
    return content;
}

function patchRendererUserPaths(content) {
    if (content.includes('"Documents","Zalo Received Files"')) {
        const syncDocumentsPattern =
            /([A-Za-z_$][\w$]*)\.join\(Object\(([A-Za-z_$][\w$]*)\.gethomeDirSync\)\(\),"Documents","Zalo Received Files",\1\.sep\)/g;
        content = content.replace(
            syncDocumentsPattern,
            '$1.join(Object($2.getdocumentsDirSync)(),"Zalo Received Files",$1.sep)',
        );
    }
    if (content.includes('"Downloads"')) {
        const downloadsPattern =
            /let ([A-Za-z_$][\w$]*)=await Object\(([A-Za-z_$][\w$]*)\.gethomeDir\)\(\),([A-Za-z_$][\w$]*)=([A-Za-z_$][\w$]*)\.join\(\1,"Downloads"\)/g;
        content = content.replace(downloadsPattern, 'let $3=await Object($2.getdownloadsDir)()');
    }
    return content;
}

function patchXdgUserDirs(content) {
    const moduleStart = content.indexOf('IpzU:function');
    if (moduleStart === -1) {
        throw new Error('Zalo app path module not found.');
    }

    const prefix = content.slice(0, moduleStart);
    let pathModuleAndRemainder = content.slice(moduleStart);

    pathModuleAndRemainder = addLocalizedPathExports(pathModuleAndRemainder);
    pathModuleAndRemainder = addLocalizedPathHelpers(pathModuleAndRemainder);
    pathModuleAndRemainder = patchStoredUserPath(pathModuleAndRemainder);
    pathModuleAndRemainder = patchDefaultDocumentsPath(pathModuleAndRemainder);
    pathModuleAndRemainder = patchRendererUserPaths(pathModuleAndRemainder);
    return prefix + pathModuleAndRemainder;
}

function isGroupOwnedPcBundle(filePath, pcDistDir = APP_PC_DIST) {
    const relative = path.relative(pcDistDir, filePath).split(path.sep).join('/');
    return (
        /^(?:compact-app-pc|search-worker|sync-v2-sub-worker)\.[^.]+\.js$/.test(relative) ||
        /^lazy\/(?:default-login-main-startup-shared-worker|main-startup)\.[^.]+\.js$/.test(
            relative,
        )
    );
}

function findJavaScriptFiles(
    directory,
    {
        excludeGroupedPcBundles = false,
        excludeGroupedMainDistBundles = false,
        excludeGroupedCompactApp = false,
        excludeFlatpakCompactAppPreload = false,
        pcDistDir = APP_PC_DIST,
        mainDistDir = APP_MAIN_DIST,
    } = {},
) {
    if (!fs.existsSync(directory)) return [];
    return fs.readdirSync(directory, { withFileTypes: true }).flatMap((entry) => {
        const entryPath = path.join(directory, entry.name);
        if (entry.isDirectory())
            return findJavaScriptFiles(entryPath, {
                excludeGroupedPcBundles,
                excludeGroupedMainDistBundles,
                excludeGroupedCompactApp,
                excludeFlatpakCompactAppPreload,
                pcDistDir,
                mainDistDir,
            });
        if (!entry.isFile() || !entry.name.endsWith('.js')) return [];
        if (excludeGroupedPcBundles && isGroupOwnedPcBundle(entryPath, pcDistDir)) return [];
        const mainDistRelative = path.relative(mainDistDir, entryPath).split(path.sep).join('/');
        if (
            excludeGroupedMainDistBundles &&
            ['main.js', 'preload-render.js'].includes(mainDistRelative)
        )
            return [];
        if (excludeGroupedCompactApp && mainDistRelative === 'compact-app.js') return [];
        if (excludeFlatpakCompactAppPreload && mainDistRelative === 'compact-app-preload.js')
            return [];
        return [entryPath];
    });
}

async function main({
    excludeGroupedPcBundles = false,
    excludeGroupedMainDistBundles = false,
    excludeGroupedCompactApp = false,
    excludeFlatpakCompactAppPreload = false,
} = {}) {
    logger.info('Patching XDG user directories...');
    const NEEDLE1 = Buffer.from('getDefaultZaloReceivedFiles');
    const NEEDLE2 = Buffer.from('createAppPathManager');
    const candidates = BUNDLE_DIRS.flatMap((directory) =>
        findJavaScriptFiles(directory, {
            excludeGroupedPcBundles: excludeGroupedPcBundles && directory === APP_PC_DIST,
            excludeGroupedMainDistBundles:
                excludeGroupedMainDistBundles && directory === APP_MAIN_DIST,
            excludeGroupedCompactApp: excludeGroupedCompactApp && directory === APP_MAIN_DIST,
            excludeFlatpakCompactAppPreload:
                excludeFlatpakCompactAppPreload && directory === APP_MAIN_DIST,
        }),
    ).filter((filePath) => !filePath.includes('utility-process-media.js'));
    let checkedCount = 0;
    let updatedCount = 0;

    const CONCURRENCY = 8;
    for (let i = 0; i < candidates.length; i += CONCURRENCY) {
        const batch = candidates.slice(i, i + CONCURRENCY);
        await Promise.all(
            batch.map(async (filePath) => {
                const buf = await fs.promises.readFile(filePath);
                if (!buf.includes(NEEDLE1) || !buf.includes(NEEDLE2)) return;

                checkedCount += 1;
                const content = buf.toString('utf8');
                const patched = patchXdgUserDirs(content);
                if (patched !== content) {
                    await fs.promises.writeFile(filePath, patched, 'utf8');
                    updatedCount += 1;
                    logger.dim(
                        `Patched localized user directories in ${path.relative(APP_DIR, filePath)}`,
                    );
                }
            }),
        );
    }

    if (checkedCount === 0) {
        throw new Error('No Zalo path bundles found.');
    }

    logger.success(
        `XDG user directory patch applied (${checkedCount} checked, ${updatedCount} updated)`,
    );
}

if (require.main === module) {
    main().catch((error) => {
        logger.error('XDG user directory patch failed:', error.message);
        process.exit(1);
    });
}

module.exports = {
    main,
    patchXdgUserDirs,
    findJavaScriptFiles,
    isGroupOwnedPcBundle,
};
