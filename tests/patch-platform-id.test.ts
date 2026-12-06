// @ts-nocheck
'use strict';

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const { patchContent, MACOS_SWITCH } = require('../scripts/patches/patch-platform-id');

describe('patch-platform-id', () => {
    it('reports Linux as macOS client type 23 and is idempotent', () => {
        const source =
            'function getClientType(){switch(process.platform.toUpperCase()){case"DARWIN":return 23;case"LINUX":return 25;default:throw new Error("unknown")}}';
        const first = patchContent(source);

        assert.equal(first.status, 'patched');
        assert.ok(first.content.includes(MACOS_SWITCH));
        assert.equal(patchContent(first.content).status, 'already');
        assert.equal(patchContent(first.content).content, first.content);
    });

    it('leaves content without the Linux platform switch unchanged', () => {
        const source = 'const unrelated = 25;';
        const result = patchContent(source);

        assert.equal(result.status, 'missing');
        assert.equal(result.content, source);
    });
});
