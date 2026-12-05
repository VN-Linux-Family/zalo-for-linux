/**
 * patch-zcall-callgate.js
 *
 * Enables Zalo calls on Linux without overriding the UI gate methods.
 *
 * Two things block calls:
 *
 * 1. The kernel gate. Zalo treats os.release() as a Darwin kernel version:
 *
 *      let ae=()=>{{
 *        const e=$znode.os.release();
 *        if(e){ if(Number(e.split(".")[0])<17) return ae=()=>!1,!1 }
 *      }
 *      return ae=()=>!0,ae()};
 *
 *    On Linux os.release() is the Linux kernel (e.g. "7.0.0-30-generic"),
 *    so 7 < 17 disables the call button. Patch: skip this check on Linux,
 *    keep it intact on other platforms.
 *
 * 2. Server feature flags. Keep the native gates (canUseIpcCall, isSupport,
 *    isSupportVideoCall) and force the flags they read instead:
 *    settings.chat.enable_call/enable_video_call, enable_ipc_call,
 *    enable_mac_call, and the group-call feature flags.
 *
 * Static call defaults (enableCall:!1, enableVideoCall:!1) are left
 * untouched; the server settings above override them at runtime. Group-call
 * defaults are flipped to 1 because the server may not send those features.
 */

const fs = require('fs-extra');
const path = require('path');
const { spawnSync } = require('child_process');
const logger = require('../utils/logger');
const { parseAst, applyEdits, extractEnclosingBlock } = require('../utils/ast-transform');

const {
    APP_PC_DIST: PC_DIST,
    APP_MAIN_DIST: MAIN_DIST,
    resolveLazyLoginBundles,
} = require('../utils/paths');

// Resolve lazy filenames only when the standalone CLI runs. Group callers
// supply pre-scanned entries and must not trigger a second lazy-directory scan
// merely by importing this module.
function getGlobTargets(pcDistDir = PC_DIST) {
    const lazyLoginBundles = resolveLazyLoginBundles(pcDistDir);
    return [
        path.join(pcDistDir, 'compact-app-pc.*.js'),
        path.join(pcDistDir, 'search-worker.*.js'),
        path.join(pcDistDir, 'sync-v2-sub-worker.*.js'),
        ...(lazyLoginBundles.length > 0
            ? lazyLoginBundles
            : [
                  path.join(
                      pcDistDir,
                      'lazy',
                      'default-login-main-startup-shared-worker-znotification.*.js',
                  ),
              ]),
    ];
}

const ORIGINAL =
    'let ae=()=>{{const e=$znode.os.release();if(e){if(Number(e.split(".")[0])<17)return ae=()=>!1,!1}}return ae=()=>!0,ae()};';
const PATCHED =
    'let ae=()=>{{const e=$znode.os.release();if(e){if("linux"!==$znode.os.platform()&&Number(e.split(".")[0])<17)return ae=()=>!1,!1}}return ae=()=>!0,ae()};';

// Call UI gates read Zalo's own feature flags. Keep those flags on instead of
// overriding each gate method, so the Settings call section and call buttons
// follow the same config Zalo reads.
const CALL_SUPPORT_REPLACEMENTS = [
    // Server settings may clear these after the static defaults are loaded.
    [/(\.settings\.chat\.enable_call;[\w$]+\.enableCall=)[\w$]+\}/g, '$1!0}'],
    [/(\.settings\.chat\.enable_video_call;[\w$]+\.enableVideoCall=)[\w$]+\}/g, '$1!0}'],
    [/(\.default\.enable_ipc_call=)[\w$]+\.setttings\.features\.enable_ipc_call/g, '$1!0'],
    [/(\.default\.enable_mac_call=)[\w$]+\.setttings\.features\.enable_mac_call/g, '$1!0'],
    [
        /(\.default\.enable_group_call_for_user=)[\w$]+\.setttings\.features\.enable_group_call_for_user/g,
        '$1!0',
    ],
    [
        /(\.default\.enable_group_call_entry_for_group=)[\w$]+\.setttings\.features\.enable_group_call_entry_for_group/g,
        '$1!0',
    ],
    // Zalo's server does not always send group-call features; enable the defaults too.
    ['enable_group_call_for_user:0', 'enable_group_call_for_user:1'],
    ['enable_group_call_entry_for_group:0', 'enable_group_call_entry_for_group:1'],
];
const PRELOAD_SQLITE_REPLACEMENTS = [
    [CALL_SETTING('enable_call', 'enableCall'), '$1!0}'],
    [CALL_SETTING('enable_video_call', 'enableVideoCall'), '$1!0}'],
    [
        'enable_group_call_for_user:0,enable_group_call_entry_for_group:0',
        'enable_group_call_for_user:1,enable_group_call_entry_for_group:1',
    ],
];

