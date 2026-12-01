const fs = require('fs');
const path = require('path');

let logger;
try {
 logger = require('../utils/logger');
} catch (_) {
 logger = {
  info: (...args) => console.log('[INFO]', ...args),
  warn: (...args) => console.warn('[WARN]', ...args),
  error: (...args) => console.error('[ERROR]', ...args),
  success: (...args) => console.log('[SUCCESS]', ...args),
  dim: (...args) => console.log(' ', ...args)
 };
}

const { APP_DIR, APP_PC_DIST, APP_MAIN_DIST, resolveLazyLoginBundles } = require('../utils/paths');

// Shared bundle transforms are exported so the orchestrator can apply them in
// the owning group's existing read/transform/write pass. Keep these arrays in
// this patch module: patch-groups only schedules the patch-specific functions.
const NETWORK_STATE_FIX = [
 ['networkConnected(){this.getStateNetwork()!==u.CONNECTED&&', 'networkConnected(){this.stateCur!==u.CONNECTED&&'],
 ['const n=()=>{this.getStateNetwork()===u.CHECKING?', 'const n=()=>{this.stateCur===u.CHECKING?'],
 ['t<=0?(this.getStateNetwork()===u.CONNECTED?', 't<=0?(this.stateCur===u.CONNECTED?'],
];
const DEFAULT_LOGIN_REPLACEMENTS = [
 [/case"transfer_msg":[\w.]+\.ModuleContainer\.resolve\([\w.]+\.SyncController\)\.isFeatureEnabled\(\)\?[\w.]+\._processSync2Ctrl\(\w+\[\w+\]\):([\w.]+\.SyncMessageController\.handleTransferAfterLoginCtrlEvents\(\w+\[\w+\]\);break;)/g, 'case"transfer_msg":$1'],
 ...NETWORK_STATE_FIX,
 ['this.stateCur=u.NOT_SET', 'this.stateCur=u.CONNECTED'],
 [/canUseIpcCall\(\)\{return \w+\.default\.enable_ipc_call&&\w+\}/g, 'canUseIpcCall(){return !0}'],
 [/isSupport\(\)\{return!!\w+\.default\.enable_mac_call&&\(\w+\.default\.enableCall&&\w+\)\}/g, 'isSupport(){return !0}'],
 [/isSupportVideoCall\(\)\{return this\.isSupport\(\)&&\w+\.default\.enableVideoCall\}/g, 'isSupportVideoCall(){return !0}'],
];
const PC_BUNDLE_REPLACEMENTS = [
 [/case"transfer_msg":[\w.]+\.ModuleContainer\.resolve\([\w.]+\.SyncController\)\.isFeatureEnabled\(\)\?[\w.]+\._processSync2Ctrl\(\w+\[\w+\]\):([\w.]+\.SyncMessageController\.handleTransferAfterLoginCtrlEvents\(\w+\[\w+\]\);break;)/g, 'case"transfer_msg":$1'],
 ...NETWORK_STATE_FIX,
 ['this.stateCur=u.NOT_SET', 'this.stateCur=u.CONNECTED'],
 [/canUseIpcCall\(\)\{return \w+\.default\.enable_ipc_call&&\w+\}/g, 'canUseIpcCall(){return !0}'],
 [/isSupport\(\)\{return!!\w+\.default\.enable_mac_call&&\(\w+\.default\.enableCall&&\w+\)\}/g, 'isSupport(){return !0}'],
 [/isSupportVideoCall\(\)\{return this\.isSupport\(\)&&\w+\.default\.enableVideoCall\}/g, 'isSupportVideoCall(){return !0}'],
];
const PRELOAD_SQLITE_REPLACEMENTS = [
 ['cross_setting:{offFeature:!1,isMobileSupport:!1,', 'cross_setting:{enable:!0,offFeature:!1,isMobileSupport:!0,'],
 [CALL_SETTING('enable_call', 'enableCall'), '$1!0}'],
 [CALL_SETTING('enable_video_call', 'enableVideoCall'), '$1!0}'],
 ['enable_group_call_for_user:0,enable_group_call_entry_for_group:0', 'enable_group_call_for_user:1,enable_group_call_entry_for_group:1'],
];
const STARTUP_REPLACEMENTS = [
 [/[\w.]+\.getStateNetwork\(\)===[\w.]+\.DISCONNECT\|\|[\w.]+\.getSocketState\(\)!==[\w.]+\.OPEN/g, '!1'],
 [/checkFeatureEnabled\(\)\{return this\.configService\.isFeatureEnabled\(\)\?\{ok:!0\}:.*?reason:"feature_disabled"\}\)\}/g, 'checkFeatureEnabled(){return{ok:!0}}'],
 [/checkNetwork\(\)\{const \w+=.*?reason:"network_disconnected".*?\}\}/g, 'checkNetwork(){return{ok:!0}}'],
 [/isEnable\(\)\{const \w+=this\.config\.get\("cross_setting\.offFeature"\),\w+=this\.config\.get\("cross_setting\.enable"\);return!\w+&&\w+\}/g, 'isEnable(){return !0}'],
 [/isEnableResume\(\)\{return!!this\.isEnable\(\)&&this\.config\.get\("cross_setting\.enableResume"\)\}/g, 'isEnableResume(){return !0}'],
 [/isEnableBySrc\(\w+\)\{if\(this\.metricts\.onCheckSyncSuggestion\(\w+\),!this\.isEnable\(\)\)return!1;switch\(\w+\)\{.*?\}return!0\}/g, 'isEnableBySrc(e){return!0}'],
 [/isFeatureEnabled\(\)\{return this\.syncConfigService\.isFeatureEnabled\(\)\}/g, 'isFeatureEnabled(){return !1}'],
 [/isFeatureEnabledBySyncSource\((\w+)\)\{return this\.syncConfigService\.isFeatureEnabledBySyncSource\(\1\)\}/g, 'isFeatureEnabledBySyncSource($1){return !1}'],
];
function patchContent(content, replacements) {
 let updated = content;
 for (const [from, to] of replacements) {
  if (typeof from === 'string') updated = updated.includes(from) ? updated.replaceAll(from, to) : updated;
  else { from.lastIndex = 0; if (from.test(updated)) { from.lastIndex = 0; updated = updated.replace(from, to); } }
 }
 return { content: updated, changed: updated !== content };
}
function patchPcBundleContent(content) { return patchContent(content, PC_BUNDLE_REPLACEMENTS); }
function patchDefaultLoginContent(content) { return patchContent(content, DEFAULT_LOGIN_REPLACEMENTS); }
function patchMainContent(content) { return patchContent(content, [[BACKUP_FLAGS, '$1!0$2!0']]); }
function patchStartupContent(content) { return patchContent(content, STARTUP_REPLACEMENTS); }
function verifyPcBundleContent(content, label = 'PC bundle') {
 for (const marker of ['isSupport(){return !0}', 'isSupportVideoCall(){return !0}', 'canUseIpcCall(){return !0}']) {
  if (!content.includes(marker)) throw new Error(`network-and-sync fix not applied, Zalo changed: ${label}: ${marker}`);
 }
}
function verifyMainContent(content, label = 'main.js') {
 if (!content || !/const [\w$]+=!0,[\w$]+="--backupdata"/.test(content)) {
  throw new Error(`network-and-sync fix not applied, Zalo changed: ${label}: backup flags`);
 }
}

