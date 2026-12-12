'use strict';

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const patch = require('../scripts/patches/patch-screenshot-mode-menu');

const original =
    'n!==state?(ctl&&!ctl.isChildWindow()&&store.g.setCaptureWithZalo(user.user.userId,n),setter(n,value=>{start(value)})):start(n)';
const expected =
    '(ctl&&!ctl.isChildWindow()&&store.g.setCaptureWithZalo(user.user.userId,n),setter(n)/*zcap-mode-only*/)';

describe('screenshot mode menu patch', () => {
    it('only stores the mode and never starts a capture', () => {
        const result = patch.patchContent(original);
        assert.equal(result.status, 'patched');
        assert.equal(result.content, expected);
        assert.doesNotMatch(result.content, /start\(/);
    });

    it('is idempotent', () => {
        const once = patch.patchContent(original).content;
        assert.equal(patch.patchContent(once).status, 'already');
        assert.equal(patch.patchContent(expected).content, expected);
    });

    it('skips bundles without the screenshot mode storage call', () => {
        assert.equal(patch.patchContent('const unrelated = true;').status, 'absent');
    });

    it('reports a changed handler instead of guessing', () => {
        assert.equal(
            patch.patchContent('store.g.setCaptureWithZalo(user.user.userId,n)').status,
            'missing',
        );
    });
});