// `try{let t=1==e.settings.chat.enable_call;rt.enableCall=t}` -> `...=!0}`
function CALL_SETTING(setting, field) {
    return new RegExp(
        `(try\\{let ([\\w$]+)=1==[\\w$]+\\.settings\\.chat\\.${setting};[\\w$]+\\.${field}=)\\2\\}`,
        'g',
    );
}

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

function patchCallBundleContent(content) {
    return patchContent(content, CALL_SUPPORT_REPLACEMENTS);
}

function patchPreloadSqliteContent(content) {
    return patchContent(content, PRELOAD_SQLITE_REPLACEMENTS);
}

function isFullyPatched(content) {
    return (
        content.includes('"linux"!==$znode.os.platform()') ||
        content.includes('"linux" !== $znode.os.platform()')
    );
}

function hasCallgateTargetSignature(content) {
    return (
        content.includes('split(".")[0])<17') ||
        content.includes(ORIGINAL) ||
        /enable_group_call_for_user:\s*0/.test(content) ||
        /\.default\.enable_(?:ipc|mac)_call=\w+\.setttings/.test(content)
    );
}

async function main() {
    const missing = [];
    let patchedCount = 0;
    const workerFile = process.env.ZALO_CALLGATE_PATCH_FILE;
    const targets = workerFile ? [workerFile] : getGlobTargets();

    for (const pattern of targets) {
        // resolve the first matching file (hashes change per Zalo version)
        const dir = path.dirname(pattern);
        const base = path.basename(pattern);
        const [prefix, suffix] = base.split('*');
        const file = workerFile
            ? fs.existsSync(pattern)
                ? base
                : null
            : fs.existsSync(dir)
              ? fs.readdirSync(dir).find((f) => f.startsWith(prefix) && f.endsWith(suffix || '')) ||
                null
              : null;

        if (!file) {
            missing.push(path.basename(pattern));
            continue;
        }
        const filePath = path.join(dir, file);

        if (!workerFile) {
            const result = spawnSync(process.execPath, [__filename], {
                stdio: 'inherit',
                env: { ...process.env, ZALO_CALLGATE_PATCH_FILE: filePath },
            });
            if (result.error) throw result.error;
            if (result.status !== 0) {
                const reason = result.signal
                    ? `signal ${result.signal}`
                    : `exit code ${result.status}`;
                throw new Error(`callgate patch failed for ${file} (${reason})`);
            }
            patchedCount++;
            continue;
        }

        let content = fs.readFileSync(filePath, 'utf8');
        let changed = false;
        let supportPatched = false;
        const hasTarget = hasCallgateTargetSignature(content);

        const support = patchCallBundleContent(content);
        if (support.changed) {
            content = support.content;
            changed = true;
            supportPatched = true;
            logger.dim(`Patched call UI gates in ${file}`);
        }

        if (isFullyPatched(content)) {
            // already patched
        } else if (!hasTarget && !supportPatched) {
            logger.dim('callgate target absent: ' + file);
            patchedCount++;
            continue;
        } else {
            let astPatched = false;
            try {
                const snippetRes = patchCallgateViaSnippetAst(content);
                if (snippetRes.editCount > 0) {
                    content = snippetRes.content;
                    changed = true;
                    astPatched = true;
                    logger.dim(
                        `Patched callgate via Snippet AST in ${file} (${snippetRes.editCount} edits)`,
                    );
                } else {
                    const root = parseAst(content);
                    const edits = [];
                    // 1. Kernel gate: Number(e.split(".")[0]) < 17
                    const kernelMatch = root.find('Number($E.split(".")[0]) < 17');
                    if (kernelMatch) {
                        edits.push(
                            kernelMatch.replace(
                                `("linux"!==$znode.os.platform()&&${kernelMatch.text()})`,
                            ),
                        );
                    }

                    if (edits.length > 0) {
                        content = applyEdits(root, edits);
                        changed = true;
                        astPatched = true;
                        logger.dim(`Patched callgate via AST in ${file} (${edits.length} edits)`);
                    }
                }
            } catch (err) {
                logger.warn(`AST callgate patch skipped on ${file}, falling back:`, err.message);
            }

            if (!astPatched) {
                if (content.includes(ORIGINAL)) {
                    content = content.split(ORIGINAL).join(PATCHED);
                    changed = true;
                } else if (!supportPatched) {
                    missing.push(file + ': kernel gate');
                    continue;
                }
            }
        }
        if (changed) {
            fs.writeFileSync(filePath, content, 'utf8');
            logger.dim('callgate patched: ' + file);
        } else {
            logger.dim('callgate already patched: ' + file);
        }
        patchedCount++;
    }

    if (missing.length || patchedCount === 0) {
        throw new Error('callgate patch not applied: ' + (missing.join('; ') || 'no targets'));
    }
    if (!workerFile) patchPreloadSqlite();
    if (!workerFile) logger.success(`zcall callgate patched (${patchedCount} files)`);
}

