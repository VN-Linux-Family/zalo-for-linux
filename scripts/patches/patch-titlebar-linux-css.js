'use strict';

const fs = require('fs');
const path = require('path');
const logger = require('../utils/logger');
const { APP_PC_DIST } = require('../utils/paths');
const patchAppLockTitlebar = require('./patch-app-lock-titlebar');

const ORIGINAL_RULE = '.titlebar{-webkit-user-select:none;height:32px;min-height:32px;background:var(--title-bar);font-size:.8125rem;font-weight:500;line-height:1.5;z-index:2;width:calc(100% - 86px);left:70px;padding-left:16px;color:var(--text-primary)}';
const LOGIN_TITLEBAR_RULE = '.login-title-bar__setting-button:has(> div[icon="icon-outline-menu"].z--btn--v2.btn-tertiary-neutral.large.--rounded.icon-only){left:0!important;right:auto!important}';
const APP_LOCK_CSS = /^(?:compact-app-pc|default-login-startup.*|login-startup)\..+\.css$/;

function patchContent(content) {
  if (content.includes(LOGIN_TITLEBAR_RULE)) return { content, status: 'already' };
  if (!content.includes(ORIGINAL_RULE)) {
    throw new Error('Linux titlebar CSS patch: expected original Zalo titlebar rule not found');
  }
  return {
    content: content.replace(ORIGINAL_RULE, ORIGINAL_RULE + LOGIN_TITLEBAR_RULE),
    status: 'patched',
  };
}

function* iterateFiles(directory, extension) {
  const pending = [{ directory, entries: fs.readdirSync(directory, { withFileTypes: true }), index: 0 }];
  while (pending.length) {
    const current = pending[pending.length - 1];
    if (current.index >= current.entries.length) {
      pending.pop();
      continue;
    }
    const entry = current.entries[current.index++];
    const file = path.join(current.directory, entry.name);
    if (entry.isDirectory()) {
      pending.push({ directory: file, entries: fs.readdirSync(file, { withFileTypes: true }), index: 0 });
    } else if (entry.isFile() && entry.name.endsWith(extension)) {
      yield file;
    }
  }
}

function patchStylesheetContent(content, filename, isTopLevel = false) {
  let updated = content;
  const titlebarTarget = updated.includes(ORIGINAL_RULE);
  if (titlebarTarget) updated = patchContent(updated).content;
  const appLockTarget = isTopLevel && APP_LOCK_CSS.test(filename);
  if (appLockTarget) updated = patchAppLockTitlebar.patchStylesheet(updated).content;
  return { content: updated, titlebarTarget, appLockTarget };
}

function patchStylesheets(directory = APP_PC_DIST) {
  let titlebarTargets = 0;
  let compactAppLockCss = false;
  let defaultLoginAppLockCss = false;

  for (const file of iterateFiles(directory, '.css')) {
    const original = fs.readFileSync(file, 'utf8');
    const filename = path.basename(file);
    const result = patchStylesheetContent(original, filename, path.dirname(file) === directory);
    if (result.titlebarTarget) titlebarTargets++;
    if (result.appLockTarget) {
      compactAppLockCss ||= filename.startsWith('compact-app-pc.');
      defaultLoginAppLockCss ||= filename.startsWith('default-login-startup');
    }
    if (result.content !== original) fs.writeFileSync(file, result.content, 'utf8');
    if (result.titlebarTarget && result.content !== original) {
      logger.dim('Linux login titlebar CSS patched: ' + path.relative(directory, file));
    }
    if (result.appLockTarget && result.content !== original) {
      logger.dim('App lock titlebar styles patched: ' + filename);
    }
  }

  if (!titlebarTargets) throw new Error('Linux titlebar CSS patch: original Zalo titlebar stylesheets not found');
  if (!compactAppLockCss || !defaultLoginAppLockCss) {
    throw new Error('patch-app-lock-titlebar: required compact-app-pc and default-login-startup stylesheets not found');
  }
  return { titlebarTargets, compactAppLockCss, defaultLoginAppLockCss };
}

async function main() {
  patchStylesheets();
}

async function mainStandalone(directory = APP_PC_DIST) {
  let titlebarTargets = 0;
  for (const file of iterateFiles(directory, '.css')) {
    const original = fs.readFileSync(file, 'utf8');
    if (!original.includes(ORIGINAL_RULE)) continue;

    titlebarTargets++;
    const result = patchContent(original);
    if (result.status === 'patched') {
      fs.writeFileSync(file, result.content, 'utf8');
      logger.dim('Linux login titlebar CSS patched: ' + path.relative(directory, file));
    }
  }

  if (!titlebarTargets) throw new Error('Linux titlebar CSS patch: original Zalo titlebar stylesheets not found');
}

if (require.main === module) mainStandalone().catch(error => { console.error(error); process.exitCode = 1; });
module.exports = { main, mainStandalone, patchContent, patchStylesheetContent, patchStylesheets, iterateFiles, ORIGINAL_RULE, LOGIN_TITLEBAR_RULE, APP_LOCK_CSS };
