'use strict';

const fs = require('fs');
const path = require('path');
const vm = require('vm');
const { spawnSync } = require('child_process');
const logger = require('../utils/logger');
const { parseAst, extractBlockFrom } = require('../utils/ast-transform');
const { APP_PC_DIST, resolveLazyLoginBundles } = require('../utils/paths');

const MARKER = 'zalo-language-bridge';
const VALID_INDEX_GUARD = 'this.currentLanguageIndex===0||this.currentLanguageIndex===1';
// The semicolon is intentional: minified upstream methods may end in a call
// expression with no semicolon. Never concatenate a new `if` statement to it.
const EVENT_BRIDGE = `/* ${MARKER} */;if(typeof window!=="undefined"&&typeof CustomEvent==="function"&&(${VALID_INDEX_GUARD})){window.__ZALO_LANGUAGE_BRIDGE__={version:1,locale:this["getCurrentLanguageName"](),timestamp:Date.now()};window.dispatchEvent(new CustomEvent("zalo-language:changed",{detail:window.__ZALO_LANGUAGE_BRIDGE__}));}`;

function collect(node, predicate, out = []) {
    if (predicate(node)) out.push(node);
    for (const child of node.children()) collect(child, predicate, out);
    return out;
}

function managerClass(root) {
    const candidates = root.findAll('new class { $$$BODY }').filter((node) => {
        const value = node.text();
        return (
            value.includes('currentLanguageIndex') &&
            value.includes('getCurrentLanguageName') &&
            value.includes('callUpdate') &&
            value.includes('removeUpdate')
        );
    });
    if (candidates.length !== 1) {
        throw new Error(
            `Expected exactly one Zalo Language Manager class, found ${candidates.length}`,
        );
    }
    return candidates[0];
}

function methods(manager, name) {
    return collect(
        manager,
        (node) =>
            node.kind() === 'method_definition' &&
            node
                .children()
                .some((child) => child.kind() === 'property_identifier' && child.text() === name),
    );
}

function validateJavaScript(source, filename = 'zalo-language-bridge.js') {
    // ast-grep is used for structural edits, but its parser is error-tolerant.
    // vm.Script is the final syntax gate used by the actual JavaScript engine.
    new vm.Script(source, { filename });
}