function patchPreloadSqlite() {
    const filePath = path.join(MAIN_DIST, 'preload-sqlite.js');
    if (!fs.existsSync(filePath)) return false;
    const source = fs.readFileSync(filePath, 'utf8');
    const result = patchPreloadSqliteContent(source);
    if (!result.changed) return false;
    fs.writeFileSync(filePath, result.content, 'utf8');
    logger.dim('Patched call settings in preload-sqlite.js');
    return true;
}

function patchCallgateViaSnippetAst(content) {
    let updated = content;
    let editCount = 0;

    const kernelAlreadyPatched =
        updated.includes('"linux"!==$znode.os.platform()') ||
        updated.includes('"linux" !== $znode.os.platform()');
    const kernelIdx = kernelAlreadyPatched ? -1 : updated.indexOf('split(".")[0])<17');
    if (kernelIdx !== -1) {
        const block = extractEnclosingBlock(updated, kernelIdx, { levels: 1 });
        if (block) {
            const root = parseAst(block.snippet);
            const kernelMatch = root.find('Number($E.split(".")[0]) < 17');
            if (kernelMatch) {
                const patched = applyEdits(root, [
                    kernelMatch.replace(`("linux"!==$znode.os.platform()&&${kernelMatch.text()})`),
                ]);
                updated = updated.slice(0, block.start) + patched + updated.slice(block.end);
                editCount++;
            }
        }
    }

    return { content: updated, editCount };
}

function collectCallgateEdits(content, root) {
    if (isFullyPatched(content)) {
        return { edits: [], alreadyPatched: true };
    }
    const edits = [];
    // 1. Kernel gate: Number(e.split(".")[0]) < 17
    const kernelAlreadyPatched =
        content.includes('"linux"!==$znode.os.platform()') ||
        content.includes('"linux" !== $znode.os.platform()');
    if (!kernelAlreadyPatched) {
        const kernelMatch = root.find('Number($E.split(".")[0]) < 17');
        if (kernelMatch)
            edits.push(
                kernelMatch.replace(`("linux"!==$znode.os.platform()&&${kernelMatch.text()})`),
            );
    }

    return { edits, alreadyPatched: false };
}

function resolveGlobTarget(pattern, entries) {
    const dir = path.dirname(pattern);
    const base = path.basename(pattern);
    const [prefix, suffix] = base.split('*');
    const file = entries
        ? entries.find((f) => f.startsWith(prefix) && f.endsWith(suffix || '')) || null
        : fs.existsSync(dir)
          ? fs.readdirSync(dir).find((f) => f.startsWith(prefix) && f.endsWith(suffix || '')) ||
            null
          : null;
    return file ? path.join(dir, file) : null;
}

if (require.main === module) {
    main();
}

module.exports = {
    main,
    getGlobTargets,
    collectCallgateEdits,
    patchCallgateViaSnippetAst,
    resolveGlobTarget,
    CALL_SETTING,
    CALL_SUPPORT_REPLACEMENTS,
    PRELOAD_SQLITE_REPLACEMENTS,
    patchContent,
    patchCallBundleContent,
    patchPreloadSqliteContent,
    patchPreloadSqlite,
    ORIGINAL,
    PATCHED,
    isFullyPatched,
    hasCallgateTargetSignature,
};
