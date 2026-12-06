'use strict';

const fs = require('fs');
const path = require('path');
const vm = require('vm');
const { spawnSync } = require('child_process');
const logger = require('../utils/logger');
const { parseAst } = require('../utils/ast-transform');
const { APP_MAIN_DIST } = require('../utils/paths');

const MARKER = 'zalo-language-main-transport';
const TRANSPORT = `
;/* ${MARKER} */
(() => {
  const { contextBridge, ipcRenderer } = require('electron');
  const api = Object.freeze({
    publishLocale(locale) {
      if (locale !== 'vi' && locale !== 'en') return false;
      ipcRenderer.send('zalo-language:publish-locale', locale);
      return true;
    }
  });
  // Zalo has windows with different contextIsolation settings. Match the
  // existing preload bridge convention instead of throwing on non-isolated
  // renderers (an uncaught preload error can break startup/session UI).
  if (process.contextIsolated) {
    contextBridge.exposeInMainWorld('__zaloLanguageTransport', api);
  } else if (typeof window !== 'undefined') {
    window.__zaloLanguageTransport = api;
  }
})();
`;

function patchContent(content) {
    if (typeof content !== 'string') throw new TypeError('Preload content must be a string');
    if (content.includes(MARKER)) {
        try {
            parseAst(content);
            new vm.Script(content);
            return { content, status: 'already' };
        } catch (error) {
            return { content, status: 'parse-error', error };
        }
    }
    try {
        parseAst(content);
        new vm.Script(content);
        const updated = content + '\n' + TRANSPORT + '\n';
        parseAst(updated);
        new vm.Script(updated);
        return { content: updated, status: 'patched' };
    } catch (error) {
        return { content, status: 'parse-error', error };
    }
}

function patchPreloadContent(content, name, { batchFlatpak = false, batchXdg = false } = {}) {
    const language = patchContent(content);
    if (language.status === 'parse-error' || !batchFlatpak) {
        return { ...language, languageStatus: language.status };
    }
    const patchFlatpakFileTransfer = require('./patch-flatpak-file-transfer');
    const flatpak = patchFlatpakFileTransfer.patchBundleContent(language.content, name, {
        batchXdg: batchXdg && name === 'compact-app-preload.js',
    });
    return {
        ...language,
        content: flatpak.content,
        status: flatpak.content === content ? 'already' : 'patched',
        languageStatus: language.status,
        flatpakStatus: flatpak.flatpakStatus,
        xdgStatus: flatpak.xdgStatus,
    };
}

function patchFile(filePath, options = {}) {
    if (!fs.existsSync(filePath)) throw new Error('Zalo renderer preload not found: ' + filePath);
    const original = fs.readFileSync(filePath, 'utf8');
    const result = patchPreloadContent(original, path.basename(filePath), options);
    if (result.status === 'parse-error') throw result.error;
    if (result.content !== original) fs.writeFileSync(filePath, result.content, 'utf8');
    return result.status;
}

async function main(appMainDist = APP_MAIN_DIST, { batchFlatpak = false, batchXdg = false } = {}) {
    logger.info('Patching Zalo language transport...');
    try {
        // Zalo's primary windows use preload-render.js, while Compact App (where
        // the Language Manager lives) uses its own compact-app-preload.js.
        // Both renderers need the same narrow locale-only IPC capability.
        const files = ['preload-render.js', 'compact-app-preload.js'];
        const results = [];
        for (let index = 0; index < files.length; index++) {
            const name = files[index];
            const filePath = path.join(appMainDist, name);
            const runner =
                'const status = require(process.argv[1]).patchFile(process.argv[2], JSON.parse(process.argv[3] || "{}")); process.exitCode = status === "patched" ? 10 : 0;';
            const result = spawnSync(
                process.execPath,
                ['-e', runner, __filename, filePath, JSON.stringify({ batchFlatpak, batchXdg })],
                {
                    stdio: 'inherit',
                    env: process.env,
                },
            );
            if (result.error) throw result.error;
            if (result.status !== 0 && result.status !== 10)
                throw new Error(
                    `Language transport failed for ${name} (exit code ${result.status})`,
                );
            results.push({ filePath, name, status: result.status === 10 ? 'patched' : 'already' });
        }
        for (const result of results) {
            if (result.status === 'already') {
                logger.info(
                    'Zalo language transport already present in ' +
                        result.name +
                        '; no changes needed',
                );
            }
        }
        logger.success('Zalo language transport verified for all Zalo renderers');
        return results;
    } catch (error) {
        logger.error('Zalo language transport patch failed:', error.message);
        throw error;
    }
}

if (require.main === module) {
    main().catch(() => process.exit(1));
}

module.exports = { main, patchContent, patchPreloadContent, patchFile, MARKER, TRANSPORT };
