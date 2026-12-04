'use strict';

const fs = require('fs');
const path = require('path');
const logger = require('../utils/logger');

const { APP_MAIN_DIST, APP_NATIVE, NATIVE_ENGINES_DIR, ROOT, resolvePrebuiltBinary } = require('../utils/paths');
const MAIN_JS = path.join(APP_MAIN_DIST, 'main.js');

const BINARY_NAME = 'zcap';
const ZCAP_DIR = path.join(NATIVE_ENGINES_DIR, 'zcap');
const APP_ZCAP_DIR = path.join(APP_NATIVE, BINARY_NAME);

// Written by the Linux branch; its presence means the loader is already done.
const MARKER = '"native","zcap"';

// else <e>=<d>()?<u>.join(__dirname,"..","native","qt-call-cap-mac","ZaloHelper.app"):
// <u>.join(<u>.dirname(<l>.getPath("exe")),"..","ZaloHelper.app"),
// <e>=<u>.join(<e>,"Contents","MacOS","ZaloCap");return <e>}()
const MAC_HELPER_RE = new RegExp(
  String.raw`else\s*([A-Za-z_$][\w$]*)\s*=\s*([A-Za-z_$][\w$]*)\(\)\s*\?\s*([A-Za-z_$][\w$]*)` +
    String.raw`\.join\(__dirname,\s*["']\.\.["'],\s*["']native["'],\s*["']qt-call-cap-mac["'],\s*["']ZaloHelper\.app["']\)` +
    String.raw`\s*:\s*\3\.join\(\3\.dirname\(([A-Za-z_$][\w$]*)\.getPath\(["']exe["']\)\),\s*["']\.\.["'],\s*["']ZaloHelper\.app["']\)` +
    String.raw`,\s*\1\s*=\s*\3\.join\(\1,\s*["']Contents["'],\s*["']MacOS["'],\s*["']ZaloCap["']\)\s*;\s*return\s*\1\}\(\)`,
  'g'
);

function install({ destDir = APP_ZCAP_DIR, binary = null } = {}) {
  const rootBuilt = path.join(ROOT, 'target', 'release', BINARY_NAME);
  const localBuilt = path.join(ZCAP_DIR, 'target', 'release', BINARY_NAME);
  const fallback = fs.existsSync(rootBuilt) ? rootBuilt : localBuilt;
  const source = binary || resolvePrebuiltBinary(BINARY_NAME, fallback);
  if (!source || !fs.existsSync(source)) {
    throw new Error(`Missing pre-built zcap binary at: ${source}. Please run "npm run build:native zcap" first.`);
  }
  fs.mkdirSync(destDir, { recursive: true });
  const dest = path.join(destDir, BINARY_NAME);
  fs.copyFileSync(source, dest);
  logger.dim(`Installed zcap from ${source}`);
  return dest;
}

function buildLinuxBranch(match, helper, _isDev, join, electron) {
  const rest = match.replace(/^else\s*/, '');
  const dev = `${join}.join(__dirname,"..","native","zcap","zcap")`;
  const user = `${join}.join(${join}.dirname(${electron}.getPath("exe")),"app","native","zcap","zcap")`;
  return (
    `else if("linux"===process.platform){${helper}=${dev};` +
    `if(!require("fs").existsSync(${helper}))${helper}=${user}}` +
    `else ${rest}`
  );
}

function patchContent(content) {
  if (content.includes(MARKER)) {
    return { content, status: 'already' };
  }
  let matched = false;
  const patched = content.replace(MAC_HELPER_RE, (...args) => {
    matched = true;
    return buildLinuxBranch(...args.slice(0, 5));
  });
  if (!matched) {
    throw new Error('zcap loader patch not applied, Zalo changed: helper spawn path');
  }
  return { content: patched, status: 'patched' };
}

async function main(mainJs = MAIN_JS) {
  install();
  if (!fs.existsSync(mainJs)) throw new Error('zcap loader patch: main.js not found');
  const original = fs.readFileSync(mainJs, 'utf8');
  const result = patchContent(original);
  if (result.content !== original) {
    fs.writeFileSync(mainJs, result.content, 'utf8');
    logger.success('zcap loader patch applied');
  } else {
    logger.dim('zcap loader patch already applied');
  }
  return true;
}

if (require.main === module) {
  main().catch((error) => {
    logger.error(error.message);
    process.exit(1);
  });
}

module.exports = { main, patchContent, install };