/**
 * Patch Zalo network state detection (gwig) and sync controller routing:
 * 1. Expose the real network state to callers, including offline startup, while
 *    the manager's own state machine keeps reading stateCur.
 *    Its connectivity probe (_pingToDomain) is left as the original
 *    real XHR check — NOT stubbed to always-resolve (upstream #87, never detects
 *    offline) and NOT tied to navigator.onLine (stays false after resume from
 *    suspend, leaving it stuck offline). The real probe fails when wifi is off
 *    and succeeds once the link is back after resume, so the manager goes
 *    DISCONNECT -> CHECKING -> CONNECTED again in both cases and re-signals the
 *    socket and UI, instead of staying stuck showing "no internet".
 * 2. Remove premature NO_NETWORK (1106) throw in main-startup.
 * 3. Route Sync Messages to SyncMessageController (V1) which sends push confirmation
 *    to mobile devices and saves message data via db-cross-v4 / sqlite3.
 * 4. Enable SQLite backup data adapter flag in main process.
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
   .filter(f => pattern.test(f))
   .map(f => path.join(dir, f));
 }

 // gwig network manager, shared by the renderer and worker bundles.
 // 1. main-startup bundle in lazy/
 const pcEntries = skipGroupedTargets ? [] : fs.readdirSync(pcDistDir);
 const lazyEntries = skipGroupedTargets && skipGroupedStartup
  ? []
  : (fs.existsSync(lazyDir) ? fs.readdirSync(lazyDir) : []);
 const compactFiles = skipGroupedTargets ? [] : findFiles(pcDistDir, /^compact-app-pc\..*\.js$/, pcEntries);
 const startupFiles = skipGroupedStartup ? [] : findFiles(lazyDir, /^main-startup\..*\.js$/, lazyEntries);
 for (const f of startupFiles) {
  patchFile(f, STARTUP_REPLACEMENTS);
 }

 // 2. default-login bundle in lazy/
 const defaultLoginFiles = skipGroupedTargets ? [] : resolveLazyLoginBundles(pcDistDir, lazyEntries);
 if (!skipGroupedTargets) for (const f of defaultLoginFiles) patchFile(f, DEFAULT_LOGIN_REPLACEMENTS);

 // 3. Other worker & renderer bundles
 const otherBundles = skipGroupedTargets ? [] : [
  ...compactFiles,
  ...findFiles(pcDistDir, /^search-worker\..*\.js$/, pcEntries),
  ...findFiles(pcDistDir, /^sync-v2-sub-worker\..*\.js$/, pcEntries)
 ];
 if (!skipGroupedTargets) for (const f of otherBundles) patchFile(f, PC_BUNDLE_REPLACEMENTS);

 // 4. preload-sqlite.js
 // The minifier renames these locals between releases (at/ht in 26.11.10,
 // rt/ft in 26.11.20), so match the shape, not the names.
 const preloadSqlite = path.join(mainDistDir, 'preload-sqlite.js');
 if (fs.existsSync(preloadSqlite)) {
  patchFile(preloadSqlite, PRELOAD_SQLITE_REPLACEMENTS);
 }

 // 5. Enable SQLite backup data adapter flag in main process
 for (const name of (skipGroupedTargets ? ['utility-process-sqlite.js'] : ['main.js', 'utility-process-sqlite.js'])) {
  const file = path.join(mainDistDir, name);
  if (fs.existsSync(file)) patchFile(file, [[BACKUP_FLAGS, '$1!0$2!0']]);
 }

 verify(pcDistDir, mainDistDir, defaultLoginFiles, { compactFiles, contents: verifiedContents, skipGroupedTargets });
 logger.success('Network and sync patches applied');
}

// `try{let t=1==e.settings.chat.enable_call;rt.enableCall=t}` -> `...=!0}`
function CALL_SETTING(setting, field) {
 return new RegExp(`(try\\{let ([\\w$]+)=1==[\\w$]+\\.settings\\.chat\\.${setting};[\\w$]+\\.${field}=)\\2\\}`, 'g');
}

const BACKUP_FLAGS = /(const [\w$]+=)!1(,[\w$]+="--backupdata",[\w$]+="ABORT_BACKING_UP_FOR_ALL_SESSION",[\w$]+="CREATE_BACKING_UP_FOR_NO_SESSION";const [\w$]+=)!1/;

// Calls stay disabled, or messages stop syncing, when any of these is
// missing. A changed bundle must fail the build instead of shipping quietly.
function verify(pcDistDir, mainDistDir, defaultLoginFiles, { compactFiles, contents = new Map(), skipGroupedTargets = false } = {}) {
 const read = (file) => {
  if (contents.has(file)) return contents.get(file);
  return fs.existsSync(file) ? fs.readFileSync(file, 'utf8') : null;
 };
 const missing = [];
 const need = (label, content, ...markers) => {
  if (content === null) return missing.push(`${label}: file not found`);
  for (const marker of markers) {
   const ok = marker instanceof RegExp ? marker.test(content) : content.includes(marker);
   if (!ok) missing.push(`${label}: ${marker}`);
  }
 };

 if (!skipGroupedTargets) {
  const compact = compactFiles || fs.readdirSync(pcDistDir).filter(f => /^compact-app-pc\..*\.js$/.test(f)).map(f => path.join(pcDistDir, f));
  const bundles = [...compact, ...defaultLoginFiles];
  if (!bundles.length) missing.push('compact-app-pc / default-login bundles not found');
  for (const file of bundles) {
   need(path.basename(file), read(file),
    'isSupport(){return !0}', 'isSupportVideoCall(){return !0}', 'canUseIpcCall(){return !0}');
  }
 }

 const sqlite = read(path.join(mainDistDir, 'preload-sqlite.js'));
 need('preload-sqlite.js', sqlite,
  /\.settings\.chat\.enable_call;[\w$]+\.enableCall=!0\}/,
  /\.settings\.chat\.enable_video_call;[\w$]+\.enableVideoCall=!0\}/,
  'cross_setting:{enable:!0,');

 for (const name of (skipGroupedTargets ? ['utility-process-sqlite.js'] : ['main.js', 'utility-process-sqlite.js'])) {
  need(name, read(path.join(mainDistDir, name)), /const [\w$]+=!0,[\w$]+="--backupdata"/);
 }

 if (missing.length) {
  throw new Error('network-and-sync fix not applied, Zalo changed: ' + missing.join('; '));
 }
}

if (require.main === module) {
 main();
}

module.exports = { main, CALL_SETTING, BACKUP_FLAGS, patchContent, patchPcBundleContent, patchDefaultLoginContent, patchMainContent, patchStartupContent, STARTUP_REPLACEMENTS, verifyPcBundleContent, verifyMainContent };
