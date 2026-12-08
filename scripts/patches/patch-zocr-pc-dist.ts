const fs = require('fs-extra');
const path = require('path');
const logger = require('../utils/logger');

const { APP_DIR, APP_MAIN_DIST, APP_PC_DIST, resolveLazyLoginBundles } = require('../utils/paths');

function escapeRegExp(value: string): string {
    return value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

function patch(source: string): string {
    // Unlock OCR through its remote-config gate. The button visibility and
    // supported/ready state are derived from the runtime, so forcing the flag
    // keeps the UI usable without patching minified JSX props.
    const flag = /(AdvancedRemoteConfigs\([^)]*\),([A-Za-z0-9_$]+)=\(\)=>)[^;}]+(?=\})/;
    const alreadyEnabled = /AdvancedRemoteConfigs\([^)]*\),[A-Za-z0-9_$]+=\(\)=>!0(?=\})/;
    if (!alreadyEnabled.test(source)) {
        if (!flag.test(source)) {
            throw new Error('OCR feature flag pattern changed');
        }
        source = source.replace(flag, '$1!0');
    }
    if (!source.includes('ocr-text-overlay')) return source;

    // A drag starting in OCR can generate its click on the viewer background.
    // Catch that click before React's background handler closes the window.
    const gestureMarker = 'let ocrGestureStarted=!1;';
    if (!source.includes(gestureMarker)) {
        const ocrIndex = source.indexOf('ocr-text-overlay');
        const register =
            /return ([A-Za-z0-9_$]+)\.addEventListener\("mousedown",([A-Za-z0-9_$]+),!0\),/g;
        register.lastIndex = ocrIndex;
        const registerMatch = register.exec(source);
        if (!registerMatch) {
            throw new Error('OCR selection mousedown listener changed');
        }
        const [registerStatement, element, handler] = registerMatch;
        const handlerPrefix = `${handler}=e=>{var `;
        const handlerIndex = source.indexOf(handlerPrefix, ocrIndex);
        if (handlerIndex < 0) {
            throw new Error('OCR selection mousedown handler changed');
        }
        const handlerHead = new RegExp(
            `^${escapeRegExp(handler)}=e=>\\{var [^;]+;const ([A-Za-z0-9_$]+)=([A-Za-z0-9_$]+)\\.current;`,
        ).exec(source.slice(handlerIndex, handlerIndex + 512));
        if (!handlerHead) {
            throw new Error('OCR selection mousedown handler changed');
        }
        const target = handlerHead[1];
        const ref = handlerHead[2];
        const startAssignment = `ocrGestureStarted=0===e.button&&Boolean(${target}&&${target}.contains(e.target));`;
        const clickHandler =
            `${gestureMarker}const ocrGestureClick=e=>{const t=ocrGestureStarted;` +
            `ocrGestureStarted=!1;t&&${ref}.current&&!${ref}.current.contains(e.target)&&` +
            `(e.preventDefault(),e.stopPropagation())};`;
        const replacements: Array<[string, string]> = [
            [
                registerStatement,
                `${clickHandler}return ${element}.addEventListener("click",ocrGestureClick,!0),${registerStatement.slice('return '.length)}`,
            ],
            [handlerHead[0], handlerHead[0] + startAssignment],
            [
                `${element}.removeEventListener("mousedown",${handler},!0),`,
                `${element}.removeEventListener("click",ocrGestureClick,!0),${element}.removeEventListener("mousedown",${handler},!0),`,
            ],
        ];
        for (const [original, replacement] of replacements) {
            if (source.split(original).length !== 2) {
                throw new Error(`OCR selection pattern changed: ${original}`);
            }
            source = source.replace(original, replacement);
        }
    }

    // Releasing a drag outside OCR must not collapse the last valid selection.
    if (source.includes('if(t.dragging&&')) {
        const dragRelease =
            /if\(t\.dragging&&(\w+)&&a\.contains\(\1\.node\)\)\{([^{}]+)\}else t\.selectAnchorOnMouseUp\?/g;
        const releases = [...source.matchAll(dragRelease)];
        if (releases.length === 1) {
            source = source.replace(
                dragRelease,
                'if(t.dragging){if($1&&a.contains($1.node)){$2}}else t.selectAnchorOnMouseUp?',
            );
        } else {
            throw new Error('OCR selection mouseup pattern changed');
        }
    } else if (!source.includes('if(t.dragging){if(')) {
        const preservedRelease =
            /if\(t\.dragging\)\{if\((\w+)&&a\.contains\(\1\.node\)\)\{([^{}]+)\}\}else t\.selectAnchorOnMouseUp\?/g;
        if ([...source.matchAll(preservedRelease)].length !== 1) {
            throw new Error('OCR selection mouseup pattern changed');
        }
    }

    return source;
}

