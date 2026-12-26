'use strict';

const fs = require('fs');
const path = require('path');
const logger = require('../utils/logger');
const { parseAst, applyEdits } = require('../utils/ast-transform');
const { APP_MAIN_DIST } = require('../utils/paths');

// Lower Zalo's hardcoded vertical minimums (680px main/child, 620px login) so the
// window can fit and be shrunk vertically on HiDPI/150%-scaled displays
// (e.g. 1920x1080 @ 150% = 720px logical height, ~672px workArea after a panel).
// DEFAULT_MIN_WIDTH (550) and MIN_LOGIN_WIDTH (420) are intentionally kept so
// plugins/window-state still distinguishes the chat layout from login.
const MIN_WINDOW_HEIGHT = 400;
const MIN_LOGIN_HEIGHT = 400;

const HEIGHT_OVERRIDES = new Map([
    ['DEFAULT_MIN_HEIGHT', MIN_WINDOW_HEIGHT],
    ['MIN_LOGIN_HEIGHT', MIN_LOGIN_HEIGHT],
]);

// Zalo's non-win32 branch in initSizeConfig falls back to unclamped t.width /
// t.height when the saved dimensions exceed the current workArea (for example
// after enabling 150% display scaling). Clamp to workArea instead.
const ORIGINAL_INIT_SIZE_FALLBACK =
    'a=e.workArea&&e.workArea.width>=a?a:t.width,s=e.workArea&&e.workArea.height>=s?s:t.height';
const PATCHED_INIT_SIZE_FALLBACK =
    'a=e.workArea?Math.min(e.workArea.width>=a?a:t.width,e.workArea.width):t.width,s=e.workArea?Math.min(e.workArea.height>=s?s:t.height,e.workArea.height):t.height';

function getPairKey(pair) {
    return pair.field('key')?.text().replace(/["']/g, '') ?? '';
}

function findSizeConstantsPairs(root) {
    return root
        .findAll({
            rule: { kind: 'pair', has: { field: 'key', regex: '^SizeConstants$' } },
        })
        .filter((pair) => {
            const value = pair.field('value');
            if (value?.kind() !== 'object') return false;
            const keys = new Set(
                value
                    .children()
                    .filter((node) => node.kind() === 'pair')
                    .map(getPairKey),
            );
            return keys.has('DEFAULT_MIN_HEIGHT') && keys.has('MIN_LOGIN_HEIGHT');
        });
}

function collectSizeConstantsEdits(root) {
    const sizePairs = findSizeConstantsPairs(root);
    if (!sizePairs.length) {
        throw new Error('Window min-height patch: SizeConstants object not found');
    }

    const edits = [];
    for (const sizePair of sizePairs) {
        const object = sizePair.field('value');
        const pairs = object.children().filter((node) => node.kind() === 'pair');
        for (const pair of pairs) {
            const key = getPairKey(pair);
            const target = HEIGHT_OVERRIDES.get(key);
            if (target === undefined) continue;
            const valueNode = pair.field('value');
            if (!valueNode) continue;
            if (valueNode.text() !== String(target)) {
                edits.push(valueNode.replace(String(target)));
            }
        }
    }
    return edits;
}

function isAlreadyPatched(content, root = null) {
    if (!content.includes(`DEFAULT_MIN_HEIGHT:${MIN_WINDOW_HEIGHT}`)) return false;
    if (!content.includes(`MIN_LOGIN_HEIGHT:${MIN_LOGIN_HEIGHT}`)) return false;
    if (content.includes(ORIGINAL_INIT_SIZE_FALLBACK)) return false;
    if (root) {
        const sizePairs = findSizeConstantsPairs(root);
        if (!sizePairs.length) return false;
        return collectSizeConstantsEdits(root).length === 0;
    }
    return true;
}

function collectEdits(content, root = parseAst(content)) {
    return { edits: collectSizeConstantsEdits(root) };
}

function patchInitSizeFallback(content) {
    if (content.includes(PATCHED_INIT_SIZE_FALLBACK)) return content;
    if (!content.includes(ORIGINAL_INIT_SIZE_FALLBACK)) return content;
    return content.replace(ORIGINAL_INIT_SIZE_FALLBACK, PATCHED_INIT_SIZE_FALLBACK);
}

function patchContent(content) {
    const root = parseAst(content);
    const edits = collectSizeConstantsEdits(root);
    const withMinHeights = edits.length ? applyEdits(root, edits) : content;
    const output = patchInitSizeFallback(withMinHeights);
    return {
        content: output,
        status: output === content ? 'already' : 'patched',
    };
}

function patchFile(filePath) {
    if (!fs.existsSync(filePath)) return 'missing';
    const original = fs.readFileSync(filePath, 'utf8');
    const result = patchContent(original);
    if (result.status === 'patched') {
        fs.writeFileSync(filePath, result.content, 'utf8');
        logger.dim(
            `Patched ${path.basename(filePath)}: lowered min window height to ${MIN_WINDOW_HEIGHT}px`,
        );
    }
    return result.status;
}

async function main(mainDist = APP_MAIN_DIST) {
    const mainJsPath = path.join(mainDist, 'main.js');
    if (!fs.existsSync(mainJsPath)) {
        throw new Error(`Window min-height patch: main bundle not found: ${mainJsPath}`);
    }
    patchFile(mainJsPath);
    patchFile(path.join(mainDist, 'compact-app.js'));
}

if (require.main === module) {
    main().catch((error) => {
        logger.error('Window min-height patch failed:', error.message);
        process.exit(1);
    });
}

module.exports = {
    main,
    patchFile,
    patchContent,
    patchInitSizeFallback,
    collectEdits,
    isAlreadyPatched,
    MIN_WINDOW_HEIGHT,
    MIN_LOGIN_HEIGHT,
    ORIGINAL_INIT_SIZE_FALLBACK,
    PATCHED_INIT_SIZE_FALLBACK,
};
