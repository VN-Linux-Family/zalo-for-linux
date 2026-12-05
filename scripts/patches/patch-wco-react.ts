// @ts-nocheck
'use strict';

const fs = require('fs');
const path = require('path');
const logger = require('../utils/logger');
const { parseAst, applyEdits, extractEnclosingBlock } = require('../utils/ast-transform');
const { APP_MAIN_DIST, APP_PC_DIST } = require('../utils/paths');

const IPC_CHANNEL = 'zalo-wco-theme';
const MAIN_MARKER = '__zaloWcoIpcMain';
const ZALO_WCO_WINDOW_PATTERN = /\/pc-dist\/(?:index|login|compact-app)\.html(?:[?#]|$)/;
const WCO_TITLEBAR_SYNC_MARKER = '/*wco-titlebar-layout-sync*/';

function hasThemeHookSignature(content) {
    return (
        content.includes('getThemeSetting') &&
        content.includes('SETTING_UPDATED') &&
        content.includes('THEME.DARK') &&
        content.includes('isDark') &&
        content.includes('useState') &&
        content.includes('useEffect')
    );
}

function findThemeHookModule(content, suppliedRoot) {
    if (!hasThemeHookSignature(content))
        throw new Error(
            'WCO React patch: expected one unique Zalo theme hook implementation, found 0',
        );
    if (!suppliedRoot) {
        const matches = [];
        let index = 0;
        while ((index = content.indexOf('SETTING_UPDATED', index)) !== -1) {
            const block = extractEnclosingBlock(content, index, { levels: 2 });
            index += 'SETTING_UPDATED'.length;
            if (!block || !hasThemeHookSignature(block.snippet)) continue;
            const before = content.slice(Math.max(0, block.start - 256), block.start);
            const header = before.match(
                /((?:"(?:\\.|[^"])*"|'(?:\\.|[^'])*'|[A-Za-z_$][\w$]*|\d+)\s*:\s*function\s*\([^)]*\))\s*$/,
            )?.[1];
            if (!header) continue;
            const key = /^((?:"(?:\\.|[^"])*"|'(?:\\.|[^'])*'|[A-Za-z_$][\w$]*|\d+))\s*:/.exec(
                header,
            )?.[1];
            if (!key) continue;
            let id = key;
            if (key.startsWith('"')) id = JSON.parse(key);
            else if (key.startsWith("'")) id = key.slice(1, -1);
            const moduleSource = header.slice(key.length + 1).trim() + block.snippet;
            const root = parseAst(moduleSource);
            const module = root.findAll({ rule: { kind: 'function_expression' } })[0];
            if (module)
                matches.push({
                    id,
                    block,
                    header: header.slice(key.length + 1).trim(),
                    module,
                    root,
                    signature: module.text(),
                });
        }
        if (!matches.length) return findThemeHookModule(content, parseAst(content));
        if (matches.some((match) => match.signature !== matches[0].signature)) {
            throw new Error(
                `WCO React patch: expected one unique Zalo theme hook implementation, found ${matches.length}`,
            );
        }
        return matches[0];
    }

    const root = suppliedRoot;
    // Search inside each webpack module function, not a fixed byte window after its
    // header. A neighboring module can otherwise satisfy the signature and make us
    // import an unrelated component as a hook (which crashes the titlebar render).
    const matches = root
        .findAll({ rule: { kind: 'function_expression' } })
        .filter((module) => {
            const source = module.text();
            return (
                /getThemeSetting/.test(source) &&
                /SETTING_UPDATED/.test(source) &&
                /isDark/.test(source) &&
                /useState/.test(source) &&
                /useEffect/.test(source) &&
                /THEME\.DARK/.test(source)
            );
        })
        .map((module) => {
            const pair = module.parent();
            const key = pair?.kind() === 'pair' ? pair.field('key')?.text() : null;
            if (!key) return null;
            let id = key;
            if (
                (key.startsWith('"') && key.endsWith('"')) ||
                (key.startsWith("'") && key.endsWith("'"))
            ) {
                try {
                    id = JSON.parse(key);
                } catch (_) {
                    id = key.slice(1, -1);
                }
            }
            return { id, module, signature: module.text() };
        })
        .filter(Boolean);

    if (!matches.length || matches.some((match) => match.signature !== matches[0].signature)) {
        throw new Error(
            `WCO React patch: expected one unique Zalo theme hook implementation, found ${matches.length}`,
        );
    }
    return { id: matches[0].id, module: matches[0].module, block: null, header: null, root };
}

function findThemeHookModuleId(content, root) {
    return findThemeHookModule(content, root).id;
}
const MAIN_LISTENER = `\n;(() => {\n  const { ipcMain: ${MAIN_MARKER}, BrowserWindow: __zaloWcoBrowserWindow } = require('electron');\n  ${MAIN_MARKER}.on('${IPC_CHANNEL}', (_event, symbolColor) => {\n    if (typeof symbolColor !== 'string' || !/^(#[0-9a-f]{3,8}|rgba?\\([^)]*\\)|hsla?\\([^)]*\\))$/i.test(symbolColor)) return;\n    for (const win of __zaloWcoBrowserWindow.getAllWindows()) {\n      try {\n        if (!win || win.isDestroyed() || win.__zaloPhotoViewer === true || typeof win.setTitleBarOverlay !== 'function') continue;\n        win.setTitleBarOverlay({ color: 'rgba(0,0,0,0)', symbolColor });\n      } catch (_) {}\n    }\n  });\n})();\n`;

function patchMainContent(content) {
    if (content.includes(MAIN_LISTENER.trim())) return { content, status: 'already' };
    if (!/require\(["']electron["']\)/.test(content)) {
        throw new Error('WCO React patch: expected the original Electron main bundle');
    }
    const updated = content + MAIN_LISTENER;
    return { content: updated, status: 'patched' };
}

function patchPreloadContent(content) {
    if (content.includes('setWcoTheme:{apiKey:"zalo-wco-theme"'))
        return { content, status: 'already' };
    const findApiObjects = (root) =>
        root
            .findAll({ rule: { kind: 'object' } })
            .filter((object) =>
                object
                    .children()
                    .some(
                        (node) =>
                            node.kind() === 'pair' &&
                            node.field('key')?.text().replace(/["']/g, '') ===
                                'getAppVisibilityStatus',
                    ),
            );
    const patchObject = (object) => {
        const visibility = object
            .children()
            .find(
                (node) =>
                    node.kind() === 'pair' &&
                    node.field('key')?.text().replace(/["']/g, '') === 'getAppVisibilityStatus',
            );
        const typePair = visibility
            .field('value')
            ?.findAll({ rule: { kind: 'pair' } })
            .find((pair) => pair.field('key')?.text().replace(/["']/g, '') === 'type');
        const type = typePair?.field('value')?.text();
        const enumPrefix =
            type && type.replace(/\.(REQUEST|RAW_SEND|NOTIFY|SUBSCRIBE|UNSUBSCRIBE)$/, '');
        if (!enumPrefix) throw new Error('WCO React patch: cannot identify preload IPC type enum');
        return object
            .text()
            .replace(
                /}\s*$/,
                `,setWcoTheme:{apiKey:"${IPC_CHANNEL}",type:${enumPrefix}.RAW_SEND}}`,
            );
    };

    const seenBlocks = new Set();
    let fastMatch = null;
    const matches = [];
    let anchor = -1;
    while ((anchor = content.indexOf('getAppVisibilityStatus', anchor + 1)) !== -1) {
        const block = extractEnclosingBlock(content, anchor, { levels: 1 });
        if (!block) continue;
        const key = `${block.start}:${block.end}`;
        if (seenBlocks.has(key)) continue;
        seenBlocks.add(key);
        const root = parseAst(`(${block.snippet})`);
        const objects = findApiObjects(root);
        if (objects.length) matches.push({ block, root, objects });
        if (objects.length === 1) fastMatch = { block, root, object: objects[0] };
    }
    if (matches.length === 1 && matches[0].objects.length === 1 && fastMatch) {
        const { block, root, object } = fastMatch;
        const updated = applyEdits(root, [object.replace(patchObject(object))]).slice(1, -1);
        return {
            content: content.slice(0, block.start) + updated + content.slice(block.end),
            status: 'patched',
        };
    }

    const root = parseAst(content);
    const objects = findApiObjects(root);
    if (objects.length !== 1)
        throw new Error(`WCO React patch: expected one preload API map, found ${objects.length}`);
    return {
        content: applyEdits(root, [objects[0].replace(patchObject(objects[0]))]),
        status: 'patched',
    };
}

const THEME_HOOK_MARKER = '/*zalo-wco-theme-hook*/';

function findWcoTitlebarRenders(root) {
    return root.findAll({ rule: { kind: 'method_definition' } }).filter((method) => {
        const name = method.field('name')?.text().replace(/["']/g, '');
        if (name !== 'render') return false;
        const source = method.text();
        return (
            source.includes('id:"titleBar"') &&
            source.includes('title-name') &&
            source.includes('this.state.isFocus')
        );
    });
}

function buildWcoTitlebarSync() {
    return `const __zaloWcoTitlebarSync=()=>{
    const e=document.getElementById("titleBar"),t=document.getElementById("main-tab"),r=document.documentElement,w=window.navigator&&window.navigator.windowControlsOverlay;
    const clear=()=>{r.classList.remove("wco-enabled","wco-left-present","wco-right-present","wco-no-right-controls","wco-login-menu-below");r.classList.add("wco-no-right-controls");if(e)e.classList.remove("wco-main-titlebar","wco-left-overflow","wco-left-within-main-tab");if(t)t.classList.remove("wco-left-overflow");["--zalo-wco-left-width","--zalo-wco-right-width","--zalo-wco-height","--zalo-main-tab-width","--zalo-wco-left-excess"].forEach(k=>r.style.removeProperty(k));};
    if(!w||!w.visible){clear();if(typeof window.__zaloWcoSyncTheme==="function")window.__zaloWcoSyncTheme();return;}
    r.classList.add("wco-enabled");
    const p=window.__zaloWcoAreaProbe||(window.__zaloWcoAreaProbe=document.createElement("div"));
    p.style.cssText="position:fixed;visibility:hidden;pointer-events:none;left:env(titlebar-area-x,0px);top:0;width:env(titlebar-area-width,100vw);height:1px";
    if(!p.isConnected)r.appendChild(p);
    const g=p.getBoundingClientRect(),n=Math.max(0,g.left),a=Math.max(0,window.innerWidth-g.right),h=Math.max(0,Number(w.getTitlebarAreaRect().height)||0);
    r.style.setProperty("--zalo-wco-left-width",n+"px");r.style.setProperty("--zalo-wco-right-width",a+"px");r.style.setProperty("--zalo-wco-height",h+"px");
    r.classList.toggle("wco-left-present",n>0);r.classList.toggle("wco-right-present",a>0);r.classList.toggle("wco-no-right-controls",a<=0);r.classList.toggle("wco-login-menu-below",n>0&&a>0);
    if(e&&e.classList.contains("image-show__title")){e.classList.remove("wco-main-titlebar","wco-left-overflow","wco-left-within-main-tab");}
    else if(e){
      const m=t?Math.max(0,t.getBoundingClientRect().width):0,b=m||window.__zaloWcoMainTabWidth||0,o=b>0&&n>b;
      if(m>0)window.__zaloWcoMainTabWidth=m;
      const locked=e.classList.contains("locked");if(locked)e.classList.remove("wco-main-titlebar");else e.classList.add("wco-main-titlebar");
      e.classList.toggle("wco-left-overflow",o);e.classList.toggle("wco-left-within-main-tab",b>0&&n>0&&n<b);if(t)t.classList.toggle("wco-left-overflow",o);
      if(b>0)r.style.setProperty("--zalo-main-tab-width",b+"px");r.style.setProperty("--zalo-wco-left-excess",Math.max(0,n-b)+"px");
      const c=window.__zaloWcoTitlebarResizeObserver;if(c){if(window.__zaloWcoObservedTitlebar!==e){if(window.__zaloWcoObservedTitlebar)c.unobserve(window.__zaloWcoObservedTitlebar);c.observe(e);window.__zaloWcoObservedTitlebar=e;}if(t&&window.__zaloWcoObservedMainTab!==t){if(window.__zaloWcoObservedMainTab)c.unobserve(window.__zaloWcoObservedMainTab);c.observe(t);window.__zaloWcoObservedMainTab=t;}}
    }
    if(typeof window.__zaloWcoSyncTheme==="function")window.__zaloWcoSyncTheme();
  };
  window.__zaloWcoSyncTheme=()=>{const color=window.__zaloWcoThemeDark?"#ffffff":"#000000";if(color!==window.__zaloWcoThemeColor&&window.$zapp&&typeof window.$zapp.setWcoTheme==="function"){window.__zaloWcoThemeColor=color;window.$zapp.setWcoTheme(color);}};
  if(!window.__zaloWcoTitlebarSyncBound){window.__zaloWcoTitlebarSyncBound=!0;window.addEventListener("resize",__zaloWcoTitlebarSync);const w=window.navigator&&window.navigator.windowControlsOverlay;if(w&&w.addEventListener)w.addEventListener("geometrychange",__zaloWcoTitlebarSync);if(typeof ResizeObserver==="function")window.__zaloWcoTitlebarResizeObserver=new ResizeObserver(__zaloWcoTitlebarSync);}
  requestAnimationFrame(__zaloWcoTitlebarSync);${WCO_TITLEBAR_SYNC_MARKER}`;
}

function addWcoTitlebarSync(source) {
    if (source.includes(WCO_TITLEBAR_SYNC_MARKER)) return source;
    const syncBlock = `if(!this.props.isPopupWindow){${buildWcoTitlebarSync()}}`;
    const focusState = /const\s+([A-Za-z_$][\w$]*)=this\.state\.isFocus\?"":"unfocus";/;
    if (!focusState.test(source))
        throw new Error('WCO React patch: cannot locate titlebar focus-state insertion point');
    return source.replace(focusState, `$&${syncBlock}`);
}

function patchWcoTitlebarContent(content) {
    if (content.includes(WCO_TITLEBAR_SYNC_MARKER)) {
        if (content.includes(buildWcoTitlebarSync())) return { content, status: 'already' };
        throw new Error(
            'WCO React patch: existing titlebar sync marker does not match the expected patch',
        );
    }
    return { content: patchWcoTitlebarSnippet(content), status: 'patched' };
}

function patchWcoTitlebarSnippet(content, required = true) {
    const matches = [];
    const seenBlocks = new Set();
    let anchor = -1;
    while ((anchor = content.indexOf('id:"titleBar"', anchor + 1)) !== -1) {
        const block = extractEnclosingBlock(content, anchor, { levels: 3 });
        if (!block) continue;
        const blockKey = `${block.start}:${block.end}`;
        if (seenBlocks.has(blockKey)) continue;
        seenBlocks.add(blockKey);
        const root = parseAst(block.snippet);
        const renders = findWcoTitlebarRenders(root);
        if (renders.length) matches.push({ block, root, renders });
    }
    const count = matches.reduce((total, match) => total + match.renders.length, 0);
    if (count === 0 && !required) return null;
    if (count !== 1)
        throw new Error(
            `WCO React patch: expected one main titlebar render method, found ${count}`,
        );
    const { block, root, renders } = matches[0];
    const output = applyEdits(root, [renders[0].replace(addWcoTitlebarSync(renders[0].text()))]);
    parseAst(output);
    return content.slice(0, block.start) + output + content.slice(block.end);
}

function patchReactContent(content) {
    if (content.includes(THEME_HOOK_MARKER)) {
        if (!content.includes('r.classList.toggle("wco-login-menu-below",l>0&&q>0)')) {
            throw new Error(
                'WCO React patch: existing theme hook marker does not match the expected patch',
            );
        }
        if (content.includes(WCO_TITLEBAR_SYNC_MARKER)) {
            if (!content.includes(buildWcoTitlebarSync())) {
                throw new Error(
                    'WCO React patch: existing titlebar sync marker does not match the expected patch',
                );
            }
            return { content, status: 'already' };
        }
        if (
            !content.includes('id:"titleBar"') ||
            !content.includes('title-name') ||
            !content.includes('this.state.isFocus')
        ) {
            return { content, status: 'already' };
        }
        if (!content.includes('id:"titleBar"') || !patchWcoTitlebarSnippet(content, false)) {
            return { content, status: 'already' };
        }
        throw new Error(
            'WCO React patch: titlebar sync unexpectedly missing from an already patched theme bundle',
        );
    }
    if (!hasThemeHookSignature(content)) {
        throw new Error(
            'WCO React patch: expected one unique Zalo theme hook implementation, found 0',
        );
    }
    const { module, block, header, root } = findThemeHookModule(content);
    const hook = module
        .findAll({ rule: { kind: 'arrow_function' } })
        .find(
            (fn) =>
                /isDark\s*:/.test(fn.text()) &&
                /THEME\.DARK/.test(fn.text()) &&
                /return\s*\{/.test(fn.text()),
        );
    if (!hook) throw new Error('WCO React patch: theme hook function not found');

    const hookSource = hook.text();
    const reactAlias = /Object\((\w+)\.useEffect\)\(/.exec(hookSource)?.[1];
    const themeAlias = /isDark\s*:\s*(\w+)\s*===\s*([\w$.]+\.DARK)/.exec(hookSource);
    const returnStatement = hook
        .findAll({ rule: { kind: 'return_statement' } })
        .find((statement) => /isDark/.test(statement.text()));
    if (!reactAlias || !themeAlias || !returnStatement) {
        throw new Error(
            'WCO React patch: cannot identify React alias or effective theme in Zalo theme hook',
        );
    }

    const themeValue = themeAlias[1];
    const darkExpression = themeAlias[2];
    const effect = `Object(${reactAlias}.useEffect)(()=>{window.__zaloWcoThemeDark=${themeValue}===${darkExpression};const __zaloWcoLoginSync=()=>{const r=document.documentElement,w=window.navigator&&window.navigator.windowControlsOverlay;if(!w||!w.visible){r.classList.remove("wco-enabled","wco-left-present","wco-right-present","wco-no-right-controls","wco-login-menu-below");r.classList.add("wco-no-right-controls");["--zalo-wco-left-width","--zalo-wco-right-width","--zalo-wco-height"].forEach(k=>r.style.removeProperty(k));return;}const p=window.__zaloWcoLoginProbe||(window.__zaloWcoLoginProbe=document.createElement("div"));p.style.cssText="position:fixed;visibility:hidden;pointer-events:none;left:env(titlebar-area-x,0px);top:0;width:env(titlebar-area-width,100vw);height:1px";if(!p.isConnected)r.appendChild(p);const g=p.getBoundingClientRect(),l=Math.max(0,g.left),q=Math.max(0,window.innerWidth-g.right),h=Math.max(0,Number(w.getTitlebarAreaRect().height)||0);r.classList.add("wco-enabled");r.classList.toggle("wco-left-present",l>0);r.classList.toggle("wco-right-present",q>0);r.classList.toggle("wco-no-right-controls",q<=0);r.classList.toggle("wco-login-menu-below",l>0&&q>0);r.style.setProperty("--zalo-wco-left-width",l+"px");r.style.setProperty("--zalo-wco-right-width",q+"px");r.style.setProperty("--zalo-wco-height",h+"px");};window.__zaloWcoLoginSync=__zaloWcoLoginSync;if(!window.__zaloWcoLoginGeometryBound){window.__zaloWcoLoginGeometryBound=!0;window.addEventListener("resize",__zaloWcoLoginSync);const w=window.navigator&&window.navigator.windowControlsOverlay;if(w&&w.addEventListener)w.addEventListener("geometrychange",__zaloWcoLoginSync);}requestAnimationFrame(__zaloWcoLoginSync);if(typeof window.__zaloWcoSyncTheme==="function")window.__zaloWcoSyncTheme();else if(window.$zapp&&typeof window.$zapp.setWcoTheme==="function")window.$zapp.setWcoTheme(window.__zaloWcoThemeDark?"#ffffff":"#000000")},[${themeValue}]);`;
    const returnAt = hookSource.indexOf(returnStatement.text());
    if (returnAt < 0) throw new Error('WCO React patch: cannot locate theme hook return');
    const updatedHook =
        hookSource.slice(0, returnAt) +
        effect +
        returnStatement.text() +
        THEME_HOOK_MARKER +
        hookSource.slice(returnAt + returnStatement.text().length);
    const moduleSource = module.text();
    const hookAt = moduleSource.indexOf(hookSource);
    if (hookAt < 0) throw new Error('WCO React patch: cannot locate theme hook source');
    const updatedModule =
        moduleSource.slice(0, hookAt) +
        updatedHook +
        moduleSource.slice(hookAt + hookSource.length);
    let updated;
    if (block) {
        const updatedBody = updatedModule.slice(header.length);
        updated = content.slice(0, block.start) + updatedBody + content.slice(block.end);
    } else {
        const modulePair = module.parent();
        const pairSource = modulePair.text();
        const moduleAt = pairSource.indexOf(moduleSource);
        if (moduleAt < 0) throw new Error('WCO React patch: cannot locate theme module source');
        const updatedPair =
            pairSource.slice(0, moduleAt) +
            updatedModule +
            pairSource.slice(moduleAt + moduleSource.length);
        updated = applyEdits(root, [modulePair.replace(updatedPair)]);
    }
    const titlebarOutput = updated.includes('id:"titleBar"')
        ? patchWcoTitlebarSnippet(updated, false)
        : null;
    const output = titlebarOutput || updated;
    return { content: output, status: 'patched' };
}

function patchLoginStartupContent(content) {
    if (!hasThemeHookSignature(content)) return patchWcoTitlebarContent(content);
    return patchReactContent(content);
}

function patchFile(filePath, transform) {
    if (!fs.existsSync(filePath)) throw new Error(`WCO React patch: file not found: ${filePath}`);
    const original = fs.readFileSync(filePath, 'utf8');
    const result = transform(original);
    if (result.content !== original) fs.writeFileSync(filePath, result.content, 'utf8');
    return result.status;
}

function findCompactTargets(directory) {
    if (!fs.existsSync(directory)) return [];
    return fs
        .readdirSync(directory, { withFileTypes: true })
        .filter((entry) => entry.isFile() && /^compact-app-pc\..+\.js$/.test(entry.name))
        .map((entry) => path.join(directory, entry.name))
        .sort();
}

function findLazyTargets(directory, entries) {
    if (!fs.existsSync(directory)) return [];
    return (entries || fs.readdirSync(directory, { withFileTypes: true })).flatMap((entry) => {
        const file = path.join(directory, entry.name);
        if (entry.isDirectory()) return findLazyTargets(file);
        return entry.isFile() &&
            entry.name.endsWith('.js') &&
            /^default-login-main-startup-shared-worker\.[^.]+\.js$/.test(entry.name)
            ? [file]
            : [];
    });
}

function findLoginStartupFallbackTargets(directory, entries) {
    return findLazyTargets(directory, entries).filter((file) =>
        path.basename(file).startsWith('login-startup.'),
    );
}

async function main() {
    const mainPath = path.join(APP_MAIN_DIST, 'main.js');
    const preloadPath = path.join(APP_MAIN_DIST, 'preload-render.js');
    const mainStatus = patchFile(mainPath, patchMainContent);
    patchFile(preloadPath, patchPreloadContent);
    const targets = [
        ...findCompactTargets(APP_PC_DIST),
        ...findLazyTargets(path.join(APP_PC_DIST, 'lazy')),
    ];
    if (!targets.length)
        throw new Error('WCO React patch: Zalo login/titlebar lazy bundles not found');
    let patched = 0;
    for (const file of targets) {
        const status = patchFile(file, patchLoginStartupContent);
        if (status === 'patched') patched++;
        logger.dim(`WCO React bridge ${status}: ${path.relative(APP_PC_DIST, file)}`);
    }
    if (!patched && mainStatus !== 'patched' && mainStatus !== 'already') {
        throw new Error('WCO React patch: no expected WCO patch markers found');
    }
    logger.success('WCO React theme bridge verified');
}

if (require.main === module)
    main().catch((error) => {
        console.error(error);
        process.exitCode = 1;
    });
module.exports = {
    main,
    patchMainContent,
    patchPreloadContent,
    patchReactContent,
    patchLoginStartupContent,
    patchWcoTitlebarContent,
    buildWcoTitlebarSync,
    findCompactTargets,
    findLazyTargets,
    findLoginStartupFallbackTargets,
    findThemeHookModuleId,
    hasThemeHookSignature,
    IPC_CHANNEL,
    MAIN_MARKER,
    MAIN_LISTENER,
    ZALO_WCO_WINDOW_PATTERN,
    THEME_HOOK_MARKER,
    WCO_TITLEBAR_SYNC_MARKER,
};
