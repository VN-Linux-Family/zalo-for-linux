// @ts-nocheck
'use strict';

const fs = require('fs');
const path = require('path');
const logger = require('../utils/logger');
const { parseAst, applyEdits, extractEnclosingBlock } = require('../utils/ast-transform');
const { APP_PC_DIST } = require('../utils/paths');

const MARKER = '/*zalo-app-lock-titlebar*/';
const HOVER_MARKER = '/* app-lock-titlebar-hover */';
const LOCK_TITLE_MARKER = '/* app-lock-title-layout */';
const HOVER_RULE = `${HOVER_MARKER}.btn.titlebar__menu__btn.fa-Lock_24_Line:hover{background:var(--button-secondary-neutral-hover);color:var(--text-primary)}.btn.titlebar__menu__btn.fa-Lock_24_Line:active{background:var(--button-secondary-neutral-hover);transition:none}`;
const LOCK_TITLE_RULE = `${LOCK_TITLE_MARKER}:root.wco-enabled #titleBar.locked:not(.image-show__title){left:0!important;right:var(--zalo-wco-right-width)!important;width:auto!important;padding-left:var(--zalo-wco-left-width)!important}:root.wco-enabled #titleBar.locked:not(.image-show__title) .title-name{padding-left:0!important;padding-right:var(--zalo-wco-right-width)!important;box-sizing:border-box}:root.wco-enabled #titleBar.locked.wco-left-within-main-tab:not(.image-show__title){padding-left:calc(var(--zalo-main-tab-width) + 16px)!important}:root.wco-enabled #titleBar.wco-left-overflow:not(.image-show__title) .title-name{position:absolute!important;left:50vw!important;right:auto!important;top:0!important;bottom:0!important;width:max-content!important;max-width:min(calc(100vw - var(--zalo-wco-left-width) - var(--zalo-wco-left-width) - 32px),calc(100vw - var(--zalo-wco-right-width) - var(--zalo-wco-right-width) - 32px))!important;padding-left:0!important;padding-right:0!important;box-sizing:border-box!important;transform:translateX(-50%)!important;text-align:center!important;white-space:nowrap!important;overflow:hidden!important;text-overflow:ellipsis!important;display:flex!important;align-items:center!important;justify-content:center!important}:root.wco-enabled.wco-no-right-controls #titleBar.wco-left-overflow:not(.locked):not(.image-show__title) .fa-Lock_24_Line{left:var(--zalo-wco-left-width)!important;right:auto!important}:root.wco-enabled.wco-no-right-controls #titleBar.wco-left-overflow:not(.locked):not(.image-show__title) .title-name{max-width:min(calc(100vw - var(--zalo-wco-left-width) - var(--zalo-wco-left-width) - 124px),calc(100vw - var(--zalo-wco-right-width) - var(--zalo-wco-right-width) - 32px))!important}:root.wco-enabled.wco-right-present #titleBar.wco-left-overflow:not(.locked):not(.image-show__title) .title-name{max-width:min(calc(100vw - var(--zalo-wco-left-width) - var(--zalo-wco-left-width) - 32px),calc(100vw - var(--zalo-wco-right-width) - var(--zalo-wco-right-width) - 124px))!important}`;
const INSERTION = ',null,this.state.pendingUpdate?';
function buildLockButton(react, focusClass) {
    return `this.props.isPopupWindow||!this.props.status||this.props.status.isAppLock?null:${MARKER}${react}.createElement("i",{className:"btn titlebar__menu__btn fa fa-Lock_24_Line "+${focusClass},style:{position:"fixed",left:"calc(100vw - var(--zalo-wco-right-width,0px) - 46px)",top:"0",width:"46px",minWidth:"46px",flex:"0 0 46px",height:"32px",maxHeight:"32px",display:"flex",alignItems:"center",justifyContent:"center",zIndex:3},onClick:this._showAppLock.bind(this)})`;
}

