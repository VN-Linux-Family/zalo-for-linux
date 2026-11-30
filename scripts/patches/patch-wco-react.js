'use strict';

const fs = require('fs');
const path = require('path');
const logger = require('../utils/logger');
const { parseAst, applyEdits, extractEnclosingBlock } = require('../utils/ast-transform');
const { APP_MAIN_DIST, APP_PC_DIST } = require('../utils/paths');

const IPC_CHANNEL = 'zalo-wco-theme';
const MAIN_MARKER = '__zaloWcoIpcMain';
const REACT_MARKER = '__zaloWcoThemeBridge';
function buildReactBridge(themeModuleId) {
  return `
const __zaloWcoUseTheme=n(${JSON.stringify(themeModuleId)}).a;
const ${REACT_MARKER}=()=>{
  const {isDark}=__zaloWcoUseTheme();
  React.useEffect(()=>{
    if(window.$zapp&&typeof window.$zapp.setWcoTheme==="function")window.$zapp.setWcoTheme(isDark?"#ffffff":"#000000");
  },[isDark]);
  return null;
};`;
}

function hasThemeHookSignature(content) {
  return content.includes('getThemeSetting') && content.includes('SETTING_UPDATED') &&
    content.includes('THEME.DARK') && content.includes('isDark') &&
    content.includes('useState') && content.includes('useEffect');
}