// The main process is the authority: it refuses to start the OCR host while
// zocrRemoteConfig.key("is_enabled") is false. Force that flag at its gates so
// the renderer learns OCR is available without patching button props.
function patchMainContent(source: string): { content: string; changed: boolean } {
    const flag = /[A-Za-z0-9_$]+\.zocrRemoteConfig\.key\("is_enabled"\)\.boolean/g;
    if (!flag.test(source)) return { content: source, changed: false };
    return { content: source.replace(flag, '!0'), changed: true };
}

function main(): void {
    logger.info('Patching OCR UI...');
    for (const name of ['main.js', 'compact-app.js']) {
        const file = path.join(APP_MAIN_DIST, name);
        if (!fs.existsSync(file)) continue;
        const source = fs.readFileSync(file, 'utf8');
        const result = patchMainContent(source);
        if (result.changed) {
            fs.writeFileSync(file, result.content, 'utf8');
            logger.dim(`Patched zocrRemoteConfig.is_enabled in ${name}`);
        }
    }
    const root = APP_PC_DIST;
    const files = [
        ...fs
            .readdirSync(root)
            .filter((name) =>
                /^(compact-app-pc|search-worker|sync-v2-sub-worker)\.[\da-f]+\.js$/.test(name),
            )
            .map((name) => path.join(root, name)),
        ...resolveLazyLoginBundles(root),
    ];
    const staged: Array<[string, string]> = [];
    let found = 0;

    try {
        for (const file of files) {
            try {
                const source = fs.readFileSync(file, 'utf8');
                if (!source.includes('ocr-text-overlay')) {
                    logger.warn(
                        `OCR UI: skipped ${path.relative(APP_DIR, file)}: OCR module not found`,
                    );
                    continue;
                }
                const updated = patch(source);
                found++;
                if (updated !== source) {
                    const temp = path.join(
                        path.dirname(file),
                        `.zalo-ocr-${process.pid}-${path.basename(file)}.tmp`,
                    );
                    fs.writeFileSync(temp, updated, { mode: fs.statSync(file).mode & 0o7777 });
                    staged.push([file, temp]);
                }
            } catch (error) {
                logger.warn(
                    `OCR UI: failed to patch ${path.relative(APP_DIR, file)}: ${error instanceof Error ? error.message : error}`,
                );
                throw error;
            }
        }

        if (!found) throw new Error('No OCR bundles found in pc-dist');

        for (const [file, temp] of staged) {
            try {
                fs.renameSync(temp, file);
                logger.dim(`  Patched ${path.relative(APP_DIR, file)}`);
            } catch (error) {
                logger.warn(
                    `OCR UI: failed to write ${path.relative(APP_DIR, file)}: ${error instanceof Error ? error.message : error}`,
                );
                throw error;
            }
        }
        logger.success(
            `OCR UI: ${staged.length} patched, ${found - staged.length} already patched.`,
        );
    } finally {
        for (const [, temp] of staged) {
            try {
                fs.removeSync(temp);
            } catch (_) {}
        }
    }
}

if (require.main === module) {
    try {
        main();
    } catch (error) {
        logger.error('Failed to patch OCR UI', error instanceof Error ? error.message : error);
        process.exit(1);
    }
}

module.exports = { main, patch, patchMainContent };