function enclosingClass(node) {
    for (let parent = node.parent(); parent; parent = parent.parent()) {
        if (['class', 'class_declaration', 'class_expression'].includes(parent.kind()))
            return parent;
    }
    return null;
}

function findRenders(root) {
    return root.findAll({ rule: { kind: 'method_definition' } }).filter((method) => {
        const name = method.field('name')?.text().replace(/["']/g, '');
        if (name !== 'render' || !method.text().includes('titleBar')) return false;
        const owner = enclosingClass(method);
        return !!owner && owner.text().includes('_showAppLock');
    });
}

function patchContent(content) {
    if (content.includes(MARKER)) {
        if (
            content.includes('className:"btn titlebar__menu__btn fa fa-Lock_24_Line "+') &&
            content.includes('this.state.isFocus') &&
            content.includes('--zalo-wco-right-width,0px') &&
            content.includes('maxHeight:"32px"') &&
            content.includes('_showAppLock.bind(this)')
        ) {
            return { content, status: 'already' };
        }
        throw new Error(
            'patch-app-lock-titlebar: existing App Lock marker does not match the expected patch',
        );
    }
    const lockMethod = content.indexOf('_showAppLock(');
    const block = lockMethod < 0 ? null : extractEnclosingBlock(content, lockMethod, { levels: 1 });
    let root = null;
    let renders = [];
    if (block) {
        try {
            root = parseAst(`class ${block.snippet}`);
            renders = findRenders(root);
        } catch (_) {}
    }
    const useSnippet = renders.length === 1;
    if (!useSnippet) {
        root = parseAst(content);
        renders = findRenders(root);
    }
    if (renders.length !== 1)
        throw new Error(
            `patch-app-lock-titlebar: expected one app-lock titlebar render method, found ${renders.length}`,
        );

    const render = renders[0];
    const source = render.text();
    const matches = source.split(INSERTION).length - 1;
    if (matches !== 1)
        throw new Error(
            `patch-app-lock-titlebar: expected one titlebar lock insertion point, found ${matches}`,
        );
    const createElement = render
        .findAll({ rule: { kind: 'call_expression' } })
        .find((call) => call.field('function')?.text().endsWith('.createElement'));
    const react = createElement
        ?.field('function')
        ?.text()
        .replace(/\.createElement$/, '');
    if (!react)
        throw new Error('patch-app-lock-titlebar: cannot identify React createElement alias');
    const focusClass = source.match(
        /\b(?:const|let|var)\s+([\w$]+)\s*=\s*this\.state\.isFocus\s*\?\s*(["'])\2\s*:\s*(["'])unfocus\3/,
    )?.[1];
    if (!focusClass)
        throw new Error('patch-app-lock-titlebar: cannot identify titlebar focus-state class');
    const updated = source.replace(
        INSERTION,
        `,${buildLockButton(react, focusClass)},this.state.pendingUpdate?`,
    );
    const transformed = applyEdits(root, [render.replace(updated)]);
    const output = useSnippet
        ? content.slice(0, block.start) +
          transformed.slice('class '.length) +
          content.slice(block.end)
        : transformed;
    if (useSnippet) parseAst(`class ${transformed.slice('class '.length)}`);
    else parseAst(output);
    if (!output.includes(MARKER) || !output.includes('_showAppLock.bind(this)')) {
        throw new Error('patch-app-lock-titlebar: injected lock button did not verify');
    }
    return { content: output, status: 'patched' };
}

function patchStylesheet(content) {
    const missing = [
        !content.includes(HOVER_MARKER) && HOVER_RULE,
        !content.includes(LOCK_TITLE_MARKER) && LOCK_TITLE_RULE,
    ].filter(Boolean);
    const updated = missing.length ? `${content}\n${missing.join('\n')}\n` : content;
    return { content: updated, status: updated === content ? 'already' : 'patched' };
}

function resolvePrimaryLoginSharedWorkerTarget(directory, entries) {
    const lazyDirectory = path.join(directory, 'lazy');
    if (!fs.existsSync(lazyDirectory)) return null;
    const names = (entries || fs.readdirSync(lazyDirectory, { withFileTypes: true }))
        .filter((entry) => typeof entry === 'string' || entry.isFile())
        .map((entry) => (typeof entry === 'string' ? entry : entry.name));
    const targets = names
        .filter((name) => /^default-login-main-startup-shared-worker\.[^.]+\.js$/.test(name))
        .map((name) => path.join(lazyDirectory, name));
    if (targets.length !== 1) {
        throw new Error(`Expected one primary login shared-worker bundle, found ${targets.length}`);
    }
    return targets[0];
}

function findTargets(directory, entries, lazyEntries) {
    if (!fs.existsSync(directory))
        throw new Error(`patch-app-lock-titlebar: pc-dist directory not found: ${directory}`);
    const compactTargets = (entries || fs.readdirSync(directory, { withFileTypes: true }))
        .filter((entry) => entry.isFile() && /^compact-app-pc\..+\.js$/.test(entry.name))
        .map((entry) => path.join(directory, entry.name));
    const mainTitlebarTarget = resolvePrimaryLoginSharedWorkerTarget(directory, lazyEntries);
    const mainTitlebarTargets = mainTitlebarTarget ? [mainTitlebarTarget] : [];
    return [...compactTargets, ...mainTitlebarTargets].sort();
}

async function main() {
    if (!fs.existsSync(APP_PC_DIST))
        throw new Error(`patch-app-lock-titlebar: pc-dist directory not found: ${APP_PC_DIST}`);
    const entries = fs.readdirSync(APP_PC_DIST, { withFileTypes: true });
    const targets = findTargets(APP_PC_DIST, entries);
    const compactTarget = targets.some((file) => path.basename(file).startsWith('compact-app-pc.'));
    const mainTitlebarTarget = targets.some((file) =>
        path.basename(file).startsWith('default-login-main-startup-shared-worker.'),
    );
    if (!compactTarget || !mainTitlebarTarget || targets.length !== 2) {
        throw new Error(
            `patch-app-lock-titlebar: expected one compact-app-pc and one main Titlebar shared-worker bundle, found ${targets.length}`,
        );
    }
    for (const file of targets) {
        const result = patchContent(fs.readFileSync(file, 'utf8'));
        if (result.status !== 'already') fs.writeFileSync(file, result.content, 'utf8');
        logger.dim(`App lock titlebar ${result.status}: ${path.relative(APP_PC_DIST, file)}`);
    }
    const cssFiles = entries.filter(
        (entry) =>
            entry.isFile() &&
            /^(?:compact-app-pc|default-login-startup.*|login-startup)\..+\.css$/.test(entry.name),
    );
    for (const entry of cssFiles) {
        const cssName = entry.name;
        const cssFile = path.join(APP_PC_DIST, cssName);
        const css = patchStylesheet(fs.readFileSync(cssFile, 'utf8'));
        if (css.status !== 'already') fs.writeFileSync(cssFile, css.content, 'utf8');
        logger.dim(`App lock titlebar styles ${css.status}: ${cssName}`);
    }
    if (
        !cssFiles.some((entry) => entry.name.startsWith('default-login-startup')) ||
        !cssFiles.some((entry) => entry.name.startsWith('compact-app-pc.'))
    ) {
        throw new Error(
            'patch-app-lock-titlebar: required compact-app-pc and default-login-startup stylesheets not found',
        );
    }
}

if (require.main === module)
    main().catch((error) => {
        console.error(error);
        process.exitCode = 1;
    });
module.exports = {
    main,
    patchContent,
    patchStylesheet,
    findTargets,
    resolvePrimaryLoginSharedWorkerTarget,
    MARKER,
    HOVER_MARKER,
    LOCK_TITLE_MARKER,
    LOCK_TITLE_RULE,
    buildLockButton,
};
