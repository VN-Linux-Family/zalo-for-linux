const fs = require('fs-extra');
const path = require('path');
const logger = require('../utils/logger');
const { arch } = process;

const { ROOT, APP_NATIVE_LIBS, NATIVELIBS_DIR, resolvePrebuiltBinary } = require('../utils/paths');
const DB_CROSS_V4_DIR = path.join(NATIVELIBS_DIR, 'db-cross-v4');

const LINUX_ADDON_REQUIRE =
    'require(`../prebuilt/linux/electron/${process.arch}/db-cross-v4-native.node`)';
const LINUX_BRANCH = `else if (process.platform === 'linux') {\n    addon = ${LINUX_ADDON_REQUIRE};\n}\nelse {`;
const LINUX_REQUIRE_PATTERN =
    /require\((['"`])\.\.\/prebuilt\/linux\/electron\/[^'"`]+\/db-cross-v4-native\.node\1\)/g;

function patchBindingContent(content) {
    let updated = content;
    if (!updated.includes("process.platform === 'linux'")) {
        updated = updated.replace(
            /else \{\s*if \(process\.arch === 'x64'\)/,
            `${LINUX_BRANCH}\n    if (process.arch === 'x64')`,
        );
    }
    updated = updated.replace(LINUX_REQUIRE_PATTERN, LINUX_ADDON_REQUIRE);
    return updated;
}

async function main() {
    logger.info('Installing db-cross-v4 native addon...');

    const rootFallback = path.join(ROOT, 'target', 'release', 'db-cross-v4-native.node');
    const localFallback = path.join(
        DB_CROSS_V4_DIR,
        'target',
        'release',
        'db-cross-v4-native.node',
    );
    const fallbackNode = fs.existsSync(rootFallback) ? rootFallback : localFallback;
    const builtNode = resolvePrebuiltBinary('db-cross-v4-native.node', fallbackNode);

    if (!fs.existsSync(builtNode)) {
        throw new Error(
            `Missing pre-built binary for db-cross-v4 at: ${builtNode}. Please run "npm run build:native" first.`,
        );
    }
    const destDir = path.join(
        APP_NATIVE_LIBS,
        'db-cross-v4',
        'prebuilt',
        'linux',
        'electron',
        `${arch}`,
    );
    fs.ensureDirSync(destDir);

    fs.copyFileSync(builtNode, path.join(destDir, 'db-cross-v4-native.node'));

    const bindingJsPath = path.join(APP_NATIVE_LIBS, 'db-cross-v4', 'dist', 'binding.js');
    if (fs.existsSync(bindingJsPath)) {
        const content = fs.readFileSync(bindingJsPath, 'utf8');
        const patched = patchBindingContent(content);
        if (patched !== content) {
            fs.writeFileSync(bindingJsPath, patched, 'utf8');
            logger.dim('Patched binding.js for Linux support');
        }
    }

    logger.success('db-cross-v4 built and installed');
}

if (require.main === module) {
    main();
}

module.exports = { main, patchBindingContent };