function findThemeHookModule(content, suppliedRoot) {
  if (!hasThemeHookSignature(content)) throw new Error('WCO React patch: expected one unique Zalo theme hook implementation, found 0');
  if (!suppliedRoot) {
    const matches = [];
    let index = 0;
    while ((index = content.indexOf('SETTING_UPDATED', index)) !== -1) {
      const block = extractEnclosingBlock(content, index, { levels: 2 });
      index += 'SETTING_UPDATED'.length;
      if (!block || !hasThemeHookSignature(block.snippet)) continue;
      const before = content.slice(Math.max(0, block.start - 256), block.start);
      const header = before.match(/((?:"(?:\\.|[^"])*"|'(?:\\.|[^'])*'|[A-Za-z_$][\w$]*|\d+)\s*:\s*function\s*\([^)]*\))\s*$/)?.[1];
      if (!header) continue;
      const key = /^((?:"(?:\\.|[^"])*"|'(?:\\.|[^'])*'|[A-Za-z_$][\w$]*|\d+))\s*:/.exec(header)?.[1];
      if (!key) continue;
      let id = key;
      if (key.startsWith('"')) id = JSON.parse(key);
      else if (key.startsWith("'")) id = key.slice(1, -1);
      const moduleSource = header.slice(key.length + 1).trim() + block.snippet;
      const root = parseAst(moduleSource);
      const module = root.findAll({ rule: { kind: 'function_expression' } })[0];
      if (module) matches.push({ id, block, header: header.slice(key.length + 1).trim(), module, root, signature: module.text() });
    }
    if (!matches.length) return findThemeHookModule(content, parseAst(content));
    if (matches.some(match => match.signature !== matches[0].signature)) {
      throw new Error(`WCO React patch: expected one unique Zalo theme hook implementation, found ${matches.length}`);
    }
    return matches[0];
  }

  const root = suppliedRoot;
  // Search inside each webpack module function, not a fixed byte window after its
  // header. A neighboring module can otherwise satisfy the signature and make us
  // import an unrelated component as a hook (which crashes the titlebar render).
  const matches = root.findAll({ rule: { kind: 'function_expression' } }).filter(module => {
    const source = module.text();
    return /getThemeSetting/.test(source) && /SETTING_UPDATED/.test(source) &&
      /isDark/.test(source) && /useState/.test(source) && /useEffect/.test(source) &&
      /THEME\.DARK/.test(source);
  }).map(module => {
    const pair = module.parent();
    const key = pair?.kind() === 'pair' ? pair.field('key')?.text() : null;
    if (!key) return null;
    let id = key;
    if ((key.startsWith('"') && key.endsWith('"')) || (key.startsWith("'") && key.endsWith("'"))) {
      try { id = JSON.parse(key); } catch (_) { id = key.slice(1, -1); }
    }
    return { id, module, signature: module.text() };
  }).filter(Boolean);

  if (!matches.length || matches.some(match => match.signature !== matches[0].signature)) {
    throw new Error(`WCO React patch: expected one unique Zalo theme hook implementation, found ${matches.length}`);
  }
  return { id: matches[0].id, module: matches[0].module, block: null, header: null, root };
}

function findThemeHookModuleId(content, root) {
  return findThemeHookModule(content, root).id;
}
const MAIN_LISTENER = `\n;(() => {\n  const { ipcMain: ${MAIN_MARKER}, BrowserWindow: __zaloWcoBrowserWindow } = require('electron');\n  ${MAIN_MARKER}.on('${IPC_CHANNEL}', (_event, symbolColor) => {\n    if (typeof symbolColor !== 'string' || !/^(#[0-9a-f]{3,8}|rgba?\\([^)]*\\)|hsla?\\([^)]*\\))$/i.test(symbolColor)) return;\n    for (const win of __zaloWcoBrowserWindow.getAllWindows()) {\n      try {\n        if (!win || win.isDestroyed() || win.__zaloPhotoViewer === true || typeof win.setTitleBarOverlay !== 'function') continue;\n        win.setTitleBarOverlay({ color: 'rgba(0,0,0,0)', symbolColor });\n      } catch (_) {}\n    }\n  });\n})();\n`;

function patchMainContent(content) {
  if (content.includes(MAIN_MARKER)) return { content, status: 'already' };
  const updated = content + MAIN_LISTENER;
  return { content: updated, status: 'patched' };
}

function patchPreloadContent(content) {
  if (content.includes('setWcoTheme:{apiKey:"zalo-wco-theme"')) return { content, status: 'already' };
  const findApiObjects = root => root.findAll({ rule: { kind: 'object' } }).filter(object =>
    object.children().some(node => node.kind() === 'pair' && node.field('key')?.text().replace(/["']/g, '') === 'getAppVisibilityStatus')
  );
  const patchObject = object => {
    const visibility = object.children().find(node => node.kind() === 'pair' && node.field('key')?.text().replace(/["']/g, '') === 'getAppVisibilityStatus');
    const typePair = visibility.field('value')?.findAll({ rule: { kind: 'pair' } }).find(pair => pair.field('key')?.text().replace(/[\"']/g, '') === 'type');
    const type = typePair?.field('value')?.text();
    const enumPrefix = type && type.replace(/\.(REQUEST|RAW_SEND|NOTIFY|SUBSCRIBE|UNSUBSCRIBE)$/, '');
    if (!enumPrefix) throw new Error('WCO React patch: cannot identify preload IPC type enum');
    return object.text().replace(/}\s*$/, `,setWcoTheme:{apiKey:"${IPC_CHANNEL}",type:${enumPrefix}.RAW_SEND}}`);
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
    return { content: content.slice(0, block.start) + updated + content.slice(block.end), status: 'patched' };
  }

  const root = parseAst(content);
  const objects = findApiObjects(root);
  if (objects.length !== 1) throw new Error(`WCO React patch: expected one preload API map, found ${objects.length}`);
  return { content: applyEdits(root, [objects[0].replace(patchObject(objects[0]))]), status: 'patched' };
}

function stringValues(node) {
  return node.findAll({ rule: { kind: 'string' } }).map(value => {
    try { return JSON.parse(value.text()); } catch (_) { return value.text().slice(1, -1); }
  });
}

function findModuleFunction(method) {
  let node = method.parent();
  while (node) {
    if (node.kind() === 'function_declaration' || node.kind() === 'function_expression' || node.kind() === 'arrow_function') return node;
    node = node.parent();
  }
  return null;
}

const THEME_HOOK_MARKER = '__zaloWcoThemeHookSync';

function patchReactContent(content) {
  if (content.includes(THEME_HOOK_MARKER)) return { content, status: 'already' };
  if (!hasThemeHookSignature(content)) {
    throw new Error('WCO React patch: expected one unique Zalo theme hook implementation, found 0');
  }
  const { module, block, header, root } = findThemeHookModule(content);
  const hook = module.findAll({ rule: { kind: 'arrow_function' } }).find(fn =>
    /isDark\s*:/.test(fn.text()) && /THEME\.DARK/.test(fn.text()) && /return\s*\{/.test(fn.text())
  );
  if (!hook) throw new Error('WCO React patch: theme hook function not found');

  const hookSource = hook.text();
  const reactAlias = /Object\((\w+)\.useEffect\)\(/.exec(hookSource)?.[1];
  const themeAlias = /isDark\s*:\s*(\w+)\s*===\s*([\w$.]+\.DARK)/.exec(hookSource);
  const returnStatement = hook.findAll({ rule: { kind: 'return_statement' } }).find(statement => /isDark/.test(statement.text()));
  if (!reactAlias || !themeAlias || !returnStatement) {
    throw new Error('WCO React patch: cannot identify React alias or effective theme in Zalo theme hook');
  }

  const themeValue = themeAlias[1];
  const darkExpression = themeAlias[2];
  const effect = `Object(${reactAlias}.useEffect)(()=>{if(window.$zapp&&typeof window.$zapp.setWcoTheme==="function")window.$zapp.setWcoTheme(${themeValue}===${darkExpression}?"#ffffff":"#000000")},[${themeValue}]);`;
  const returnAt = hookSource.indexOf(returnStatement.text());
  if (returnAt < 0) throw new Error('WCO React patch: cannot locate theme hook return');
  const updatedHook = hookSource.slice(0, returnAt) + effect + returnStatement.text() + `/*${THEME_HOOK_MARKER}*/` + hookSource.slice(returnAt + returnStatement.text().length);
  const moduleSource = module.text();
  const hookAt = moduleSource.indexOf(hookSource);
  if (hookAt < 0) throw new Error('WCO React patch: cannot locate theme hook source');
  const updatedModule = moduleSource.slice(0, hookAt) + updatedHook + moduleSource.slice(hookAt + hookSource.length);
  parseAst(updatedModule);
  let updated;
  if (block) {
    const updatedBody = updatedModule.slice(header.length);
    updated = content.slice(0, block.start) + updatedBody + content.slice(block.end);
  } else {
    const modulePair = module.parent();
    const pairSource = modulePair.text();
    const moduleAt = pairSource.indexOf(moduleSource);
    if (moduleAt < 0) throw new Error('WCO React patch: cannot locate theme module source');
    const updatedPair = pairSource.slice(0, moduleAt) + updatedModule + pairSource.slice(moduleAt + moduleSource.length);
    updated = applyEdits(root, [modulePair.replace(updatedPair)]);
    parseAst(updated);
  }
  return { content: updated, status: 'patched' };
}

function patchLoginStartupContent(content) {
  if (!hasThemeHookSignature(content)) return { content, status: 'skipped' };
  try {
    return patchReactContent(content);
  } catch (error) {
    if (String(error && error.message).includes('expected one unique Zalo theme hook implementation, found 0')) {
      return { content, status: 'skipped' };
    }
    throw error;
  }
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
  return fs.readdirSync(directory, { withFileTypes: true })
    .filter(entry => entry.isFile() && /^compact-app-pc\..+\.js$/.test(entry.name))
    .map(entry => path.join(directory, entry.name))
    .sort();
}

function findLazyTargets(directory, entries) {
  if (!fs.existsSync(directory)) return [];
  return (entries || fs.readdirSync(directory, { withFileTypes: true })).flatMap(entry => {
    const file = path.join(directory, entry.name);
    if (entry.isDirectory()) return findLazyTargets(file);
    return entry.isFile() && entry.name.endsWith('.js') &&
      (/^login-startup\./.test(entry.name) || /^default-login-main-startup-shared-worker\.[^.]+\.js$/.test(entry.name)) ? [file] : [];
  });
}

function findLoginStartupFallbackTargets(directory, entries) {
  return findLazyTargets(directory, entries)
    .filter(file => /^login-startup\./.test(path.basename(file)));
}

async function main() {
  const mainPath = path.join(APP_MAIN_DIST, 'main.js');
  const preloadPath = path.join(APP_MAIN_DIST, 'preload-render.js');
  const mainStatus = patchFile(mainPath, patchMainContent);
  patchFile(preloadPath, patchPreloadContent);
  const targets = [...findCompactTargets(APP_PC_DIST), ...findLazyTargets(path.join(APP_PC_DIST, 'lazy'))];
  if (!targets.length) throw new Error('WCO React patch: Zalo login/titlebar lazy bundles not found');
  let patched = 0;
  for (const file of targets) {
    const status = patchFile(file, patchLoginStartupContent);
    if (status === 'skipped') {
      logger.dim(`WCO React theme hook skipped (not present): ${path.relative(APP_PC_DIST, file)}`);
      continue;
    }
    if (status === 'patched') patched++;
    logger.dim(`WCO React bridge ${status}: ${path.relative(APP_PC_DIST, file)}`);
  }
  if (!patched && mainStatus !== 'patched' && mainStatus !== 'already') {
    throw new Error('WCO React patch: no expected WCO patch markers found');
  }
  logger.success('WCO React theme bridge verified');
}

if (require.main === module) main().catch(error => { console.error(error); process.exitCode = 1; });
module.exports = { main, patchMainContent, patchPreloadContent, patchReactContent, patchLoginStartupContent, findCompactTargets, findLazyTargets, findLoginStartupFallbackTargets, findThemeHookModuleId, hasThemeHookSignature, IPC_CHANNEL, MAIN_MARKER, MAIN_LISTENER, THEME_HOOK_MARKER };
