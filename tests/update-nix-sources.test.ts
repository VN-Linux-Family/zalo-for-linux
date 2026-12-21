'use strict';

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawnSync } = require('node:child_process');
const { ROOT } = require('../scripts/utils/paths');

const SCRIPT = path.join(ROOT, 'scripts', 'update-nix-sources.sh');
const ASSET_NAMES = [
    'Zalo-26.12.10-Original-e4dba2b-x86_64.AppImage',
    'Zalo-26.12.10-Original-e4dba2b-aarch64.AppImage',
    'Zalo-26.12.10+ZaDark-26.3-e4dba2b-x86_64.AppImage',
    'Zalo-26.12.10+ZaDark-26.3-e4dba2b-aarch64.AppImage',
];

function createFixture(names) {
    const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-nix-sources-'));
    const dist = path.join(tmp, 'dist');
    fs.mkdirSync(dist);
    for (const name of names) fs.writeFileSync(path.join(dist, name), `payload:${name}`, 'utf8');
    return { tmp, dist, out: path.join(tmp, 'sources.json') };
}

function runUpdate(dist, out) {
    return spawnSync('bash', [SCRIPT, '26.12.10', dist, out], {
        cwd: ROOT,
        encoding: 'utf8',
    });
}

describe('update-nix-sources script', () => {
    it('writes all four variant/architecture entries', () => {
        const { tmp, dist, out } = createFixture(ASSET_NAMES);
        try {
            const result = runUpdate(dist, out);
            assert.equal(result.status, 0, result.stderr || result.stdout);
            const sources = JSON.parse(fs.readFileSync(out, 'utf8'));
            assert.equal(sources.version, '26.12.10');
            const variants: Array<[string, boolean]> = [
                ['zadark', true],
                ['original', false],
            ];
            for (const [variant, zadark] of variants) {
                for (const system of ['x86_64-linux', 'aarch64-linux']) {
                    const entry = sources.assets[variant][system];
                    const arch = system === 'x86_64-linux' ? 'x86_64' : 'aarch64';
                    const expectedName = zadark
                        ? `Zalo-26.12.10+ZaDark-26.3-e4dba2b-${arch}.AppImage`
                        : `Zalo-26.12.10-Original-e4dba2b-${arch}.AppImage`;
                    assert.equal(entry.name, expectedName);
                    assert.match(entry.hash, /^sha256-[A-Za-z0-9+/]+=*$/);
                }
            }
        } finally {
            fs.rmSync(tmp, { recursive: true, force: true });
        }
    });

    it('fails without overwriting the output when an architecture is missing', () => {
        const missingName = 'Zalo-26.12.10-Original-e4dba2b-aarch64.AppImage';
        const { tmp, dist, out } = createFixture(
            ASSET_NAMES.filter((name) => name !== missingName),
        );
        try {
            fs.writeFileSync(out, '{"keep":true}\n', 'utf8');
            const result = runUpdate(dist, out);
            assert.notEqual(result.status, 0);
            assert.match(result.stderr, /missing original aarch64-linux/);
            assert.equal(fs.readFileSync(out, 'utf8'), '{"keep":true}\n');
        } finally {
            fs.rmSync(tmp, { recursive: true, force: true });
        }
    });
});