function findLanguageManagerBlock(source) {
    const re = /new\s+class\s*\{/g;
    const blocks = [];
    while (true) {
        const m = re.exec(source);
        if (!m) break;
        const preview = source.slice(m.index, m.index + 16384);
        if (
            preview.includes('currentLanguageIndex') &&
            preview.includes('getCurrentLanguageName') &&
            preview.includes('callUpdate') &&
            preview.includes('removeUpdate')
        ) {
            const braceIdx = source.indexOf('{', m.index);
            const block = extractBlockFrom(source, braceIdx, {
                includePrefixRe: /new\s+class\s*$/,
            });
            if (block) {
                blocks.push(block);
                if (blocks.length > 1) return null; // ambiguous: let full-file AST report exact count
            }
        }
    }
    return blocks.length === 1 ? blocks[0] : null;
}

function patchContent(source) {
    if (typeof source !== 'string') throw new TypeError('Bundle source must be a string');
    let working = source;
    const markerWasPresent = working.includes('/* ' + MARKER + ' */');
    if (markerWasPresent && working.split('/* ' + MARKER + ' */').length - 1 !== 1) {
        throw new Error('Duplicate Zalo language bridge markers; refusing to continue');
    }

    // Fast Snippet AST path: parse only the enclosing `new class { ... }` (~5 KB) instead of 20+ MB
    const block = findLanguageManagerBlock(working);
    let targetSource = block ? block.snippet : working;
    let root = parseAst(targetSource);
    let manager;
    try {
        manager = managerClass(root);
    } catch (err) {
        if (!block) throw err;
        // Fallback to full-file AST if snippet missed an edge case
        targetSource = working;
        root = parseAst(working);
        manager = managerClass(root);
    }

    if (markerWasPresent) {
        const change = methods(manager, 'changeToLang');
        if (change.length !== 1 || !change[0].text().includes(EVENT_BRIDGE)) {
            throw new Error(
                'Existing Zalo language bridge marker does not match the current patch; refusing to patch over it',
            );
        }
        validateJavaScript(working);
        if (
            !working.includes(VALID_INDEX_GUARD) ||
            !working.includes(
                'version:1,locale:this["getCurrentLanguageName"](),timestamp:Date.now()',
            )
        ) {
            throw new Error('Existing Zalo language bridge failed current postconditions');
        }
        return { content: working, status: 'already' };
    }

    const changeMethods = methods(manager, 'changeToLang');
    if (changeMethods.length !== 1) {
        throw new Error('Zalo Language Manager change method is ambiguous; refusing unsafe patch');
    }
    const changeText = changeMethods[0].text();
    const updatedTarget = root.commitEdits([
        changeMethods[0].replace(changeText.slice(0, -1) + EVENT_BRIDGE + '}'),
    ]);
    const updated =
        targetSource === working
            ? updatedTarget
            : working.slice(0, block.start) + updatedTarget + working.slice(block.end);

    validateJavaScript(updated);
    const count = updated.split('/* ' + MARKER + ' */').length - 1;
    if (
        count !== 1 ||
        !updated.includes(VALID_INDEX_GUARD) ||
        !updated.includes('version:1,locale:this["getCurrentLanguageName"](),timestamp:Date.now()')
    ) {
        throw new Error('Language bridge postconditions failed');
    }
    return { content: updated, status: 'patched' };
}

function patchFile(filePath) {
    if (!fs.existsSync(filePath)) throw new Error('Zalo language bundle not found: ' + filePath);
    const result = patchContent(fs.readFileSync(filePath, 'utf8'));
    if (result.status === 'patched') fs.writeFileSync(filePath, result.content, 'utf8');
    return result.status;
}

function patchFileIsolated(filePath) {
    const runner = `try { process.stdout.write(require(${JSON.stringify(__filename)}).patchFile(${JSON.stringify(filePath)})); } catch (error) { console.error(error); process.exitCode = 1; }`;
    const result = spawnSync(process.execPath, ['-e', runner], {
        encoding: 'utf8',
        stdio: ['ignore', 'pipe', 'inherit'],
        env: process.env,
    });
    if (result.error) throw result.error;
    if (result.status !== 0) {
        const reason = result.signal ? `signal ${result.signal}` : `exit code ${result.status}`;
        throw new Error(`Language bridge patch failed for ${path.basename(filePath)} (${reason})`);
    }
    const status = result.stdout.trim();
    if (status !== 'patched' && status !== 'already') {
        throw new Error(
            `Unexpected language bridge patch result for ${path.basename(filePath)}: ${status}`,
        );
    }
    return status;
}

function findTargetBundles(appPcDist) {
    const compactBundles = fs
        .readdirSync(appPcDist)
        .filter((name) => /^compact-app-pc.*\.js$/.test(name));
    const loginBundles = resolveLazyLoginBundles(appPcDist);
    if (compactBundles.length !== 1) {
        throw new Error(`Expected one compact-app-pc bundle, found ${compactBundles.length}`);
    }
    if (loginBundles.length !== 1) {
        throw new Error(
            `Expected one active login/main Language Manager bundle, found ${loginBundles.length}`,
        );
    }
    return [path.join(appPcDist, compactBundles[0]), loginBundles[0]];
}

async function main(appPcDist = APP_PC_DIST) {
    logger.info('Patching Zalo language bridge...');
    try {
        // These are the two documented UI bundle targets. No other workers or
        // application render bundles are modified.
        const targets = findTargetBundles(appPcDist);
        const results = [];
        for (const filePath of targets) {
            results.push({ filePath, status: patchFileIsolated(filePath) });
        }
        for (const result of results) {
            const name = path.relative(appPcDist, result.filePath);
            if (result.status === 'patched') logger.dim(`Patched Zalo locale event in ${name}`);
            else logger.info(`Zalo locale event already present in ${name}; no changes needed`);
        }
        logger.success(
            'Zalo locale bridge syntax and AST checks passed for both documented bundles',
        );
        return {
            filePath: results[0].filePath,
            status: results.every((result) => result.status === 'already') ? 'already' : 'patched',
            results,
        };
    } catch (error) {
        logger.error('Zalo language bridge patch failed:', error.message);
        throw error;
    }
}

if (require.main === module) {
    main().catch(() => process.exit(1));
}

module.exports = {
    main,
    patchContent,
    patchFile,
    findTargetBundles,
    validateJavaScript,
    MARKER,
    VALID_INDEX_GUARD,
    EVENT_BRIDGE,
};
