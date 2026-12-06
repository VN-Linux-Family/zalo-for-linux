'use strict';

const { describe, it, afterEach } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const os = require('os');
const path = require('path');

const schemes = require('../scripts/ensure-desktop-schemes');

function makeAppDir(files) {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'zalo-schemes-'));
    for (const [rel, content] of Object.entries(files)) {
        const full = path.join(dir, rel);
        fs.mkdirSync(path.dirname(full), { recursive: true });
        fs.writeFileSync(full, content);
    }
    return dir;
}

describe('ensure-desktop-schemes', () => {
    let dirs = [];

    afterEach(() => {
        for (const dir of dirs) fs.rmSync(dir, { recursive: true, force: true });
        dirs = [];
    });

    it('adds the zalo scheme and a URL placeholder to a bare desktop entry', async () => {
        const dir = makeAppDir({
            'zalo.desktop': '[Desktop Entry]\nName=Zalo\nExec=AppRun --no-sandbox\n',
        });
        dirs.push(dir);

        const changed = await schemes.ensureDesktopSchemes(dir);

        assert.deepEqual(changed, ['zalo.desktop']);
        const text = fs.readFileSync(path.join(dir, 'zalo.desktop'), 'utf8');
        assert.match(text, /^MimeType=x-scheme-handler\/zalo;$/m);
        assert.match(text, /^Exec=AppRun --no-sandbox %U$/m);
    });

    it('merges an existing MimeType without duplicating it', async () => {
        const dir = makeAppDir({
            'zalo.desktop':
                '[Desktop Entry]\nName=Zalo\nExec=AppRun %U\nMimeType=application/pdf;\n',
        });
        dirs.push(dir);

        await schemes.ensureDesktopSchemes(dir);
        await schemes.ensureDesktopSchemes(dir);

        const text = fs.readFileSync(path.join(dir, 'zalo.desktop'), 'utf8');
        assert.equal((text.match(/^MimeType=/gm) || []).length, 1);
        assert.match(text, /^MimeType=application\/pdf;x-scheme-handler\/zalo;$/m);
    });

    it('returns no changes when the scheme is already declared', async () => {
        const dir = makeAppDir({
            'zalo.desktop': '[Desktop Entry]\nExec=AppRun %U\nMimeType=x-scheme-handler/zalo;\n',
        });
        dirs.push(dir);

        assert.deepEqual(await schemes.ensureDesktopSchemes(dir), []);
    });

    it('does not fail when the AppDir is missing', async () => {
        const result = await schemes.main(path.join(os.tmpdir(), 'zalo-schemes-does-not-exist'));

        assert.deepStrictEqual(result, { changed: [] });
    });
});
