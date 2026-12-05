const fs = require('fs-extra');
const path = require('path');
const logger = require('../utils/logger');
const arch = process.arch === 'arm64' ? 'arm64' : 'x64';

const { APP_NATIVE_LIBS, NODE_MODULES_DIR: NODE_MODULES } = require('../utils/paths');

async function main() {
    const sqliteTargetDir = path.join(
        APP_NATIVE_LIBS,
        'sqlite3',
        'binding',
        `napi-v6-linux-${arch}`,
    );
    fs.mkdirSync(sqliteTargetDir, { recursive: true });

    const targetNodePath = path.join(sqliteTargetDir, 'node_sqlite3.node');
    const sourceNodePath = path.join(
        NODE_MODULES,
        'sqlite3',
        'build',
        'Release',
        'node_sqlite3.node',
    );

    if (fs.existsSync(sourceNodePath)) {
        fs.copyFileSync(sourceNodePath, targetNodePath);
        logger.dim('SQLite3 Linux binary installed from node_modules');
    } else {
        logger.warn('SQLite3 binary not found in node_modules. Run "npm install" first.');
    }
}

if (require.main === module) {
    main();
}

module.exports = { main };
